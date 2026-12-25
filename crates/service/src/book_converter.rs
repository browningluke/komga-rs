//! Ports `BookConverter.kt`.
use crate::book_archive::{self, NewArchive};
use crate::book_lifecycle::with_media;
use crate::new_file::{
    NewFile, already_exists, exists, is_unchanged, not_found, place_and_commit, scan_as, temporary_path,
};
use crate::path::{extension, name, name_without_extension};
use crate::services::{Services, blocking, uninterrupted};
use komga_core::event::DomainEvent;
use komga_core::model::{Book, HistoricalEvent, Library, Media, MediaStatus, MediaType, restore_hash_from};
use komga_core::{Error, Result};
use komga_db::{Conn, dao};
use std::path::{Path, PathBuf};

const CONVERTIBLE_TYPES: [MediaType; 2] = [MediaType::Rar4, MediaType::Rar5];
const REPAIRABLE_TYPES: [MediaType; 5] = [
    MediaType::Rar4,
    MediaType::Rar5,
    MediaType::Zip,
    MediaType::Pdf,
    MediaType::Epub,
];

pub async fn get_convertible_books(s: &Services, library: &Library) -> Result<Vec<Book>> {
    if !library.convert_to_cbz {
        tracing::info!("CBZ conversion is not enabled, skipping");
        return Ok(vec![]);
    }
    let types = CONVERTIBLE_TYPES.map(MediaType::as_str);
    let mut c = s.read().await?;
    let books = dao::book::find_all_by_library_id_and_media_types(&mut c, &library.id, &types).await?;
    tracing::info!("Found {} books to convert", books.len());
    Ok(books)
}

pub async fn get_mismatched_extension_books(c: &mut Conn, library: &Library) -> Result<Vec<Book>> {
    let mut books = vec![];
    for t in REPAIRABLE_TYPES {
        let (media_type, extension) = (t.as_str(), t.file_extension());
        books.extend(
            dao::book::find_all_by_library_id_and_mismatched_extension(c, &library.id, media_type, extension).await?,
        );
    }
    Ok(books)
}

pub async fn convert_to_cbz(s: &Services, book: &Book) -> Result<()> {
    let library = dao::library::find_by_id(&mut s.read().await?, &book.library_id).await?;
    delete_unfinished(book).await?;
    if is_in_trash(book) {
        return Ok(());
    }
    if !library.convert_to_cbz {
        tracing::info!(
            "Book conversion is disabled for the library, it may have changed since the task was submitted, skipping"
        );
        return Ok(());
    }
    if s.failed_conversions.contains(&book.id) {
        tracing::info!("Book conversion already failed before, skipping");
        return Ok(());
    }
    let scanned = book.clone();
    if !blocking(move || is_unchanged(&scanned)).await? {
        tracing::info!("Book has changed on disk, skipping");
        return Ok(());
    }
    let original = with_media(s, book).await?;
    let media_type = media_type_in(&original.media, &CONVERTIBLE_TYPES, "converted")?;
    tracing::debug!("Converting from {}", media_type.as_str());
    if original.media.status != MediaStatus::Ready {
        return Err(Error::MediaNotReady);
    }

    let destination = with_extension(&book.path(), "cbz");
    let to = destination.clone();
    let created = blocking(move || {
        if exists(&to) {
            return Err(already_exists(&to));
        }
        book_archive::create(&original, &original.media.pages, &to, library.analyze_dimensions)
    })
    .await;
    if let Err(Error::BookConversion(_)) = &created {
        s.failed_conversions.insert(&book.id);
    }
    let (archive, services, book) = (created?, s.clone(), book.clone());
    uninterrupted(async move { replace_by_archive(&services, book, archive, destination).await }).await
}

async fn replace_by_archive(s: &Services, book: Book, archive: NewArchive, destination: PathBuf) -> Result<()> {
    let _lock = s.lock_library(&book.library_id).await;
    let NewArchive {
        file,
        book: mut converted,
        mut media,
    } = archive;
    let mut c = s.begin().await?;
    if !is_same_in_database(&mut c, &book).await? {
        tracing::info!("Book has changed, skipping");
        return Ok(());
    }
    converted.oneshot = book.oneshot;
    let previous = dao::media::find_by_id(&mut c, &book.id).await?;
    media.pages = restore_hash_from(media.pages, &previous.pages);
    dao::book::update(&mut c, &converted).await?;
    dao::media::update(&mut c, &media).await?;
    update_oneshot_series(&mut c, &converted).await?;
    // it's only saved once the file is deleted, but it comes first in the history
    let deleted = HistoricalEvent::book_file_deleted(&book, "File was deleted after conversion to CBZ");
    dao::historical_event::insert(&mut c, &HistoricalEvent::book_converted(&converted, &book)).await?;
    place_and_commit(s, c, &converted, move || NewFile::Temporary(file).place(&destination)).await?;
    s.events.publish(DomainEvent::BookUpdated(converted));

    let old = book.path();
    let is_deleted = blocking(move || {
        if !is_unchanged(&book)? {
            tracing::warn!("Not deleting a file which has changed: {}", book.url);
            return Ok(false);
        }
        std::fs::remove_file(book.path())?;
        Ok(true)
    });
    if is_deleted.await? {
        tracing::info!("Deleted old file: {}", old.display());
        let mut c = s.begin().await?;
        dao::historical_event::insert(&mut c, &deleted).await?;
        c.commit().await?;
    }
    Ok(())
}

pub async fn repair_extension(s: &Services, book: &Book) -> Result<()> {
    if is_in_trash(book) {
        return Ok(());
    }
    let library = dao::library::find_by_id(&mut s.read().await?, &book.library_id).await?;
    if !library.repair_extensions {
        tracing::info!(
            "Repair extensions is disabled for the library, it may have changed since the task was submitted, skipping"
        );
        return Ok(());
    }
    if s.skipped_repairs.contains(&book.id) {
        tracing::info!("Extension repair has already been skipped before, skipping");
        return Ok(());
    }
    let path = book.path();
    let check = path.clone();
    blocking(move || if check.exists() { Ok(()) } else { Err(not_found(&check)) }).await?;
    let media = dao::media::find_by_id(&mut s.read().await?, &book.id).await?;
    let media_type = media_type_in(&media, &REPAIRABLE_TYPES, "repaired")?;

    let file_name = name(&path);
    let extension = extension(&file_name);
    if extension.to_lowercase() == "epub" && media_type == MediaType::Zip {
        s.skipped_repairs.insert(&book.id);
        tracing::info!(
            "EPUB file detected as zip should not be repaired, skipping: {}",
            path.display()
        );
        return Ok(());
    }
    if extension == media_type.file_extension() {
        // like in the original, it still fails below the first time, because the destination is the file itself
        tracing::info!("Media type and extension ({extension}) already match, skipping");
        s.skipped_repairs.insert(&book.id);
    }
    let destination = with_extension(&path, media_type.file_extension());
    let (services, book) = (s.clone(), book.clone());
    uninterrupted(async move { rename_book(&services, book, destination).await }).await
}

async fn rename_book(s: &Services, book: Book, destination: PathBuf) -> Result<()> {
    let _lock = s.lock_library(&book.library_id).await;
    let (path, to, known) = (book.path(), destination.clone(), book.clone());
    let scanned = blocking(move || {
        if exists(&to) {
            return Err(already_exists(&to));
        }
        // the changes would never be noticed after this
        if !is_unchanged(&known)? {
            return Ok(None);
        }
        scan_as(&path, &to).map(Some)
    });
    let Some(scanned) = scanned.await? else {
        tracing::info!("Book has changed on disk, skipping");
        return Ok(());
    };
    let repaired = Book {
        id: book.id.clone(),
        series_id: book.series_id.clone(),
        library_id: book.library_id.clone(),
        oneshot: book.oneshot,
        ..scanned
    };
    let mut c = s.begin().await?;
    if !is_same_in_database(&mut c, &book).await? {
        tracing::info!("Book has changed, skipping");
        return Ok(());
    }
    dao::book::update(&mut c, &repaired).await?;
    update_oneshot_series(&mut c, &repaired).await?;
    tracing::info!("Renaming {} to {}", book.url, repaired.url);
    let file = NewFile::Original(book.path());
    place_and_commit(s, c, &repaired, move || file.place(&destination)).await
}

/// The file at the address of a deleted book belongs to another book, if there is one.
pub(crate) fn is_in_trash(book: &Book) -> bool {
    if book.deleted_date.is_some() {
        tracing::info!("Book is in the trash, skipping: {}", book.url);
    }
    book.deleted_date.is_some()
}

/// A scan or a user can have changed it since the task started.
pub(crate) async fn is_same_in_database(c: &mut Conn, book: &Book) -> Result<bool> {
    let current = dao::book::find_by_id_or_null(c, &book.id).await?;
    Ok(current.is_some_and(|b| {
        b.deleted_date == book.deleted_date
            && (b.url, b.file_size, b.file_last_modified) == (book.url.clone(), book.file_size, book.file_last_modified)
    }))
}

/// The series of a one-shot has the address of its book. The original doesn't change it here, and the next scan then
/// replaces the series by a new one, without the read progress and metadata.
async fn update_oneshot_series(c: &mut Conn, book: &Book) -> Result<()> {
    if !book.oneshot {
        return Ok(());
    }
    if let Some(mut series) = dao::series::find_by_id_or_null(c, &book.series_id).await? {
        series.url = book.url.clone();
        series.file_last_modified = book.file_last_modified;
        dao::series::update(c, &series, true).await?;
    }
    Ok(())
}

/// Of a server which was killed during a conversion.
pub(crate) async fn delete_unfinished(book: &Book) -> Result<()> {
    let (path, id) = (book.path(), book.id.clone());
    blocking(move || temporary_path(path.parent().unwrap_or(Path::new("/")), &id).map(drop)).await
}

pub(crate) fn media_type_in(media: &Media, types: &[MediaType], action: &str) -> Result<MediaType> {
    let media_type = media.media_type.as_deref().unwrap_or("null");
    let found = types.iter().find(|t| t.as_str() == media_type);
    found.copied().ok_or_else(|| {
        let types = types.iter().map(|t| t.as_str()).collect::<Vec<_>>().join(", ");
        Error::MediaUnsupported {
            message: format!("{media_type} cannot be {action}. Must be one of [{types}]"),
            code: String::new(),
        }
    })
}

fn with_extension(path: &Path, extension: &str) -> PathBuf {
    let name = name(path);
    path.with_file_name(format!("{}.{extension}", name_without_extension(&name)))
}
