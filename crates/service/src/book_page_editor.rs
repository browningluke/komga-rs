//! Ports `BookPageEditor.kt`.
use crate::book_archive::{self, NewArchive};
use crate::book_converter::{delete_unfinished, is_in_trash, is_same_in_database, media_type_in};
use crate::book_lifecycle::with_media;
use crate::new_file::{NewFile, is_unchanged, place_and_commit};
use crate::services::{Services, blocking, uninterrupted};
use komga_core::event::DomainEvent;
use komga_core::model::{
    Book, BookAction, BookPage, BookPageNumbered, HistoricalEvent, MediaStatus, MediaType, restore_hash_from,
};
use komga_core::{Error, Result};
use komga_db::dao;

const CONVERTIBLE_TYPES: [MediaType; 1] = [MediaType::Zip];

/// Returns what has to be done next.
pub async fn remove_hashed_pages(
    s: &Services,
    book: &Book,
    pages_to_delete: &[BookPageNumbered],
) -> Result<Option<BookAction>> {
    delete_unfinished(book).await?;
    if is_in_trash(book) {
        return Ok(None);
    }
    if s.failed_page_removals.contains(&book.id) {
        tracing::info!("Book page removal already failed before, skipping");
        return Ok(None);
    }
    let scanned = book.clone();
    if !blocking(move || is_unchanged(&scanned)).await? {
        tracing::info!("Book has changed on disk, skipping");
        return Ok(None);
    }
    let original = with_media(s, book).await?;
    media_type_in(&original.media, &CONVERTIBLE_TYPES, "converted")?;
    if original.media.status != MediaStatus::Ready {
        return Err(Error::MediaNotReady);
    }

    let is_deleted = |page: &BookPage, number: i32| {
        pages_to_delete.iter().any(|d| {
            d.page.file_hash == page.file_hash
                && d.page.media_type == page.media_type
                && d.page.file_name == page.file_name
                && d.page_number == number
        })
    };
    let pages = original.media.pages.iter().zip(1..);
    let to_keep: Vec<BookPage> = pages
        .filter(|(page, number)| !is_deleted(page, *number))
        .map(|(page, _)| page.clone())
        .collect();
    if original.media.pages.len() != to_keep.len() + pages_to_delete.len() {
        tracing::info!(
            "Should be removing {} pages from book, but count doesn't add up, skipping",
            pages_to_delete.len()
        );
        return Ok(None);
    }
    tracing::info!(
        "Start removal of {} pages for book: {}",
        pages_to_delete.len(),
        book.url
    );

    let library = dao::library::find_by_id(&mut s.read().await?, &book.library_id).await?;
    let path = book.path();
    let created = blocking(move || book_archive::create(&original, &to_keep, &path, library.analyze_dimensions)).await;
    if let Err(Error::BookConversion(_)) = &created {
        s.failed_page_removals.insert(&book.id);
    }
    let (archive, services) = (created?, s.clone());
    let (book, deleted) = (book.clone(), pages_to_delete.to_vec());
    let is_replaced = uninterrupted(async move { replace_file(&services, book, archive, &deleted).await }).await?;
    let is_first_deleted = pages_to_delete.iter().any(|p| p.page_number == 1);
    Ok((is_replaced && is_first_deleted).then_some(BookAction::GenerateThumbnail))
}

/// False if the book has changed meanwhile.
async fn replace_file(s: &Services, book: Book, archive: NewArchive, deleted: &[BookPageNumbered]) -> Result<bool> {
    let _lock = s.lock_library(&book.library_id).await;
    let NewArchive {
        file,
        book: mut new,
        mut media,
    } = archive;
    let mut c = s.begin().await?;
    if !is_same_in_database(&mut c, &book).await? {
        tracing::info!("Book has changed, skipping");
        return Ok(false);
    }
    new.oneshot = book.oneshot;
    let previous = dao::media::find_by_id(&mut c, &book.id).await?;
    media.pages = restore_hash_from(media.pages, &previous.pages);
    dao::book::update(&mut c, &new).await?;
    dao::media::update(&mut c, &media).await?;
    // like in the original, several pages of a book with the same hash count for one
    let mut known = vec![];
    for page in deleted {
        known.extend(dao::page_hash::find_known(&mut c, &page.page.file_hash).await?);
    }
    for mut hash in known {
        hash.delete_count += 1;
        dao::page_hash::update(&mut c, &hash).await?;
    }
    for page in deleted {
        dao::historical_event::insert(&mut c, &HistoricalEvent::duplicate_page_deleted(&book, page)).await?;
    }
    place_and_commit(s, c, &new, move || {
        if !is_unchanged(&book)? {
            let message = format!("Book has changed on disk while its pages were removed: {}", book.url);
            return Err(Error::IllegalState(message));
        }
        NewFile::Temporary(file).replace(&book.path())
    })
    .await?;
    s.events.publish(DomainEvent::BookUpdated(new));
    Ok(true)
}
