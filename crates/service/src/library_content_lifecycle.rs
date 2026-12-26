//! Updates the database from the files of a library. Ports `LibraryContentLifecycle.kt`.
//!
//! Books which disappear go to the trash. When the same file is found again somewhere else, what users did with the
//! book is moved to the new one. Files are read before each transaction, so that adding a book and restoring it happen
//! together: if the server stops in between, the next scan continues without losing anything.
use crate::file_system_scanner::{self, ScanOptions};
use crate::series_lifecycle::{add_books_in, create_series_in};
use crate::services::{Services, blocking};
use crate::{book_lifecycle, read_list_lifecycle, series_collection_lifecycle, series_lifecycle};
use chrono::NaiveDateTime;
use indexmap::IndexSet;
use komga_core::event::DomainEvent;
use komga_core::language::date_not_equals;
use komga_core::model::{
    Book, BookMetadataPatchCapability, Library, MediaStatus, Series, Sidecar, SidecarSource, SidecarType,
    ThumbnailType, local_now,
};
use komga_core::page::Pageable;
use komga_core::search::{BookCondition, BooleanOp, Equality, SearchContext, SeriesCondition};
use komga_core::task::DEFAULT_PRIORITY;
use komga_core::{Error, Result};
use komga_db::dao::book::DeletedBook;
use komga_db::dao::thumbnail::ThumbnailOwner;
use komga_db::{Conn, dao};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering;

/// Sidecars saved in the same transaction.
const SIDECARS_BATCH_SIZE: usize = 500;

/// With `scan_deep`, books are also compared in directories whose date did not change.
///
/// Fails with [`Error::DirectoryNotFound`] if the library is not accessible, and nothing is deleted then.
pub async fn scan_root_folder(s: &Services, library: &Library, scan_deep: bool) -> Result<()> {
    let _lock = s.lock_library(&library.id).await;
    tracing::info!("Scan root folder for library: {} ({})", library.name, library.root);
    let start = std::time::Instant::now();
    let (root, options) = (library.path(), ScanOptions::from(library));
    let scan = blocking(move || file_system_scanner::scan_root_folder(&root, &options)).await;
    if let Err(Error::DirectoryNotFound { .. }) = &scan {
        set_unavailable(s, &library.id, true).await?;
    }
    let mut scan = scan?;
    if library.unavailable_date.is_some() {
        set_unavailable(s, &library.id, false).await?;
    }
    for (series, books) in &mut scan.series {
        series.library_id = library.id.clone();
        for book in books {
            book.library_id = library.id.clone();
        }
    }
    let is_empty = scan.series.is_empty();

    // has to be done first, so that books which have moved are in the trash
    let mut series_to_sort = delete_missing(s, library, &scan.series, &scan.unreadable).await?;
    let series_with_deleted_books = series_to_sort.clone();

    let mut trash = Trash::default();
    for (series, books) in scan.series {
        let mut c = s.read().await?;
        let existing =
            dao::series::find_not_deleted_by_library_id_and_url_or_null(&mut c, &library.id, &series.url).await?;
        drop(c);
        let Some(existing) = existing else {
            series_to_sort.insert(series.id.clone());
            add_series(s, &mut trash, series, books).await?;
            continue;
        };
        // the date of a directory is not always reliable, for example on network shares
        let changed = date_not_equals(series.file_last_modified, existing.file_last_modified)
            || series_with_deleted_books.contains(&existing.id);
        if changed || scan_deep {
            series_to_sort.insert(existing.id.clone());
            update_series(s, &mut trash, &series, existing, books, changed).await?;
        }
    }
    drop(trash);

    // from a scan which was interrupted
    let mut c = s.read().await?;
    series_to_sort.extend(dao::book::find_all_series_ids_with_unsorted_books(&mut c, &library.id).await?);
    drop(c);
    for id in series_to_sort {
        let series = dao::series::find_by_id_or_null(&mut s.read().await?, &id).await?;
        if let Some(series) = series {
            series_lifecycle::sort_books(s, &series).await?;
            s.task_emitter.refresh_series_metadata(&id, DEFAULT_PRIORITY).await?;
        }
    }

    update_sidecars(s, library, scan.sidecars).await?;

    if library.empty_trash_after_scan && is_empty {
        tracing::warn!("No books were found, the trash is not emptied in case the files are only missing for now");
        cleanup_empty_sets(s).await?;
    } else if library.empty_trash_after_scan {
        match find_unreadable_book(s, library, &scan.unreadable).await? {
            Some(url) => {
                tracing::warn!("The trash is not emptied, because some books could not be read, like {url}");
                cleanup_empty_sets(s).await?;
            }
            None => empty_trash_locked(s, library).await?,
        }
    } else {
        cleanup_empty_sets(s).await?;
    }
    tracing::info!("Library updated in {:?}", start.elapsed());
    s.events.publish(DomainEvent::LibraryScanned(library.clone()));
    Ok(())
}

async fn set_unavailable(s: &Services, library_id: &str, unavailable: bool) -> Result<()> {
    let mut c = s.begin().await?;
    // it can have changed during the scan
    let Some(mut library) = dao::library::find_by_id_or_null(&mut c, library_id).await? else {
        return Ok(());
    };
    library.unavailable_date = unavailable.then(local_now);
    dao::library::update(&mut c, &library).await?;
    c.commit().await?;
    s.events.publish(DomainEvent::LibraryUpdated(library));
    Ok(())
}

/// Whether something is, or is below, one of the paths which could not be read.
fn is_unreadable(url: &str, unreadable: &[String]) -> bool {
    let is_below = |path: &String| {
        let rest = url.strip_prefix(path.trim_end_matches('/'));
        rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    unreadable.iter().any(is_below)
}

/// The address of a known book which could not be read, also if it's in the trash. Directories which never had books don't
/// matter, like `lost+found`.
async fn find_unreadable_book(s: &Services, library: &Library, unreadable: &[String]) -> Result<Option<String>> {
    if unreadable.is_empty() {
        return Ok(None);
    }
    let urls = dao::book::find_all_urls_by_library_id(&mut s.read().await?, &library.id).await?;
    Ok(urls.into_iter().find(|url| is_unreadable(url, unreadable)))
}

/// Moves to the trash what is not on disk anymore, except what could not be read. Returns the ids of the series which
/// only lost some of their books.
async fn delete_missing(
    s: &Services,
    library: &Library,
    scanned: &[(Series, Vec<Book>)],
    unreadable: &[String],
) -> Result<IndexSet<String>> {
    if scanned.is_empty() {
        tracing::info!("Scan returned no series, soft deleting all existing series");
    }
    let urls: Vec<String> = scanned.iter().map(|(series, _)| series.url.clone()).collect();
    let mut series =
        dao::series::find_all_not_deleted_by_library_id_and_url_not_in(&mut s.read().await?, &library.id, &urls)
            .await?;
    series.retain(|s| !is_unreadable(&s.url, unreadable));
    if !series.is_empty() {
        tracing::info!("Soft deleting {} series not on disk anymore", series.len());
        series_lifecycle::soft_delete_many(s, series).await?;
    }

    let books = scanned.iter().flat_map(|(_, books)| books);
    let urls: Vec<String> = books.map(|b| b.url.clone()).collect();
    let mut books =
        dao::book::find_all_not_deleted_by_library_id_and_url_not_in(&mut s.read().await?, &library.id, &urls).await?;
    books.retain(|b| !is_unreadable(&b.url, unreadable));
    let series_ids = books.iter().map(|b| b.series_id.clone()).collect();
    if !books.is_empty() {
        tracing::info!("Soft deleting {} books not on disk anymore", books.len());
        book_lifecycle::soft_delete_many(s, books).await?;
    }
    Ok(series_ids)
}

async fn add_series(s: &Services, trash: &mut Trash, series: Series, mut books: Vec<Book>) -> Result<()> {
    tracing::info!("Adding new series: {} with {} books", series.url, books.len());
    trash.compute_hashes(s, &mut books).await?;

    let mut c = s.begin().await?;
    let mut changes = Changes::default();
    create_series_in(&mut c, &series).await?;
    changes.events.push(DomainEvent::SeriesAdded(series.clone()));
    let books = add_books_in(&mut c, &series, books).await?;
    changes.events.extend(books.iter().cloned().map(DomainEvent::BookAdded));
    match trash.find_series(&mut c, &books).await? {
        Some(deleted) => {
            tracing::info!("Match found, restore series {} into {}", deleted.url, series.url);
            restore_series(&mut c, &deleted.id, &series.id).await?;
            try_restore_books(&mut c, trash, &books, Some(&deleted.id), &mut changes).await?;
            // unlike in the original, books which were not restored stay in the trash
            if dao::book::find_all_ids_by_series_id(&mut c, &deleted.id)
                .await?
                .is_empty()
            {
                let events = series_lifecycle::delete_in(&mut c, vec![deleted]).await?;
                changes.events.extend(events);
            }
        }
        None => try_restore_books(&mut c, trash, &books, None, &mut changes).await?,
    }
    c.commit().await?;
    changes.publish(s).await
}

/// `changed` is false if this is only a deep scan.
async fn update_series(
    s: &Services,
    trash: &mut Trash,
    scanned: &Series,
    existing: Series,
    scanned_books: Vec<Book>,
    changed: bool,
) -> Result<()> {
    let existing_books = dao::book::find_all_by_series_id(&mut s.read().await?, &existing.id).await?;
    let existing_books: HashMap<&str, &Book> = existing_books
        .iter()
        .filter(|b| b.deleted_date.is_none())
        .map(|b| (b.url.as_str(), b))
        .collect();
    let (mut to_add, mut to_update) = (vec![], vec![]);
    for book in scanned_books {
        match existing_books.get(book.url.as_str()) {
            None => to_add.push(book),
            Some(existing) if date_not_equals(book.file_last_modified, existing.file_last_modified) => {
                // the content is only compared when it can be the same
                let can_be_same = existing.file_size == book.file_size && !existing.file_hash.trim().is_empty();
                let hash = match can_be_same {
                    true => book_lifecycle::compute_hash(book.path()).await?,
                    false => String::new(),
                };
                let is_same = can_be_same && hash == existing.file_hash;
                to_update.push((existing.id.clone(), book, hash, is_same));
            }
            Some(_) => {}
        }
    }
    trash.compute_hashes(s, &mut to_add).await?;
    if !changed && to_add.is_empty() && to_update.is_empty() {
        return Ok(());
    }

    let mut c = s.begin().await?;
    let mut changes = Changes::default();
    if changed {
        tracing::info!("Series changed on disk, updating: {}", existing.url);
        if let Some(mut series) = dao::series::find_by_id_or_null(&mut c, &existing.id).await? {
            series.file_last_modified = scanned.file_last_modified;
            dao::series::update(&mut c, &series, true).await?;
        }
    }
    for (id, scanned, hash, is_same) in to_update {
        // it can have changed while files were read
        let Some(mut book) = dao::book::find_by_id_or_null(&mut c, &id).await? else {
            continue;
        };
        book.file_last_modified = scanned.file_last_modified;
        book.file_size = scanned.file_size;
        if is_same {
            tracing::info!("Book changed on disk, but still has the same hash: {}", book.url);
        } else {
            tracing::info!("Book changed on disk, update and reset media status: {}", book.url);
            book.file_hash = hash;
            book.file_hash_koreader.clear();
            let mut media = dao::media::find_by_id(&mut c, &id).await?;
            media.status = MediaStatus::Outdated;
            dao::media::update(&mut c, &media).await?;
        }
        dao::book::update(&mut c, &book).await?;
    }
    if !to_add.is_empty() {
        tracing::info!("Adding {} new books to: {}", to_add.len(), existing.url);
        let books = add_books_in(&mut c, &existing, to_add).await?;
        changes.events.extend(books.iter().cloned().map(DomainEvent::BookAdded));
        try_restore_books(&mut c, trash, &books, None, &mut changes).await?;
    }
    c.commit().await?;
    changes.publish(s).await
}

/// What has to be done after a commit.
#[derive(Default)]
struct Changes {
    events: Vec<DomainEvent>,
    /// Books whose title was not chosen by a user.
    to_refresh_title: Vec<Book>,
}

impl Changes {
    async fn publish(self, s: &Services) -> Result<()> {
        for event in self.events {
            s.events.publish(event);
        }
        s.task_emitter
            .refresh_book_metadata(
                &self.to_refresh_title,
                &[BookMetadataPatchCapability::Title],
                DEFAULT_PRIORITY,
            )
            .await
    }
}

/// Whether a deleted book has the same content as a new one. Without a hash, it has to be at the same address with the
/// same date. Their sizes are already the same.
fn is_same_file(hash: &str, url: &str, date: NaiveDateTime, new: &Book) -> bool {
    if hash.trim().is_empty() || new.file_hash.trim().is_empty() {
        url == new.url && !date_not_equals(date, new.file_last_modified)
    } else {
        hash == new.file_hash
    }
}

/// The deleted books of all libraries.
#[derive(Default)]
struct Trash {
    /// The value of `soft_deletions` when it was loaded.
    version: Option<u64>,
    /// The oldest books first.
    books_by_size: HashMap<i64, Vec<DeletedBook>>,
}

impl Trash {
    /// Another scan or a user can have deleted books since the last time.
    async fn refresh(&mut self, s: &Services) -> Result<()> {
        let version = Some(s.soft_deletions.load(Ordering::SeqCst));
        if self.version == version {
            return Ok(());
        }
        self.books_by_size.clear();
        for book in dao::book::find_all_deleted(&mut s.read().await?).await? {
            self.books_by_size.entry(book.file_size).or_default().push(book);
        }
        self.version = version;
        Ok(())
    }

    /// Hashes the books which have the same size as a deleted one with a hash. The others are not read.
    async fn compute_hashes(&mut self, s: &Services, books: &mut [Book]) -> Result<()> {
        self.refresh(s).await?;
        for book in books {
            let mut same_size = self.books_by_size.get(&book.file_size).into_iter().flatten();
            if same_size.any(|d| !d.file_hash.trim().is_empty()) {
                book.file_hash = book_lifecycle::compute_hash(book.path()).await?;
            }
        }
        Ok(())
    }

    fn find(&self, book: &Book) -> Vec<&DeletedBook> {
        let same_size = self.books_by_size.get(&book.file_size).into_iter().flatten();
        let is_same = |d: &&DeletedBook| is_same_file(&d.file_hash, &d.url, d.file_last_modified, book);
        let mut found: Vec<&DeletedBook> = same_size.filter(is_same).collect();
        if book.file_hash.trim().is_empty() {
            // The same file was deleted several times, without being restored. The last one has the current progress.
            found.reverse();
        }
        found
    }

    fn remove(&mut self, book: &Book) {
        if let Some(books) = self.books_by_size.get_mut(&book.file_size) {
            books.retain(|b| b.id != book.id);
            if books.is_empty() {
                self.books_by_size.remove(&book.file_size);
            }
        }
    }

    /// A deleted series which had exactly the same books, with the same names if possible.
    async fn find_series(&self, c: &mut Conn, books: &[Book]) -> Result<Option<Series>> {
        let Some(first) = books.first() else { return Ok(None) };
        let mut candidates = self.find(first);
        candidates.retain(|d| d.is_series_deleted);
        candidates.sort_by_key(|d| d.name != first.name);
        let candidates: IndexSet<&str> = candidates.into_iter().map(|d| d.series_id.as_str()).collect();
        let content = |books: &[Book]| -> HashSet<(i64, String)> {
            books.iter().map(|b| (b.file_size, b.file_hash.clone())).collect()
        };
        let new_by_url: HashMap<&str, &Book> = books.iter().map(|b| (b.url.as_str(), b)).collect();
        // when some have no hash
        let is_at_same_address = |d: &Book| {
            let new = new_by_url
                .get(d.url.as_str())
                .filter(|new| new.file_size == d.file_size);
            new.is_some_and(|new| is_same_file(&d.file_hash, &d.url, d.file_last_modified, new))
        };
        for id in candidates {
            let deleted = dao::book::find_all_by_series_id(c, id).await?;
            let is_same = match deleted.iter().any(|d| d.file_hash.trim().is_empty()) {
                true => deleted.iter().all(is_at_same_address),
                false => content(&deleted) == content(books),
            };
            if deleted.len() != books.len() || !is_same {
                continue;
            }
            let series = dao::series::find_by_id_or_null(c, id).await?;
            if let Some(series) = series.filter(|s| s.deleted_date.is_some()) {
                return Ok(Some(series));
            }
        }
        Ok(None)
    }
}

/// Restores collections, metadata, and posters uploaded by users. The title is only kept if it's locked.
async fn restore_series(c: &mut Conn, deleted_id: &str, new_id: &str) -> Result<()> {
    let mut metadata = dao::series_metadata::find_by_id(c, deleted_id).await?;
    let new = dao::series_metadata::find_by_id(c, new_id).await?;
    metadata.series_id = new_id.to_owned();
    if !metadata.title_lock {
        metadata.title = new.title;
    }
    if !metadata.title_sort_lock {
        metadata.title_sort = new.title_sort;
    }
    dao::series_metadata::update(c, &metadata).await?;

    move_thumbnails(
        c,
        ThumbnailOwner::Series,
        deleted_id,
        new_id,
        &[ThumbnailType::UserUploaded],
    )
    .await?;

    let context = SearchContext::empty();
    for mut collection in dao::series_collection::find_all_containing_series_id(c, deleted_id, &context).await? {
        for id in collection.series_ids.iter_mut().filter(|id| *id == deleted_id) {
            *id = new_id.to_owned();
        }
        dao::series_collection::update(c, &collection).await?;
    }
    Ok(())
}

pub(crate) async fn move_thumbnails(
    c: &mut Conn,
    owner: ThumbnailOwner,
    from_id: &str,
    to_id: &str,
    types: &[ThumbnailType],
) -> Result<()> {
    for mut thumbnail in dao::thumbnail::find_all_by_owner_id_and_type(c, owner, from_id, types).await? {
        thumbnail.owner_id = to_id.to_owned();
        dao::thumbnail::update(c, owner, &thumbnail).await?;
    }
    Ok(())
}

/// Matches each new book with a deleted one which has the same size and hash. If there are several, the best one has the
/// same name, then is in the series which is replaced, then is in a series which still exists, because the others can
/// match a whole series later. Then it's the oldest, or the newest if they have no hash.
async fn try_restore_books(
    c: &mut Conn,
    trash: &mut Trash,
    books: &[Book],
    replaced_series_id: Option<&str>,
    changes: &mut Changes,
) -> Result<()> {
    for book in books {
        let mut candidates = trash.find(book);
        // the first ones are false
        candidates.sort_by_key(|d| {
            let is_replaced = replaced_series_id == Some(d.series_id.as_str());
            (d.name != book.name, !is_replaced, d.is_series_deleted)
        });
        let candidates: Vec<String> = candidates.into_iter().map(|d| d.id.clone()).collect();
        for id in candidates {
            let deleted = dao::book::find_by_id_or_null(c, &id).await?;
            // someone can have emptied the trash
            let is_same = |d: &Book| is_same_file(&d.file_hash, &d.url, d.file_last_modified, book);
            let deleted = deleted.filter(|d| d.deleted_date.is_some() && is_same(d));
            if let Some(deleted) = deleted {
                tracing::info!("Match found, restore book {} into {}", deleted.url, book.url);
                restore_book(c, &deleted, book, changes).await?;
                trash.remove(&deleted);
                break;
            }
        }
    }
    Ok(())
}

/// Restores media, posters, metadata, read progress, and read lists. The title is only kept if it's locked.
async fn restore_book(c: &mut Conn, deleted: &Book, book: &Book, changes: &mut Changes) -> Result<()> {
    let restored = Book {
        file_hash_koreader: deleted.file_hash_koreader.clone(),
        ..book.clone()
    };
    dao::book::update(c, &restored).await?;
    dao::media::copy(c, &deleted.id, &book.id).await?;
    let types = [ThumbnailType::Generated, ThumbnailType::UserUploaded];
    move_thumbnails(c, ThumbnailOwner::Book, &deleted.id, &book.id, &types).await?;

    let mut metadata = dao::book_metadata::find_by_id(c, &deleted.id).await?;
    metadata.book_id = book.id.clone();
    if !metadata.title_lock {
        metadata.title = dao::book_metadata::find_by_id(c, &book.id).await?.title;
        changes.to_refresh_title.push(restored);
    }
    dao::book_metadata::update(c, &metadata).await?;

    move_progress_and_read_lists(c, &deleted.id, &book.id).await?;
    book_lifecycle::delete_in(c, std::slice::from_ref(deleted)).await?;
    changes.events.push(DomainEvent::BookDeleted(deleted.clone()));
    Ok(())
}

pub(crate) async fn move_progress_and_read_lists(c: &mut Conn, from_id: &str, to_id: &str) -> Result<()> {
    let mut progresses = dao::read_progress::find_all_by_book_id(c, from_id).await?;
    for progress in &mut progresses {
        progress.book_id = to_id.to_owned();
    }
    dao::read_progress::save_all(c, &progresses).await?;

    let context = SearchContext::empty();
    for mut read_list in dao::read_list::find_all_containing_book_id(c, from_id, &context).await? {
        // like in the original, the numbers start again from 0
        let ids = std::mem::take(&mut read_list.book_ids).into_values();
        let ids = ids.map(|id| if id == from_id { to_id.to_owned() } else { id });
        read_list.book_ids = (0..).zip(ids).collect();
        dao::read_list::update(c, &read_list).await?;
    }
    Ok(())
}

async fn update_sidecars(s: &Services, library: &Library, sidecars: Vec<Sidecar>) -> Result<()> {
    let existing = dao::sidecar::find_all(&mut s.read().await?).await?;
    let urls: HashSet<&str> = sidecars.iter().map(|s| s.url.as_str()).collect();
    let missing: Vec<String> = existing
        .iter()
        .filter(|e| e.library_id == library.id && !urls.contains(e.url.as_str()))
        .map(|e| e.url.clone())
        .collect();
    let dates: HashMap<&str, _> = existing
        .iter()
        .map(|e| (e.url.as_str(), e.last_modified_time))
        .collect();
    let is_changed = |sidecar: &&Sidecar| {
        let date = dates.get(sidecar.url.as_str());
        date.is_none_or(|date| date_not_equals(*date, sidecar.last_modified_time))
    };
    let changed: Vec<&Sidecar> = sidecars.iter().filter(is_changed).collect();
    for batch in changed.chunks(SIDECARS_BATCH_SIZE) {
        // only saved once the tasks are in the queue, so that none is missed
        refresh_from_sidecars(s, library, batch).await?;
        let mut c = s.begin().await?;
        for sidecar in batch {
            dao::sidecar::save(&mut c, &library.id, sidecar).await?;
        }
        c.commit().await?;
    }
    if !missing.is_empty() {
        let mut c = s.begin().await?;
        dao::sidecar::delete_by_library_id_and_urls(&mut c, &library.id, &missing).await?;
        c.commit().await?;
    }
    Ok(())
}

async fn refresh_from_sidecars(s: &Services, library: &Library, sidecars: &[&Sidecar]) -> Result<()> {
    let (mut series_artwork, mut series_metadata) = (vec![], IndexSet::new());
    let (mut books_artwork, mut books_metadata) = (vec![], vec![]);
    let mut c = s.read().await?;
    for sidecar in sidecars {
        let (id, url) = (&library.id, &sidecar.parent_url);
        tracing::info!("Sidecar changed on disk: {}", sidecar.url);
        match sidecar.source {
            SidecarSource::Series => {
                let found = dao::series::find_not_deleted_by_library_id_and_url_or_null(&mut c, id, url).await?;
                match (found, sidecar.kind) {
                    (Some(series), SidecarType::Artwork) => series_artwork.push(series.id),
                    (Some(series), SidecarType::Metadata) => _ = series_metadata.insert(series.id),
                    (None, _) => {}
                }
            }
            SidecarSource::Book => {
                let found = dao::book::find_not_deleted_by_library_id_and_url_or_null(&mut c, id, url).await?;
                match sidecar.kind {
                    SidecarType::Artwork => books_artwork.extend(found),
                    SidecarType::Metadata => books_metadata.extend(found),
                }
            }
        }
    }
    drop(c);
    let emitter = &s.task_emitter;
    emitter
        .refresh_series_local_artwork(series_artwork, DEFAULT_PRIORITY)
        .await?;
    for id in series_metadata {
        emitter.refresh_series_metadata(&id, DEFAULT_PRIORITY).await?;
    }
    emitter
        .refresh_book_local_artwork(&books_artwork, DEFAULT_PRIORITY)
        .await?;
    emitter
        .refresh_book_metadata(&books_metadata, BookMetadataPatchCapability::ALL, DEFAULT_PRIORITY)
        .await
}

/// Permanently deletes the books and series which are in the trash. Waits for the end of a scan, because it can still
/// restore them.
pub async fn empty_trash(s: &Services, library: &Library) -> Result<()> {
    let _lock = s.lock_library(&library.id).await;
    empty_trash_locked(s, library).await
}

async fn empty_trash_locked(s: &Services, library: &Library) -> Result<()> {
    tracing::info!("Empty trash for library: {}", library.name);
    let (context, all) = (SearchContext::empty(), Pageable::unpaged());
    let of_library = || Equality::Is {
        value: library.id.clone(),
    };
    let condition = SeriesCondition::AllOf(vec![
        SeriesCondition::LibraryId(of_library()),
        SeriesCondition::Deleted(BooleanOp::IsTrue),
    ]);
    let series = dao::series::find_all_by_condition(&mut s.read().await?, Some(&condition), &context, &all).await?;
    series_lifecycle::delete_many(s, series.content).await?;

    let condition = BookCondition::AllOf(vec![
        BookCondition::LibraryId(of_library()),
        BookCondition::Deleted(BooleanOp::IsTrue),
    ]);
    let books = dao::book::find_all_by_condition(&mut s.read().await?, Some(&condition), &context, &all).await?;
    let series_ids: IndexSet<String> = books.content.iter().map(|b| b.series_id.clone()).collect();
    book_lifecycle::delete_many(s, books.content).await?;
    for id in series_ids {
        let series = dao::series::find_by_id_or_null(&mut s.read().await?, &id).await?;
        if let Some(series) = series {
            series_lifecycle::sort_books(s, &series).await?;
        }
    }
    cleanup_empty_sets(s).await
}

async fn cleanup_empty_sets(s: &Services) -> Result<()> {
    let settings = s.settings.get();
    if settings.delete_empty_collections {
        series_collection_lifecycle::delete_empty_collections(s).await?;
    }
    if settings.delete_empty_read_lists {
        read_list_lifecycle::delete_empty_read_lists(s).await?;
    }
    Ok(())
}
