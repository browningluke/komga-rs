//! Ports `ReadListLifecycle.kt`.
use crate::book_lifecycle::{self, thumbnails_house_keeping};
use crate::metadata::comicrack::read_list::import_from_cbl;
use crate::read_list_matcher;
use crate::series_collection_lifecycle::first_four;
use crate::services::{Services, blocking};
use komga_core::event::DomainEvent;
use komga_core::model::{Book, ReadList, ReadListRequestMatch, Thumbnail};
use komga_core::search::SearchContext;
use komga_core::text::equals_ignore_case;
use komga_core::{Error, Result};
use komga_db::Conn;
use komga_db::dao::read_list as read_lists;
use komga_db::dao::thumbnail::{self, ThumbnailOwner};
use komga_media::image::mosaic::create_mosaic;

const READ_LIST: ThumbnailOwner = ThumbnailOwner::ReadList;

/// Returns the read list as it's stored. Fails with [`Error::DuplicateName`].
pub async fn add_read_list(s: &Services, read_list: &ReadList) -> Result<ReadList> {
    let mut c = s.begin().await?;
    let event = add_in(&mut c, read_list).await?;
    let created = read_lists::find_by_id_or_null(&mut c, &read_list.id, &SearchContext::empty()).await?;
    c.commit().await?;
    s.events.publish(event);
    created.ok_or_else(|| Error::Internal("the read list was not created".to_owned()))
}

fn duplicate_name() -> Error {
    Error::DuplicateName {
        message: "Read list name already exists".to_owned(),
        code: String::new(),
    }
}

async fn add_in(c: &mut Conn, read_list: &ReadList) -> Result<DomainEvent> {
    tracing::info!("Adding new read list: {}", read_list.name);
    if read_lists::exists_by_name(c, &read_list.name).await? {
        return Err(duplicate_name());
    }
    read_lists::insert(c, read_list).await?;
    Ok(DomainEvent::ReadListAdded(read_list.clone()))
}

/// `book_ids` of the read list are ignored if they should not change, because the user may only see some of them. Fails
/// with [`Error::DuplicateName`].
pub async fn update_read_list(s: &Services, mut to_update: ReadList, change_books: bool) -> Result<()> {
    tracing::info!("Update read list: {}", to_update.name);
    let mut c = s.begin().await?;
    let existing = read_lists::find_by_id_or_null(&mut c, &to_update.id, &SearchContext::empty()).await?;
    let existing =
        existing.ok_or_else(|| Error::InvalidArgument("Cannot update read list that does not exist".to_owned()))?;
    if !equals_ignore_case(&existing.name, &to_update.name)
        && read_lists::exists_by_name(&mut c, &to_update.name).await?
    {
        return Err(duplicate_name());
    }
    if !change_books {
        to_update.book_ids = existing.book_ids;
    }
    read_lists::update(&mut c, &to_update).await?;
    c.commit().await?;
    s.events.publish(DomainEvent::ReadListUpdated(to_update));
    Ok(())
}

pub async fn delete_read_list(s: &Services, read_list: ReadList) -> Result<()> {
    let mut c = s.begin().await?;
    thumbnail::delete_by_owner_id(&mut c, READ_LIST, &read_list.id).await?;
    read_lists::delete(&mut c, &read_list.id).await?;
    c.commit().await?;
    s.events.publish(DomainEvent::ReadListDeleted(read_list));
    Ok(())
}

/// Adds a book to the read list with this name, which is created if it doesn't exist. The book is added at the end if
/// there is no number, or if there is already a book with this number.
pub async fn add_book_to_read_list(
    s: &Services,
    read_list_name: &str,
    book: &Book,
    number_in_list: Option<i32>,
) -> Result<()> {
    let mut c = s.begin().await?;
    let event = match read_lists::find_by_name_or_null(&mut c, read_list_name).await? {
        Some(existing) if existing.book_ids.values().any(|id| *id == book.id) => {
            tracing::debug!("Book is already in existing read list '{}'", existing.name);
            return Ok(());
        }
        Some(mut existing) => {
            let (name, ids) = (&existing.name, &mut existing.book_ids);
            tracing::debug!("Adding book '{}' to existing read list '{name}'", book.name);
            let end = ids.last_key_value().map_or(0, |(last, _)| last.saturating_add(1));
            let number = number_in_list.filter(|n| !ids.contains_key(n)).unwrap_or(end);
            ids.insert(number, book.id.clone());
            read_lists::update(&mut c, &existing).await?;
            DomainEvent::ReadListUpdated(existing)
        }
        None => {
            tracing::debug!("Adding book '{}' to new read list '{read_list_name}'", book.name);
            let mut read_list = ReadList::new(read_list_name);
            read_list.book_ids.insert(number_in_list.unwrap_or(0), book.id.clone());
            add_in(&mut c, &read_list).await?
        }
    };
    c.commit().await?;
    s.events.publish(event);
    Ok(())
}

pub async fn delete_empty_read_lists(s: &Services) -> Result<()> {
    tracing::info!("Deleting empty read lists");
    let mut c = s.begin().await?;
    let to_delete = read_lists::find_all_empty(&mut c).await?;
    if to_delete.is_empty() {
        return Ok(());
    }
    let ids: Vec<String> = to_delete.iter().map(|d| d.id.clone()).collect();
    thumbnail::delete_by_owner_ids(&mut c, READ_LIST, &ids).await?;
    read_lists::delete_by_ids(&mut c, &ids).await?;
    c.commit().await?;
    for read_list in to_delete {
        s.events.publish(DomainEvent::ReadListDeleted(read_list));
    }
    Ok(())
}

/// Returns the thumbnail without its bytes.
pub async fn add_thumbnail(s: &Services, mut thumbnail: Thumbnail) -> Result<Thumbnail> {
    let mut c = s.begin().await?;
    thumbnail::insert(&mut c, READ_LIST, &thumbnail).await?;
    if thumbnail.selected {
        thumbnail::mark_selected(&mut c, READ_LIST, &thumbnail).await?;
    }
    c.commit().await?;
    thumbnail.thumbnail = None;
    s.events.publish(DomainEvent::ThumbnailReadListAdded(thumbnail.clone()));
    Ok(thumbnail)
}

pub async fn mark_selected_thumbnail(s: &Services, mut thumbnail: Thumbnail) -> Result<()> {
    let mut c = s.begin().await?;
    thumbnail::mark_selected(&mut c, READ_LIST, &thumbnail).await?;
    c.commit().await?;
    thumbnail.thumbnail = None;
    thumbnail.selected = true;
    s.events.publish(DomainEvent::ThumbnailReadListAdded(thumbnail));
    Ok(())
}

pub async fn delete_thumbnail(s: &Services, mut thumbnail: Thumbnail) -> Result<()> {
    let mut c = s.begin().await?;
    thumbnail::delete(&mut c, READ_LIST, &thumbnail.id).await?;
    c.commit().await?;
    thumbnails_house_keeping(s, READ_LIST, &thumbnail.owner_id).await?;
    thumbnail.thumbnail = None;
    s.events.publish(DomainEvent::ThumbnailReadListDeleted(thumbnail));
    Ok(())
}

/// The selected poster, or a mosaic of the first books.
pub async fn get_thumbnail_bytes(s: &Services, read_list: &ReadList) -> Result<Vec<u8>> {
    let mut c = s.read().await?;
    let selected = thumbnail::find_selected_by_owner_id_or_null(&mut c, READ_LIST, &read_list.id).await?;
    drop(c);
    if let Some(bytes) = selected.and_then(|t| t.thumbnail) {
        return Ok(bytes);
    }
    let mut images = vec![];
    for id in first_four(read_list.book_ids.values()) {
        let image = book_lifecycle::get_thumbnail_bytes(s, id, None).await?;
        images.extend(image.map(|i| i.bytes));
    }
    let height = s.settings.get().thumbnail_size.max_edge();
    blocking(move || create_mosaic(&images, height)).await
}

pub async fn match_comic_rack_list(s: &Services, file_content: Vec<u8>) -> Result<ReadListRequestMatch> {
    let request = blocking(move || import_from_cbl(&file_content)).await?;
    read_list_matcher::match_read_list_request(s, request).await
}
