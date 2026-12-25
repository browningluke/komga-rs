//! Ports `LibraryScanScheduler.kt`.
use futures::future::BoxFuture;
use komga_core::model::{Library, ScanInterval};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::task::AbortHandle;
use tokio::time::{Instant, MissedTickBehavior, interval_at};

/// What to do with the id of a library.
type Action = dyn Fn(String) -> BoxFuture<'static, ()> + Send + Sync;

pub struct LibraryScanScheduler {
    scan: Arc<Action>,
    /// By library id.
    registry: Mutex<HashMap<String, AbortHandle>>,
}

impl LibraryScanScheduler {
    pub fn with_action(scan: impl Fn(String) -> BoxFuture<'static, ()> + Send + Sync + 'static) -> Self {
        LibraryScanScheduler {
            scan: Arc::new(scan),
            registry: Default::default(),
        }
    }

    fn registry(&self) -> MutexGuard<'_, HashMap<String, AbortHandle>> {
        self.registry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Replaces the schedule of the library. The first scan is after the interval.
    pub fn schedule_scan(&self, library: &Library) {
        self.cancel_scan(&library.id);
        let Some(period) = to_duration(library.scan_interval) else {
            return;
        };
        let (scan, id, name) = (self.scan.clone(), library.id.clone(), library.name.clone());
        let job = tokio::spawn(async move {
            let mut interval = interval_at(Instant::now() + period, period);
            interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                interval.tick().await;
                tracing::info!("Periodic scan for library: {name}");
                scan(id.clone()).await;
            }
        });
        self.registry().insert(library.id.clone(), job.abort_handle());
    }

    pub fn cancel_scan(&self, library_id: &str) {
        if let Some(job) = self.registry().remove(library_id) {
            job.abort();
        }
    }

    pub(crate) fn cancel_all(&self) {
        for (_, job) in self.registry().drain() {
            job.abort();
        }
    }
}

fn to_duration(interval: ScanInterval) -> Option<Duration> {
    let hours = match interval {
        ScanInterval::Disabled => return None,
        ScanInterval::Hourly => 1,
        ScanInterval::Every6h => 6,
        ScanInterval::Every12h => 12,
        ScanInterval::Daily => 24,
        ScanInterval::Weekly => 7 * 24,
    };
    Some(Duration::from_secs(hours * 3600))
}
