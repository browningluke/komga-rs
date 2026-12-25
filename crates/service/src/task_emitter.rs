//! Adds tasks to the queue. Ports `TaskEmitter.kt`.
use crate::book_converter;
use indexmap::IndexMap;
use komga_core::Result;
use komga_core::model::{Book, BookMetadataPatchCapability, BookPageNumbered, CopyMode, Library};
use komga_core::task::{DEFAULT_PRIORITY, LOWEST_PRIORITY, LuceneEntity, Task, TaskKind};
use komga_db::Databases;
use komga_db::dao;
use std::sync::Arc;
use tokio::sync::Notify;

/// Tasks saved in the same transaction.
const BATCH_SIZE: usize = 1000;

/// Cheap to clone.
#[derive(Clone)]
pub struct TaskEmitter {
    databases: Databases,
    /// Replaces `TaskAddedEvent.kt`.
    pub(crate) task_added: Arc<Notify>,
}

impl TaskEmitter {
    pub(crate) fn new(databases: Databases) -> Self {
        TaskEmitter {
            databases,
            task_added: Default::default(),
        }
    }

    pub async fn scan_library(&self, library_id: &str, scan_deep: bool, priority: i32) -> Result<()> {
        let library_id = library_id.to_owned();
        self.submit_task(TaskKind::ScanLibrary { library_id, scan_deep }.with_priority(priority))
            .await
    }

    /// Does nothing if the last scan is still waiting or running. Otherwise a scan which takes longer than the interval
    /// would start again each time it ends.
    pub async fn scan_library_periodically(&self, library_id: &str) -> Result<()> {
        let scan = TaskKind::ScanLibrary {
            library_id: library_id.to_owned(),
            scan_deep: false,
        };
        let is_known = dao::tasks::exists_by_id(&mut self.databases.tasks.read().await?, &scan.unique_id()).await?;
        if is_known {
            tracing::info!("The last scan of library {library_id} is not finished, skipping");
            return Ok(());
        }
        self.submit_task(scan.with_priority(DEFAULT_PRIORITY)).await
    }

    pub async fn empty_trash(&self, library_id: &str, priority: i32) -> Result<()> {
        let library_id = library_id.to_owned();
        self.submit_task(TaskKind::EmptyTrash { library_id }.with_priority(priority))
            .await
    }

    pub async fn analyze_unknown_and_outdated_books(&self, library: &Library) -> Result<()> {
        let mut c = self.databases.main.read().await?;
        let books = dao::book::find_all_ids_to_analyze(&mut c, &library.id).await?;
        drop(c);
        let tasks = books
            .into_iter()
            .map(|(book_id, series_id)| TaskKind::AnalyzeBook { book_id }.with_group(DEFAULT_PRIORITY, series_id));
        self.submit_tasks(Box::new(tasks)).await
    }

    pub async fn hash_books_without_hash(&self, library: &Library) -> Result<()> {
        if !library.hash_files {
            return Ok(());
        }
        let mut c = self.databases.main.read().await?;
        let ids = dao::book::find_all_ids_by_library_id_and_with_empty_hash(&mut c, &library.id).await?;
        drop(c);
        let tasks = ids.into_iter().map(|book_id| TaskKind::HashBook { book_id });
        self.submit_tasks(Box::new(tasks.map(|t| t.with_priority(LOWEST_PRIORITY))))
            .await
    }

    pub async fn hash_books_without_hash_koreader(&self, library: &Library) -> Result<()> {
        if !library.hash_koreader {
            return Ok(());
        }
        let mut c = self.databases.main.read().await?;
        let ids = dao::book::find_all_ids_by_library_id_and_with_empty_hash_koreader(&mut c, &library.id).await?;
        drop(c);
        let tasks = ids.into_iter().map(|book_id| TaskKind::HashBookKoreader { book_id });
        self.submit_tasks(Box::new(tasks.map(|t| t.with_priority(LOWEST_PRIORITY))))
            .await
    }

    pub async fn find_books_with_missing_page_hash(&self, library: &Library, priority: i32) -> Result<()> {
        let library_id = library.id.clone();
        self.submit_task(TaskKind::FindBooksWithMissingPageHash { library_id }.with_priority(priority))
            .await
    }

    pub async fn hash_book_pages(&self, book_ids: Vec<String>, priority: i32) -> Result<()> {
        let tasks = book_ids.into_iter().map(|book_id| TaskKind::HashBookPages { book_id });
        self.submit_tasks(Box::new(tasks.map(|t| t.with_priority(priority))))
            .await
    }

    pub async fn find_books_to_convert(&self, library: &Library, priority: i32) -> Result<()> {
        let library_id = library.id.clone();
        self.submit_task(TaskKind::FindBooksToConvert { library_id }.with_priority(priority))
            .await
    }

    pub async fn convert_book_to_cbz(&self, books: Vec<Book>, priority: i32) -> Result<()> {
        let tasks = books
            .into_iter()
            .map(|b| TaskKind::ConvertBook { book_id: b.id }.with_group(priority, b.series_id));
        self.submit_tasks(Box::new(tasks)).await
    }

    pub async fn repair_extensions(&self, library: &Library, priority: i32) -> Result<()> {
        if !library.repair_extensions {
            return Ok(());
        }
        let mut c = self.databases.main.read().await?;
        let books = book_converter::get_mismatched_extension_books(&mut c, library).await?;
        drop(c);
        let tasks = books
            .into_iter()
            .map(|b| TaskKind::RepairExtension { book_id: b.id }.with_group(priority, b.series_id));
        self.submit_tasks(Box::new(tasks)).await
    }

    pub async fn find_duplicate_pages_to_delete(&self, library: &Library, priority: i32) -> Result<()> {
        let library_id = library.id.clone();
        self.submit_task(TaskKind::FindDuplicatePagesToDelete { library_id }.with_priority(priority))
            .await
    }

    /// Pages to remove from each book, by book id.
    pub async fn remove_duplicate_pages(
        &self,
        book_id_to_pages: IndexMap<String, Vec<BookPageNumbered>>,
        priority: i32,
    ) -> Result<()> {
        let tasks = book_id_to_pages
            .into_iter()
            .map(|(book_id, pages)| TaskKind::RemoveHashedPages { book_id, pages }.with_priority(priority));
        self.submit_tasks(Box::new(tasks)).await
    }

    pub async fn analyze_book(&self, books: &[Book], priority: i32) -> Result<()> {
        let to_task = |b: &Book| TaskKind::AnalyzeBook { book_id: b.id.clone() }.with_group(priority, &b.series_id);
        self.submit_tasks(Box::new(books.iter().map(to_task))).await
    }

    pub async fn generate_book_thumbnail(&self, book_ids: Vec<String>, priority: i32) -> Result<()> {
        let tasks = book_ids
            .into_iter()
            .map(|book_id| TaskKind::GenerateBookThumbnail { book_id }.with_priority(priority));
        self.submit_tasks(Box::new(tasks)).await
    }

    /// Use [`BookMetadataPatchCapability::ALL`] to refresh everything.
    pub async fn refresh_book_metadata(
        &self,
        books: &[Book],
        capabilities: &[BookMetadataPatchCapability],
        priority: i32,
    ) -> Result<()> {
        let to_task = |b: &Book| {
            let kind = TaskKind::RefreshBookMetadata {
                book_id: b.id.clone(),
                capabilities: capabilities.to_vec(),
            };
            kind.with_group(priority, &b.series_id)
        };
        self.submit_tasks(Box::new(books.iter().map(to_task))).await
    }

    pub async fn refresh_series_metadata(&self, series_id: &str, priority: i32) -> Result<()> {
        let series_id = series_id.to_owned();
        self.submit_task(TaskKind::RefreshSeriesMetadata { series_id }.with_priority(priority))
            .await
    }

    pub async fn aggregate_series_metadata(&self, series_id: &str, priority: i32) -> Result<()> {
        let series_id = series_id.to_owned();
        self.submit_task(TaskKind::AggregateSeriesMetadata { series_id }.with_priority(priority))
            .await
    }

    pub async fn refresh_book_local_artwork(&self, books: &[Book], priority: i32) -> Result<()> {
        let to_task = |b: &Book| TaskKind::RefreshBookLocalArtwork { book_id: b.id.clone() }.with_priority(priority);
        self.submit_tasks(Box::new(books.iter().map(to_task))).await
    }

    pub async fn refresh_series_local_artwork(&self, series_ids: Vec<String>, priority: i32) -> Result<()> {
        let tasks = series_ids
            .into_iter()
            .map(|series_id| TaskKind::RefreshSeriesLocalArtwork { series_id }.with_priority(priority));
        self.submit_tasks(Box::new(tasks)).await
    }

    pub async fn import_book(
        &self,
        source_file: String,
        series_id: String,
        copy_mode: CopyMode,
        destination_name: Option<String>,
        upgrade_book_id: Option<String>,
        priority: i32,
    ) -> Result<()> {
        let kind = TaskKind::ImportBook {
            source_file,
            series_id,
            copy_mode,
            destination_name,
            upgrade_book_id,
        };
        self.submit_task(kind.with_priority(priority)).await
    }

    /// All entities if there are none.
    pub async fn rebuild_index(&self, entities: Option<Vec<LuceneEntity>>, priority: i32) -> Result<()> {
        self.submit_task(TaskKind::RebuildIndex { entities }.with_priority(priority))
            .await
    }

    pub async fn delete_book(&self, book_id: &str, priority: i32) -> Result<()> {
        let book_id = book_id.to_owned();
        self.submit_task(TaskKind::DeleteBook { book_id }.with_priority(priority))
            .await
    }

    pub async fn delete_series(&self, series_id: &str, priority: i32) -> Result<()> {
        let series_id = series_id.to_owned();
        self.submit_task(TaskKind::DeleteSeries { series_id }.with_priority(priority))
            .await
    }

    pub async fn find_book_thumbnails_to_regenerate(&self, for_bigger_result_only: bool, priority: i32) -> Result<()> {
        let kind = TaskKind::FindBookThumbnailsToRegenerate { for_bigger_result_only };
        self.submit_task(kind.with_priority(priority)).await
    }

    async fn submit_task(&self, task: Task) -> Result<()> {
        self.submit_tasks(Box::new([task].into_iter())).await
    }

    /// The type of the iterator is erased, because the compiler can't prove that some of them can be sent to other
    /// threads.
    async fn submit_tasks(&self, tasks: Box<dyn Iterator<Item = Task> + Send + '_>) -> Result<()> {
        let mut tasks = tasks.peekable();
        while tasks.peek().is_some() {
            let batch: Vec<Task> = tasks.by_ref().take(BATCH_SIZE).collect();
            match batch.as_slice() {
                [task] => tracing::info!("Sending task: {task:?}"),
                _ => tracing::info!("Sending {} tasks: {:?}...", batch.len(), batch[0]),
            }
            let mut c = self.databases.tasks.begin().await?;
            dao::tasks::save_all(&mut c, &batch).await?;
            c.commit().await?;
            self.task_added.notify_one();
        }
        Ok(())
    }
}
