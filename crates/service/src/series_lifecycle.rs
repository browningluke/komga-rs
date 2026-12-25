//! Ports `SeriesLifecycle.kt`.
use crate::book_lifecycle::{
    self, EMPTY_FOLDER, check_uploaded, delete_if_empty, delete_sidecars, existing, find_available, is_writable,
    read_thumbnail, sidecar_paths, thumbnails_house_keeping,
};
use crate::metadata_aggregator;
use crate::services::{Services, blocking};
use komga_core::event::DomainEvent;
use komga_core::language::strip_accents;
use komga_core::model::{
    Book, BookMetadata, BookMetadataAggregation, BookMetadataPatchCapability, HistoricalEvent, KomgaUser,
    MarkSelectedPreference, Media, ReadProgress, Series, SeriesCover, SeriesMetadata, Thumbnail, local_now,
};
use komga_core::task::DEFAULT_PRIORITY;
use komga_core::{Error, Result};
use komga_db::dao::thumbnail::ThumbnailOwner;
use komga_db::{Conn, dao};
use komga_media::natsort;
use std::collections::HashMap;
use std::sync::atomic::Ordering;

/// Series deleted in the same transaction.
const BATCH_SIZE: usize = 100;
/// Books sorted in the same transaction.
const SORT_BATCH_SIZE: usize = 500;

/// Numbers the books by name, and requests to import their number again when it has changed.
///
/// A series can have thousands of books, so there are several transactions, and others can write in between.
pub async fn sort_books(s: &Services, series: &Series) -> Result<()> {
    tracing::info!("Sorting books for series: {}", series.url);
    let books = dao::book::find_all_by_series_id(&mut s.read().await?, &series.id).await?;
    let count = books.len();
    let mut books: Vec<(String, Book)> = books.into_iter().map(|b| (sort_key(&b.name), b)).collect();
    books.sort_by(|(a, _), (b, _)| natsort::compare(a, b));
    let mut books: Vec<(i32, Book)> = (1..).zip(books.into_iter().map(|(_, book)| book)).collect();
    // New books are last: if the server stops before the end, the next scan finds them and starts again.
    books.sort_by_key(|(_, book)| book.number == 0);

    let capabilities = [
        BookMetadataPatchCapability::Number,
        BookMetadataPatchCapability::NumberSort,
    ];
    let mut batches = books.chunks_mut(SORT_BATCH_SIZE).peekable();
    // also once for a series without books
    loop {
        let batch = batches.next().unwrap_or_default();
        let is_last = batches.peek().is_none();
        let ids: Vec<String> = batch.iter().map(|(_, b)| b.id.clone()).collect();
        let mut to_refresh = vec![];
        let mut c = s.begin().await?;
        let metadatas = dao::book_metadata::find_all_by_ids(&mut c, &ids).await?;
        let mut metadatas: HashMap<String, BookMetadata> =
            metadatas.into_iter().map(|m| (m.book_id.clone(), m)).collect();
        for (number, book) in batch {
            // the book can have been deleted meanwhile
            let Some(metadata) = metadatas.remove(&book.id) else {
                continue;
            };
            book.number = *number;
            dao::book::update_number(&mut c, &book.id, *number).await?;
            if metadata.number_lock && metadata.number_sort_lock {
                continue;
            }
            let new = (
                if metadata.number_lock {
                    metadata.number.clone()
                } else {
                    number.to_string()
                },
                if metadata.number_sort_lock {
                    metadata.number_sort
                } else {
                    *number as f32
                },
            );
            dao::book_metadata::update_number(&mut c, &book.id, &new.0, new.1).await?;
            if new != (metadata.number, metadata.number_sort) {
                to_refresh.push(book.clone());
            }
        }
        if is_last && let Some(mut series) = dao::series::find_by_id_or_null(&mut c, &series.id).await? {
            series.book_count = count as i32;
            dao::series::update(&mut c, &series, false).await?;
        }
        c.commit().await?;
        // the number in the files would be lost otherwise
        s.task_emitter
            .refresh_book_metadata(&to_refresh, &capabilities, DEFAULT_PRIORITY)
            .await?;
        if is_last {
            return Ok(());
        }
    }
}

/// Without accents, and with single spaces.
fn sort_key(name: &str) -> String {
    let is_space = |c| matches!(c, ' ' | '\t'..='\r');
    let name = strip_accents(name.trim());
    let mut key = String::with_capacity(name.len());
    for c in name.chars() {
        match is_space(c) {
            true if key.ends_with(' ') => {}
            true => key.push(' '),
            false => key.push(c),
        }
    }
    key
}

pub async fn add_books(s: &Services, series: &Series, books_to_add: Vec<Book>) -> Result<()> {
    let mut c = s.begin().await?;
    let books = add_books_in(&mut c, series, books_to_add).await?;
    c.commit().await?;
    for book in books {
        s.events.publish(DomainEvent::BookAdded(book));
    }
    Ok(())
}

/// Returns the books which were added. The caller has to publish the events after the commit.
pub(crate) async fn add_books_in(c: &mut Conn, series: &Series, mut books: Vec<Book>) -> Result<Vec<Book>> {
    if books.iter().any(|b| b.library_id != series.library_id) {
        let message = "Cannot add book to series if they don't share the same libraryId";
        return Err(Error::IllegalState(message.to_owned()));
    }
    for book in &mut books {
        book.series_id = series.id.clone();
    }
    dao::book::insert_all(c, &books).await?;
    let to_media = |b: &Book| Media {
        book_id: b.id.clone(),
        ..Default::default()
    };
    dao::media::insert_all(c, &books.iter().map(to_media).collect::<Vec<_>>()).await?;
    let to_metadata = |b: &Book| BookMetadata {
        book_id: b.id.clone(),
        ..BookMetadata::new(&b.name, &b.number.to_string(), b.number as f32)
    };
    dao::book_metadata::insert_all(c, &books.iter().map(to_metadata).collect::<Vec<_>>()).await?;
    Ok(books)
}

/// Returns the series as it's stored.
pub async fn create_series(s: &Services, series: &Series) -> Result<Series> {
    let mut c = s.begin().await?;
    create_series_in(&mut c, series).await?;
    let created = dao::series::find_by_id_or_null(&mut c, &series.id).await?;
    c.commit().await?;
    s.events.publish(DomainEvent::SeriesAdded(series.clone()));
    created.ok_or_else(|| Error::Internal("the series was not created".to_owned()))
}

/// The caller has to publish the event after the commit.
pub(crate) async fn create_series_in(c: &mut Conn, series: &Series) -> Result<()> {
    dao::series::insert(c, series).await?;
    let metadata = SeriesMetadata {
        series_id: series.id.clone(),
        ..SeriesMetadata::new(&series.name)
    };
    dao::series_metadata::insert(c, &metadata).await?;
    let aggregation = BookMetadataAggregation {
        series_id: series.id.clone(),
        ..metadata_aggregator::aggregate(&[])
    };
    Ok(dao::book_metadata_aggregation::insert(c, &aggregation).await?)
}

/// Marks series and their books as deleted. They can be restored until the trash is emptied.
pub async fn soft_delete_many(s: &Services, series: Vec<Series>) -> Result<()> {
    let mut series = series.into_iter().peekable();
    while series.peek().is_some() {
        let batch: Vec<Series> = series.by_ref().take(BATCH_SIZE).collect();
        let ids: Vec<String> = batch.iter().map(|s| s.id.clone()).collect();
        tracing::info!("Soft delete series ids: {ids:?}");
        let deleted_date = local_now();
        let mut c = s.begin().await?;
        let books = dao::book::find_all_by_series_ids(&mut c, &ids).await?;
        let mut events = book_lifecycle::soft_delete_in(&mut c, books).await?;
        for mut series in batch {
            series.deleted_date = Some(deleted_date);
            dao::series::update(&mut c, &series, true).await?;
            events.push(DomainEvent::SeriesUpdated(series));
        }
        c.commit().await?;
        s.soft_deletions.fetch_add(1, Ordering::SeqCst);
        for event in events {
            s.events.publish(event);
        }
    }
    Ok(())
}

/// Deletes series with everything that depends on them, but not their files.
pub async fn delete_many(s: &Services, series: Vec<Series>) -> Result<()> {
    let mut series = series.into_iter().peekable();
    while series.peek().is_some() {
        let batch: Vec<Series> = series.by_ref().take(BATCH_SIZE).collect();
        let mut c = s.begin().await?;
        let events = delete_in(&mut c, batch).await?;
        c.commit().await?;
        for event in events {
            s.events.publish(event);
        }
    }
    Ok(())
}

/// The caller has to publish the events after the commit.
pub(crate) async fn delete_in(c: &mut Conn, series: Vec<Series>) -> Result<Vec<DomainEvent>> {
    let ids: Vec<String> = series.iter().map(|s| s.id.clone()).collect();
    tracing::info!("Delete series ids: {ids:?}");
    let books = dao::book::find_all_by_series_ids(c, &ids).await?;
    book_lifecycle::delete_in(c, &books).await?;
    dao::read_progress::delete_by_series_ids(c, &ids).await?;
    dao::series_collection::remove_all_series_from_all(c, &ids).await?;
    dao::thumbnail::delete_by_owner_ids(c, ThumbnailOwner::Series, &ids).await?;
    dao::series_metadata::delete_by_series_ids(c, &ids).await?;
    dao::book_metadata_aggregation::delete_by_series_ids(c, &ids).await?;
    dao::series::delete_by_ids(c, &ids).await?;
    let books = books.into_iter().map(DomainEvent::BookDeleted);
    Ok(books
        .chain(series.into_iter().map(DomainEvent::SeriesDeleted))
        .collect())
}

pub async fn mark_read_progress_completed(s: &Services, series_id: &str, user: &KomgaUser) -> Result<()> {
    let mut c = s.begin().await?;
    let mut ids = dao::book::find_all_ids_by_series_id(&mut c, series_id).await?;
    let progresses = dao::read_progress::find_all_by_book_ids_and_user_id(&mut c, &ids, &user.id).await?;
    ids.retain(|id| !progresses.iter().any(|p| p.completed && p.book_id == *id));
    let progresses: Vec<ReadProgress> = dao::media::get_pages_sizes(&mut c, &ids)
        .await?
        .into_iter()
        .map(|(book_id, count)| ReadProgress::new(book_id, &user.id, count, true))
        .collect();
    dao::read_progress::save_all(&mut c, &progresses).await?;
    c.commit().await?;
    for progress in progresses {
        s.events.publish(DomainEvent::ReadProgressChanged(progress));
    }
    s.events.publish(DomainEvent::ReadProgressSeriesChanged {
        series_id: series_id.to_owned(),
        user_id: user.id.clone(),
    });
    Ok(())
}

pub async fn delete_read_progress(s: &Services, series_id: &str, user: &KomgaUser) -> Result<()> {
    let mut c = s.begin().await?;
    let ids = dao::book::find_all_ids_by_series_id(&mut c, series_id).await?;
    let progresses = dao::read_progress::find_all_by_book_ids_and_user_id(&mut c, &ids, &user.id).await?;
    dao::read_progress::delete_by_book_ids_and_user_id(&mut c, &ids, &user.id).await?;
    c.commit().await?;
    for progress in progresses {
        s.events.publish(DomainEvent::ReadProgressDeleted(progress));
    }
    s.events.publish(DomainEvent::ReadProgressSeriesDeleted {
        series_id: series_id.to_owned(),
        user_id: user.id.clone(),
    });
    Ok(())
}

/// None if the poster is the one of a book.
pub async fn get_selected_thumbnail(s: &Services, series_id: &str) -> Result<Option<Thumbnail>> {
    use dao::thumbnail::find_selected_by_owner_id_or_null as find_selected;
    const SERIES: ThumbnailOwner = ThumbnailOwner::Series;
    let selected = find_selected(&mut s.read().await?, SERIES, series_id).await?;
    if let Some(selected) = existing(selected).await? {
        return Ok(Some(selected));
    }
    let all = dao::thumbnail::find_all_by_owner_id(&mut s.read().await?, SERIES, series_id).await?;
    if all.is_empty() {
        // most series, and nothing has to be written for them
        return Ok(None);
    }
    thumbnails_house_keeping(s, SERIES, series_id).await?;
    find_available(s, SERIES, series_id).await
}

pub async fn get_thumbnail_bytes_by_thumbnail_id(s: &Services, thumbnail_id: &str) -> Result<Option<Vec<u8>>> {
    let mut c = s.read().await?;
    let thumbnail = dao::thumbnail::find_by_id_or_null(&mut c, ThumbnailOwner::Series, thumbnail_id).await?;
    drop(c);
    match thumbnail {
        Some(thumbnail) => blocking(move || Ok(read_thumbnail(thumbnail)?.map(|t| t.bytes))).await,
        None => Ok(None),
    }
}

/// The poster of the series, or of one of its books. Which one depends on the library and on what the user has read.
pub async fn get_thumbnail_bytes(s: &Services, series_id: &str, user_id: &str) -> Result<Option<Vec<u8>>> {
    if let Some(thumbnail) = get_selected_thumbnail(s, series_id).await? {
        return blocking(move || Ok(read_thumbnail(thumbnail)?.map(|t| t.bytes))).await;
    }
    let mut c = s.read().await?;
    let Some(series) = dao::series::find_by_id_or_null(&mut c, series_id).await? else {
        return Ok(None);
    };
    let cover = dao::library::find_by_id(&mut c, &series.library_id).await?.series_cover;
    let mut book_id = None;
    if matches!(cover, SeriesCover::FirstUnreadOrFirst | SeriesCover::FirstUnreadOrLast) {
        book_id = dao::book::find_first_unread_id_in_series_or_null(&mut c, series_id, user_id).await?;
    }
    if book_id.is_none() {
        book_id = match cover {
            SeriesCover::First | SeriesCover::FirstUnreadOrFirst => {
                dao::book::find_first_id_in_series_or_null(&mut c, series_id).await?
            }
            SeriesCover::Last | SeriesCover::FirstUnreadOrLast => {
                dao::book::find_last_id_in_series_or_null(&mut c, series_id).await?
            }
        };
    }
    drop(c);
    match book_id {
        Some(id) => Ok(book_lifecycle::get_thumbnail_bytes(s, &id, None)
            .await?
            .map(|t| t.bytes)),
        None => Ok(None),
    }
}

/// Returns the thumbnail without its bytes.
pub async fn add_thumbnail_for_series(
    s: &Services,
    mut thumbnail: Thumbnail,
    mark_selected: MarkSelectedPreference,
) -> Result<Thumbnail> {
    use dao::thumbnail as dao;
    const SERIES: ThumbnailOwner = ThumbnailOwner::Series;
    thumbnail.selected = false;
    let mut c = s.begin().await?;
    if thumbnail.url.is_some() {
        let existing = dao::find_all_by_owner_id(&mut c, SERIES, &thumbnail.owner_id).await?;
        for same in existing.iter().filter(|t| t.url == thumbnail.url) {
            dao::delete(&mut c, SERIES, &same.id).await?;
        }
    }
    dao::insert(&mut c, SERIES, &thumbnail).await?;
    // the rest only needs to know what was added
    thumbnail.thumbnail = None;
    let selected = match mark_selected {
        MarkSelectedPreference::Yes => true,
        MarkSelectedPreference::IfNoneOrGenerated => {
            let selected = dao::find_selected_by_owner_id_or_null(&mut c, SERIES, &thumbnail.owner_id).await?;
            selected.is_none()
        }
        MarkSelectedPreference::No => false,
    };
    if selected {
        dao::mark_selected(&mut c, SERIES, &thumbnail).await?;
    }
    c.commit().await?;
    thumbnail.selected = selected;
    s.events.publish(DomainEvent::ThumbnailSeriesAdded(thumbnail.clone()));
    Ok(thumbnail)
}

pub async fn delete_thumbnail_for_series(s: &Services, mut thumbnail: Thumbnail) -> Result<()> {
    check_uploaded(&thumbnail)?;
    let mut c = s.begin().await?;
    dao::thumbnail::delete(&mut c, ThumbnailOwner::Series, &thumbnail.id).await?;
    c.commit().await?;
    thumbnail.thumbnail = None;
    s.events.publish(DomainEvent::ThumbnailSeriesDeleted(thumbnail));
    Ok(())
}

/// Deletes the files of the books of a series, its images, and its directory if nothing is left in it.
pub async fn delete_series_files(s: &Services, series: &Series) -> Result<()> {
    if series.deleted_date.is_some() {
        // the files at its address belong to another series, if there is one
        tracing::info!("Cannot delete series folder, series is in the trash: {}", series.url);
        return Ok(());
    }
    let path = series.path();
    let check = path.clone();
    let can_delete = blocking(move || {
        if !check.exists() {
            tracing::info!("Cannot delete series folder, path does not exist: {}", check.display());
            return Ok(false);
        }
        if !is_writable(&check) {
            tracing::info!("Cannot delete series folder, path is not writable: {}", check.display());
            return Ok(false);
        }
        Ok(true)
    });
    if !can_delete.await? {
        return Ok(());
    }
    let sidecars = sidecar_paths(s, ThumbnailOwner::Series, &series.id).await?;
    let books = dao::book::find_all_by_series_id(&mut s.read().await?, &series.id).await?;
    for book in &books {
        book_lifecycle::delete_files_of(s, book, &books).await?;
    }
    let folder = path.clone();
    let folder_deleted = blocking(move || {
        delete_sidecars(sidecars)?;
        // a oneshot is a file, which is already deleted
        Ok(folder.is_dir() && delete_if_empty(&folder)?)
    })
    .await?;
    if folder_deleted {
        let event = HistoricalEvent::series_folder_deleted(&series.id, &path, EMPTY_FOLDER);
        let mut c = s.begin().await?;
        dao::historical_event::insert(&mut c, &event).await?;
        c.commit().await?;
    }
    soft_delete_many(s, vec![series.clone()]).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(sort_key("  Boôk \t\u{b} 05\u{a0} "), "Book 05");
        assert_eq!(sort_key("a\u{a0}\u{a0}b"), "a\u{a0}\u{a0}b");
    }
}
