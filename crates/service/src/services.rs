//! Everything the server needs besides the web: databases, settings, tasks, and the search index.
use crate::events::EventPublisher;
use crate::kepub_cache::KepubCache;
use crate::kepub_converter::KepubConverter;
use crate::library_scan_scheduler::LibraryScanScheduler;
use crate::memory_budget::MemoryBudget;
use crate::metrics_publisher_controller::EntityMetrics;
use crate::settings::SettingsProvider;
use crate::task_emitter::TaskEmitter;
use crate::task_handler::TaskMetrics;
use crate::transient_book_cache::TransientBookCache;
use crate::{
    metrics_publisher_controller, periodic_scanner_controller, search_index_controller, search_index_lifecycle,
    task_processor,
};
use komga_core::config::Config;
use komga_core::task::DEFAULT_PRIORITY;
use komga_core::{Error, Result};
use komga_db::Databases;
use komga_db::{Conn, dao};
use komga_search::{Options, SearchIndex, index_directory};
use std::collections::{HashMap, HashSet};
use std::ops::Deref;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

/// Cheap to clone. The lifecycles are modules with functions which take this as their first parameter.
#[derive(Clone)]
pub struct Services(Arc<Inner>);

pub struct Inner {
    pub config: Config,
    pub databases: Databases,
    pub settings: SettingsProvider,
    pub events: EventPublisher,
    pub search_index: SearchIndex,
    pub task_emitter: TaskEmitter,
    pub task_metrics: TaskMetrics,
    pub entity_metrics: EntityMetrics,
    pub kepub_converter: KepubConverter,
    pub kepub_cache: KepubCache,
    pub library_scan_scheduler: LibraryScanScheduler,
    /// For requests which load pages. Tasks have their own limit.
    pub memory_budget: MemoryBudget,
    /// Held while documents are read from the database and written to the index, so that an old one never replaces a
    /// new one.
    pub(crate) indexing: tokio::sync::Mutex<()>,
    pub transient_books: TransientBookCache,
    /// Ids of books, until the server stops.
    pub(crate) failed_conversions: BookIds,
    pub(crate) skipped_repairs: BookIds,
    pub(crate) failed_page_removals: BookIds,
    /// Increased each time books go to the trash.
    pub(crate) soft_deletions: AtomicU64,
    /// Held while a library is scanned or its trash is emptied, by library id.
    library_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Stops taking tasks.
    stop_tasks: CancellationToken,
    /// Stops after what is left to index.
    stop_indexing: CancellationToken,
    background: Mutex<Vec<(Stage, JoinHandle<()>)>>,
}

#[derive(Default)]
pub(crate) struct BookIds(Mutex<HashSet<String>>);

impl BookIds {
    pub fn contains(&self, id: &str) -> bool {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).contains(id)
    }

    pub fn insert(&self, id: &str) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id.to_owned());
    }
}

/// The order in which the background jobs are stopped.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Tasks,
    Indexing,
}

impl Deref for Services {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl Services {
    /// Opens the databases and the search index. Nothing runs before [`Services::start`].
    pub async fn open(config: Config) -> Result<Self> {
        let databases = Databases::open(&config).await?;
        let settings = SettingsProvider::load(databases.main.clone()).await?;
        let lucene = &config.komga.lucene;
        let options = Options {
            directory: index_directory(&lucene.data_directory),
            commit_delay: lucene.commit_delay,
            min_gram: lucene.min_gram,
            max_gram: lucene.max_gram,
            preserve_original: lucene.preserve_original,
        };
        let search_index = blocking(move || SearchIndex::open(options).map_err(Error::internal)).await?;
        let kepub_converter = KepubConverter::start(&settings, config.komga.kobo.kepubify_path.clone()).await;
        let task_emitter = TaskEmitter::new(databases.clone());
        let emitter = task_emitter.clone();
        let library_scan_scheduler = LibraryScanScheduler::with_action(move |id| {
            let emitter = emitter.clone();
            Box::pin(async move {
                if let Err(e) = emitter.scan_library(&id, false, DEFAULT_PRIORITY).await {
                    tracing::error!("Could not add the scan of library {id}: {e}");
                }
            })
        });
        Ok(Services(Arc::new(Inner {
            library_scan_scheduler,
            config,
            databases,
            settings,
            events: EventPublisher::default(),
            search_index,
            task_emitter,
            task_metrics: TaskMetrics::default(),
            entity_metrics: EntityMetrics::default(),
            kepub_converter,
            kepub_cache: Default::default(),
            transient_books: Default::default(),
            failed_conversions: Default::default(),
            skipped_repairs: Default::default(),
            failed_page_removals: Default::default(),
            memory_budget: Default::default(),
            indexing: Default::default(),
            soft_deletions: Default::default(),
            library_locks: Default::default(),
            stop_tasks: CancellationToken::new(),
            stop_indexing: CancellationToken::new(),
            background: Default::default(),
        })))
    }

    /// Starts running tasks, updating the search index, and scanning libraries. To be called once.
    pub async fn start(&self) -> Result<()> {
        // before anything can publish events
        let events = self.events.subscribe();
        self.spawn(
            Stage::Indexing,
            search_index_lifecycle::run(self.clone(), events, self.stop_indexing.clone()),
        );
        let events = self.events.subscribe();
        self.spawn(
            Stage::Tasks,
            metrics_publisher_controller::run(self.clone(), events, self.stop_tasks.clone()),
        );
        let disowned = dao::tasks::disown(&mut self.databases.tasks.write().await?).await?;
        if disowned > 0 {
            tracing::info!("Reset {disowned} tasks that were not finished");
        }
        search_index_controller::create_index_if_none_exist(self).await?;
        periodic_scanner_controller::scan_on_startup(self).await?;
        periodic_scanner_controller::schedule_scans(self).await?;
        self.spawn(Stage::Tasks, task_processor::run(self.clone(), self.stop_tasks.clone()));
        Ok(())
    }

    /// Waits a few seconds for the running tasks. Those which are not finished run again at the next start.
    /// To be called once the web server is stopped. Nothing can be used after this.
    pub async fn shutdown(&self) {
        self.library_scan_scheduler.cancel_all();
        self.stop_tasks.cancel();
        self.join(Stage::Tasks).await;
        self.stop_indexing.cancel();
        self.join(Stage::Indexing).await;
        let index = self.search_index.clone();
        if let Err(e) = blocking(move || index.close().map_err(Error::internal)).await {
            tracing::error!("Could not write the search index: {e}");
        }
        self.databases.close().await;
    }

    fn spawn(&self, stage: Stage, job: impl Future<Output = ()> + Send + 'static) {
        let mut background = self.background.lock().unwrap_or_else(PoisonError::into_inner);
        background.push((stage, tokio::spawn(job)));
    }

    async fn join(&self, stage: Stage) {
        let jobs: Vec<_> = {
            let mut background = self.background.lock().unwrap_or_else(PoisonError::into_inner);
            background.extract_if(.., |(s, _)| *s == stage).collect()
        };
        for (_, job) in jobs {
            if let Err(e) = job.await {
                tracing::error!("Background job failed: {e}");
            }
        }
    }

    /// A connection to the main database, for reads. Drop it before asking for another one.
    pub async fn read(&self) -> Result<Conn> {
        Ok(self.databases.main.read().await?)
    }

    /// A transaction in the main database. No other connection can be held at the same time, and files must not be read
    /// before the commit.
    pub async fn begin(&self) -> Result<Conn> {
        Ok(self.databases.main.begin().await?)
    }

    pub(crate) async fn lock_library(&self, library_id: &str) -> tokio::sync::OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.library_locks.lock().unwrap_or_else(PoisonError::into_inner);
            locks.entry(library_id.to_owned()).or_default().clone()
        };
        lock.lock_owned().await
    }
}

/// Runs code which reads files, or needs the processor for a long time. A panic becomes an error.
pub async fn blocking<T: Send + 'static>(code: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    let span = tracing::Span::current();
    tokio::task::spawn_blocking(move || span.in_scope(code))
        .await
        .unwrap_or_else(|e| Err(Error::internal(e)))
}

/// Runs code which must not stop in the middle, even when the server stops its tasks: closing the databases waits for it.
pub(crate) async fn uninterrupted<T: Send + 'static>(
    code: impl Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
    tokio::spawn(code.in_current_span())
        .await
        .unwrap_or_else(|e| Err(Error::internal(e)))
}
