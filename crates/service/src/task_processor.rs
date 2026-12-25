//! Runs the tasks of the queue. Ports `TaskProcessor.kt`.
use crate::services::Services;
use crate::task_handler;
use komga_core::Result;
use komga_core::task::Task;
use komga_db::dao;
use std::time::Duration;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

/// Time given to running tasks when the server stops. Docker kills the server 10 seconds after asking it to stop.
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);
const RETRY_DELAY: Duration = Duration::from_secs(5);

/// Runs as many tasks at the same time as the pool size of the settings, which can change.
pub(crate) async fn run(s: Services, stop: CancellationToken) {
    let mut settings = s.settings.subscribe();
    let mut running = JoinSet::new();
    loop {
        let pool_size = settings.borrow_and_update().task_pool_size.max(1) as usize;
        let mut failed = false;
        while running.len() < pool_size && !stop.is_cancelled() {
            match take_first(&s).await {
                Ok(Some(task)) => _ = running.spawn(process(s.clone(), task)),
                Ok(None) => break,
                Err(e) => {
                    tracing::error!("Could not take the next task: {e}");
                    failed = true;
                    break;
                }
            }
        }
        tokio::select! {
            _ = stop.cancelled() => break,
            _ = s.task_emitter.task_added.notified() => {}
            Some(_) = running.join_next() => {}
            // when the settings can't change anymore the server is stopping
            Ok(()) = settings.changed() => {}
            _ = tokio::time::sleep(RETRY_DELAY), if failed => {}
        }
    }
    let finished = async { while running.join_next().await.is_some() {} };
    if tokio::time::timeout(SHUTDOWN_TIMEOUT, finished).await.is_err() {
        tracing::info!("{} tasks are not finished, they will run again", running.len());
        running.shutdown().await;
    }
}

async fn take_first(s: &Services) -> Result<Option<Task>> {
    let mut c = s.databases.tasks.begin().await?;
    let task = dao::tasks::take_first(&mut c, "taskProcessor").await?;
    c.commit().await?;
    Ok(task)
}

async fn process(s: Services, task: Task) {
    let id = task.unique_id();
    task_handler::handle_task(&s, task).await;
    // other tasks of the group can't run until it's deleted
    while let Err(e) = delete(&s, &id).await {
        tracing::error!("Could not remove task {id} from the queue: {e}");
        tokio::time::sleep(RETRY_DELAY).await;
    }
}

async fn delete(s: &Services, id: &str) -> Result<()> {
    let mut c = s.databases.tasks.begin().await?;
    dao::tasks::delete(&mut c, id).await?;
    Ok(c.commit().await?)
}
