//! Ports `MetricsPublisherController.kt`. The metrics of tasks are in [`crate::task_handler::TaskMetrics`].
use crate::services::Services;
use komga_core::Result;
use komga_core::event::DomainEvent;
use komga_db::dao;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio_util::sync::CancellationToken;

/// What `komga.libraries`, `komga.series` and so on show. The maps are by library id.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EntityCounts {
    pub libraries: i64,
    pub collections: i64,
    pub read_lists: i64,
    pub series: HashMap<String, i64>,
    pub books: HashMap<String, i64>,
    pub books_filesize: HashMap<String, i64>,
    pub sidecars: HashMap<String, i64>,
}

#[derive(Default)]
pub struct EntityMetrics(Mutex<EntityCounts>);

impl EntityMetrics {
    pub fn get(&self) -> EntityCounts {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn update(&self, update: impl FnOnce(&mut EntityCounts)) {
        update(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

/// What has to be counted again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Changes {
    libraries: bool,
    collections: bool,
    read_lists: bool,
    /// Series, books, and sidecars.
    content: bool,
}

impl Changes {
    fn add(&mut self, event: &DomainEvent) {
        match event {
            DomainEvent::LibraryScanned(_) => self.content = true,
            DomainEvent::LibraryAdded(_) => self.libraries = true,
            DomainEvent::LibraryDeleted(_) => (self.libraries, self.content) = (true, true),
            DomainEvent::CollectionAdded(_) | DomainEvent::CollectionDeleted(_) => self.collections = true,
            DomainEvent::ReadListAdded(_) | DomainEvent::ReadListDeleted(_) => self.read_lists = true,
            _ => {}
        }
    }
}

pub(crate) async fn run(s: Services, mut events: UnboundedReceiver<Arc<DomainEvent>>, stop: CancellationToken) {
    let work = async {
        if let Err(e) = push_all_metrics(&s).await {
            tracing::error!("Could not update the metrics: {e}");
        }
        while let Some(event) = events.recv().await {
            let mut changes = Changes::default();
            changes.add(&event);
            // many changes at once are only counted once
            while let Ok(event) = events.try_recv() {
                changes.add(&event);
            }
            if let Err(e) = push_metrics(&s, changes).await {
                tracing::error!("Could not update the metrics: {e}");
            }
        }
    };
    tokio::select! {
        _ = work => {}
        _ = stop.cancelled() => {}
    }
}

pub async fn push_all_metrics(s: &Services) -> Result<()> {
    let all = Changes {
        libraries: true,
        collections: true,
        read_lists: true,
        content: true,
    };
    push_metrics(s, all).await
}

/// The original adds and subtracts one for libraries, collections, and read lists. These tables are small, and counting
/// them can't become wrong.
async fn push_metrics(s: &Services, changes: Changes) -> Result<()> {
    if changes == Changes::default() {
        return Ok(());
    }
    let mut c = s.read().await?;
    let metrics = &s.entity_metrics;
    if changes.libraries {
        let count = dao::library::count(&mut c).await?;
        metrics.update(|m| m.libraries = count);
    }
    if changes.collections {
        let count = dao::series_collection::count(&mut c).await?;
        metrics.update(|m| m.collections = count);
    }
    if changes.read_lists {
        let count = dao::read_list::count(&mut c).await?;
        metrics.update(|m| m.read_lists = count);
    }
    if changes.content {
        let series = dao::series::count_grouped_by_library_id(&mut c).await?;
        let books = dao::book::count_grouped_by_library_id(&mut c).await?;
        let books_filesize = dao::book::get_filesize_grouped_by_library_id(&mut c).await?;
        let sidecars = dao::sidecar::count_grouped_by_library_id(&mut c).await?;
        metrics.update(|m| {
            m.series = series;
            m.books = books;
            m.books_filesize = books_filesize;
            m.sidecars = sidecars;
        });
    }
    Ok(())
}
