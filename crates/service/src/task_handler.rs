//! Ports `TaskHandler.kt`.
use crate::services::Services;
use crate::{
    book_converter, book_importer, book_lifecycle, book_metadata_lifecycle, book_page_editor,
    library_content_lifecycle, local_artwork_lifecycle, page_hash_lifecycle, search_index_lifecycle, series_lifecycle,
    series_metadata_lifecycle,
};
use futures::FutureExt;
use komga_core::model::{Book, BookAction, BookMetadataPatchCapability, Library, Series};
use komga_core::task::{LOW_PRIORITY, LOWEST_PRIORITY, Task, TaskKind};
use komga_core::{Error, Result};
use komga_db::dao;
use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Values of `komga.tasks.execution` and `komga.tasks.failure`, by type of task.
#[derive(Default)]
pub struct TaskMetrics(Mutex<BTreeMap<&'static str, TaskMetric>>);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TaskMetric {
    /// Tasks which succeeded. The times are only for these.
    pub count: u64,
    pub total_time: Duration,
    pub max_time: Duration,
    pub failures: u64,
}

impl TaskMetrics {
    pub fn get(&self) -> BTreeMap<&'static str, TaskMetric> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn record(&self, kind: &'static str, record: impl FnOnce(&mut TaskMetric)) {
        let mut metrics = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        record(metrics.entry(kind).or_default());
    }
}

/// Errors are only logged, like in the original.
pub(crate) async fn handle_task(s: &Services, task: Task) {
    tracing::info!("Executing task: {task:?}");
    let start = Instant::now();
    let kind = task.kind.simple_type();
    let result = AssertUnwindSafe(execute(s, &task)).catch_unwind().await;
    match result.unwrap_or_else(|_| Err(Error::Internal("the task panicked".to_owned()))) {
        Ok(()) => {
            let time = start.elapsed();
            tracing::info!("Task {} executed in {time:?}", task.unique_id());
            s.task_metrics.record(kind, |m| {
                m.count += 1;
                m.total_time += time;
                m.max_time = m.max_time.max(time);
            });
        }
        Err(e) => {
            tracing::error!("Task {task:?} execution failed: {e}");
            s.task_metrics.record(kind, |m| m.failures += 1);
        }
    }
}

async fn execute(s: &Services, task: &Task) -> Result<()> {
    let emitter = &s.task_emitter;
    let priority = task.priority;
    match &task.kind {
        TaskKind::ScanLibrary { library_id, scan_deep } => {
            let Some(library) = find_library(s, library_id, task).await? else {
                return Ok(());
            };
            library_content_lifecycle::scan_root_folder(s, &library, *scan_deep).await?;
            emitter.analyze_unknown_and_outdated_books(&library).await?;
            emitter.repair_extensions(&library, LOW_PRIORITY).await?;
            emitter.find_books_to_convert(&library, LOWEST_PRIORITY).await?;
            emitter
                .find_books_with_missing_page_hash(&library, LOWEST_PRIORITY)
                .await?;
            emitter
                .find_duplicate_pages_to_delete(&library, LOWEST_PRIORITY)
                .await?;
            emitter.hash_books_without_hash(&library).await?;
            emitter.hash_books_without_hash_koreader(&library).await
        }
        TaskKind::FindBooksToConvert { library_id } => {
            let Some(library) = find_library(s, library_id, task).await? else {
                return Ok(());
            };
            let books = book_converter::get_convertible_books(s, &library).await?;
            emitter.convert_book_to_cbz(books, priority + 1).await
        }
        TaskKind::FindBooksWithMissingPageHash { library_id } => {
            let Some(library) = find_library(s, library_id, task).await? else {
                return Ok(());
            };
            let ids = page_hash_lifecycle::get_book_ids_with_missing_page_hash(s, &library).await?;
            emitter.hash_book_pages(ids, priority + 1).await
        }
        TaskKind::FindDuplicatePagesToDelete { library_id } => {
            let Some(library) = find_library(s, library_id, task).await? else {
                return Ok(());
            };
            let pages = page_hash_lifecycle::get_book_pages_to_delete_automatically(s, &library).await?;
            emitter.remove_duplicate_pages(pages, priority + 1).await
        }
        TaskKind::EmptyTrash { library_id } => match find_library(s, library_id, task).await? {
            Some(library) => library_content_lifecycle::empty_trash(s, &library).await,
            None => Ok(()),
        },
        TaskKind::AnalyzeBook { book_id } => {
            let Some(book) = find_book(s, book_id, task).await? else {
                return Ok(());
            };
            let actions = book_lifecycle::analyze_and_persist(s, &book).await?;
            if actions.contains(&BookAction::GenerateThumbnail) {
                emitter
                    .generate_book_thumbnail(vec![book.id.clone()], priority + 1)
                    .await?;
            }
            if actions.contains(&BookAction::RefreshMetadata) {
                emitter
                    .refresh_book_metadata(&[book], BookMetadataPatchCapability::ALL, priority + 1)
                    .await?;
            }
            Ok(())
        }
        TaskKind::GenerateBookThumbnail { book_id } => match find_book(s, book_id, task).await? {
            Some(book) => book_lifecycle::generate_thumbnail_and_persist(s, &book).await,
            None => Ok(()),
        },
        TaskKind::RefreshBookMetadata { book_id, capabilities } => {
            let Some(book) = find_book(s, book_id, task).await? else {
                return Ok(());
            };
            book_metadata_lifecycle::refresh_metadata(s, &book, capabilities).await?;
            emitter.refresh_series_metadata(&book.series_id, priority - 1).await
        }
        TaskKind::RefreshSeriesMetadata { series_id } => {
            let Some(series) = find_series(s, series_id, task).await? else {
                return Ok(());
            };
            series_metadata_lifecycle::refresh_metadata(s, &series).await?;
            emitter.aggregate_series_metadata(&series.id, priority).await
        }
        TaskKind::AggregateSeriesMetadata { series_id } => match find_series(s, series_id, task).await? {
            Some(series) => series_metadata_lifecycle::aggregate_metadata(s, &series).await,
            None => Ok(()),
        },
        TaskKind::RefreshBookLocalArtwork { book_id } => match find_book(s, book_id, task).await? {
            Some(book) => local_artwork_lifecycle::refresh_book_local_artwork(s, &book).await,
            None => Ok(()),
        },
        TaskKind::RefreshSeriesLocalArtwork { series_id } => match find_series(s, series_id, task).await? {
            Some(series) => local_artwork_lifecycle::refresh_series_local_artwork(s, &series).await,
            None => Ok(()),
        },
        TaskKind::ImportBook {
            source_file,
            series_id,
            copy_mode,
            destination_name,
            upgrade_book_id,
        } => {
            let Some(series) = find_series(s, series_id, task).await? else {
                return Ok(());
            };
            let (name, upgrade) = (destination_name.as_deref(), upgrade_book_id.as_deref());
            let source = Path::new(source_file);
            let book = book_importer::import_book(s, source, &series, *copy_mode, name, upgrade).await?;
            emitter.analyze_book(&[book], priority + 1).await
        }
        TaskKind::ConvertBook { book_id } => match find_book(s, book_id, task).await? {
            Some(book) => book_converter::convert_to_cbz(s, &book).await,
            None => Ok(()),
        },
        TaskKind::RepairExtension { book_id } => match find_book(s, book_id, task).await? {
            Some(book) => book_converter::repair_extension(s, &book).await,
            None => Ok(()),
        },
        TaskKind::RemoveHashedPages { book_id, pages } => {
            let Some(book) = find_book(s, book_id, task).await? else {
                return Ok(());
            };
            match book_page_editor::remove_hashed_pages(s, &book, pages).await? {
                Some(BookAction::GenerateThumbnail) => {
                    emitter.generate_book_thumbnail(vec![book.id], priority + 1).await
                }
                _ => Ok(()),
            }
        }
        TaskKind::HashBook { book_id } => match find_book(s, book_id, task).await? {
            Some(book) => book_lifecycle::hash_and_persist(s, &book).await,
            None => Ok(()),
        },
        TaskKind::HashBookKoreader { book_id } => match find_book(s, book_id, task).await? {
            Some(book) => book_lifecycle::hash_koreader_and_persist(s, &book).await,
            None => Ok(()),
        },
        TaskKind::HashBookPages { book_id } => match find_book(s, book_id, task).await? {
            Some(book) => book_lifecycle::hash_pages_and_persist(s, &book).await,
            None => Ok(()),
        },
        TaskKind::RebuildIndex { entities } => search_index_lifecycle::rebuild_index(s, entities.as_deref()).await,
        // only the original server adds this task, for its own index
        TaskKind::UpgradeIndex {} => Ok(()),
        TaskKind::DeleteBook { book_id } => {
            let Some(book) = find_book(s, book_id, task).await? else {
                return Ok(());
            };
            if !book.oneshot {
                return book_lifecycle::delete_book_files(s, &book).await;
            }
            match find_series(s, &book.series_id, task).await? {
                Some(series) => series_lifecycle::delete_series_files(s, &series).await,
                None => Ok(()),
            }
        }
        TaskKind::DeleteSeries { series_id } => match find_series(s, series_id, task).await? {
            Some(series) => series_lifecycle::delete_series_files(s, &series).await,
            None => Ok(()),
        },
        TaskKind::FindBookThumbnailsToRegenerate { for_bigger_result_only } => {
            let ids = book_lifecycle::find_book_thumbnails_to_regenerate(s, *for_bigger_result_only).await?;
            emitter.generate_book_thumbnail(ids, priority).await
        }
    }
}

async fn find_library(s: &Services, id: &str, task: &Task) -> Result<Option<Library>> {
    let library = dao::library::find_by_id_or_null(&mut s.read().await?, id).await?;
    Ok(warn_if_missing(library, "Library", task))
}

async fn find_series(s: &Services, id: &str, task: &Task) -> Result<Option<Series>> {
    let series = dao::series::find_by_id_or_null(&mut s.read().await?, id).await?;
    Ok(warn_if_missing(series, "Series", task))
}

async fn find_book(s: &Services, id: &str, task: &Task) -> Result<Option<Book>> {
    let book = dao::book::find_by_id_or_null(&mut s.read().await?, id).await?;
    Ok(warn_if_missing(book, "Book", task))
}

fn warn_if_missing<T>(found: Option<T>, name: &str, task: &Task) -> Option<T> {
    if found.is_none() {
        tracing::warn!("Cannot execute task {task:?}: {name} does not exist");
    }
    found
}
