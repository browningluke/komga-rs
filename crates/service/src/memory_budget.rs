//! Limits the memory used at the same time by requests which load or convert images.
use crate::services::blocking;
use komga_core::{Error, Result};
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

const MIB: u64 = 1 << 20;
/// In MiB. Images which need more run alone.
const BUDGET: u32 = 256;
/// In MiB. Also limits how many threads read files.
const MIN_COST: u32 = 8;

pub struct MemoryBudget(Arc<Semaphore>);

impl Default for MemoryBudget {
    fn default() -> Self {
        MemoryBudget(Arc::new(Semaphore::new(BUDGET as usize)))
    }
}

/// Whether nobody waits for the result anymore.
pub struct Cancelled(CancellationToken);

impl Cancelled {
    /// To call between two expensive steps.
    pub fn check(&self) -> Result<()> {
        match self.0.is_cancelled() {
            true => Err(Error::IllegalState("the client has disconnected".to_owned())),
            false => Ok(()),
        }
    }
}

impl MemoryBudget {
    /// Runs blocking code once there is enough memory for it, in the order of the calls. `cost` is an estimate in bytes.
    ///
    /// When the future is dropped, code which waits never runs, and code which runs still counts until it ends.
    pub async fn run<T: Send + 'static>(
        &self,
        cost: u64,
        code: impl FnOnce(&Cancelled) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let cost = u32::try_from(cost.div_ceil(MIB)).unwrap_or(BUDGET);
        let permits = self.0.clone().acquire_many_owned(cost.clamp(MIN_COST, BUDGET));
        let permits = permits.await.map_err(Error::internal)?;
        let token = CancellationToken::new();
        let _cancel_on_drop = token.clone().drop_guard();
        blocking(move || {
            let _permits = permits;
            let cancelled = Cancelled(token);
            cancelled.check()?;
            code(&cancelled)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::time::Duration;

    #[tokio::test(flavor = "multi_thread")]
    async fn big_images_run_alone_and_small_ones_together() {
        for (cost, limit) in [
            (u64::MAX, 1),
            (BUDGET as u64 * MIB / 2, 2),
            (0, (BUDGET / MIN_COST) as usize),
        ] {
            let budget = MemoryBudget::default();
            let (running, max) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
            let jobs = (0..limit + 3).map(|_| {
                let (running, max) = (running.clone(), max.clone());
                budget.run(cost, move |_| {
                    max.fetch_max(running.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(20));
                    running.fetch_sub(1, Ordering::SeqCst);
                    Ok(())
                })
            });
            futures::future::try_join_all(jobs).await.unwrap();
            assert!(max.load(Ordering::SeqCst) <= limit, "{cost}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn work_stops_when_nobody_waits_for_it() {
        let budget = Arc::new(MemoryBudget::default());
        let (started, is_started) = mpsc::channel();
        let (resume, is_resumed) = mpsc::channel::<()>();
        let (sender, result) = mpsc::channel();
        let job = tokio::spawn({
            let budget = budget.clone();
            async move {
                let code = move |cancelled: &Cancelled| {
                    started.send(()).unwrap();
                    is_resumed.recv().unwrap();
                    sender.send(cancelled.check().is_err()).unwrap();
                    Ok(())
                };
                budget.run(u64::MAX, code).await
            }
        });
        tokio::task::spawn_blocking(move || is_started.recv().unwrap())
            .await
            .unwrap();
        job.abort();
        assert!(job.await.unwrap_err().is_cancelled());
        // its memory is still used
        assert_eq!(budget.0.available_permits(), 0);
        resume.send(()).unwrap();
        assert!(budget.run(u64::MAX, |cancelled| cancelled.check()).await.is_ok());
        assert!(result.recv().unwrap());
    }

    #[tokio::test]
    async fn a_panic_is_an_error_and_frees_the_memory() {
        let budget = MemoryBudget::default();
        assert!(
            budget
                .run(u64::MAX, |_| -> Result<()> { panic!("broken") })
                .await
                .is_err()
        );
        assert_eq!(budget.0.available_permits(), BUDGET as usize);
    }
}
