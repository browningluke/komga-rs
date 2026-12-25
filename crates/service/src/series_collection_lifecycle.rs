//! Ports `SeriesCollectionLifecycle.kt`.
use crate::book_lifecycle::thumbnails_house_keeping;
use crate::series_lifecycle;
use crate::services::{Services, blocking};
use komga_core::event::DomainEvent;
use komga_core::model::{Series, SeriesCollection, Thumbnail};
use komga_core::search::SearchContext;
use komga_core::text::equals_ignore_case;
use komga_core::{Error, Result};
use komga_db::dao::series_collection as collections;
use komga_db::dao::thumbnail::{self, ThumbnailOwner};
use komga_db::{Conn, dao};
use komga_media::image::mosaic::create_mosaic;

const COLLECTION: ThumbnailOwner = ThumbnailOwner::Collection;

/// Returns the collection as it's stored. Fails with [`Error::DuplicateName`].
pub async fn add_collection(s: &Services, collection: &SeriesCollection) -> Result<SeriesCollection> {
    let mut c = s.begin().await?;
    let event = add_in(&mut c, collection).await?;
    let created = collections::find_by_id_or_null(&mut c, &collection.id, &SearchContext::empty()).await?;
    c.commit().await?;
    s.events.publish(event);
    created.ok_or_else(|| Error::Internal("the collection was not created".to_owned()))
}

fn duplicate_name() -> Error {
    Error::DuplicateName {
        message: "Collection name already exists".to_owned(),
        code: String::new(),
    }
}

async fn add_in(c: &mut Conn, collection: &SeriesCollection) -> Result<DomainEvent> {
    tracing::info!("Adding new collection: {}", collection.name);
    if collections::exists_by_name(c, &collection.name).await? {
        return Err(duplicate_name());
    }
    collections::insert(c, collection).await?;
    Ok(DomainEvent::CollectionAdded(collection.clone()))
}

/// `series_ids` of the collection are ignored if they should not change, because the user may only see some of them.
/// Fails with [`Error::DuplicateName`].
pub async fn update_collection(s: &Services, mut to_update: SeriesCollection, change_series: bool) -> Result<()> {
    tracing::info!("Update collection: {}", to_update.name);
    let mut c = s.begin().await?;
    let existing = collections::find_by_id_or_null(&mut c, &to_update.id, &SearchContext::empty()).await?;
    let existing =
        existing.ok_or_else(|| Error::InvalidArgument("Cannot update collection that does not exist".to_owned()))?;
    if !equals_ignore_case(&existing.name, &to_update.name)
        && collections::exists_by_name(&mut c, &to_update.name).await?
    {
        return Err(duplicate_name());
    }
    if !change_series {
        to_update.series_ids = existing.series_ids;
    }
    collections::update(&mut c, &to_update).await?;
    c.commit().await?;
    s.events.publish(DomainEvent::CollectionUpdated(to_update));
    Ok(())
}

pub async fn delete_collection(s: &Services, collection: SeriesCollection) -> Result<()> {
    let mut c = s.begin().await?;
    thumbnail::delete_by_owner_id(&mut c, COLLECTION, &collection.id).await?;
    collections::delete(&mut c, &collection.id).await?;
    c.commit().await?;
    s.events.publish(DomainEvent::CollectionDeleted(collection));
    Ok(())
}

/// Adds a series to the collection with this name, which is created if it doesn't exist.
pub async fn add_series_to_collection(s: &Services, collection_name: &str, series: &Series) -> Result<()> {
    let mut c = s.begin().await?;
    let event = match collections::find_by_name_or_null(&mut c, collection_name).await? {
        Some(existing) if existing.series_ids.contains(&series.id) => {
            tracing::debug!("Series is already in existing collection '{}'", existing.name);
            return Ok(());
        }
        Some(mut existing) => {
            tracing::debug!(
                "Adding series '{}' to existing collection '{}'",
                series.name,
                existing.name
            );
            existing.series_ids.push(series.id.clone());
            collections::update(&mut c, &existing).await?;
            DomainEvent::CollectionUpdated(existing)
        }
        None => {
            tracing::debug!("Adding series '{}' to new collection '{collection_name}'", series.name);
            let mut collection = SeriesCollection::new(collection_name);
            collection.series_ids.push(series.id.clone());
            add_in(&mut c, &collection).await?
        }
    };
    c.commit().await?;
    s.events.publish(event);
    Ok(())
}

pub async fn delete_empty_collections(s: &Services) -> Result<()> {
    tracing::info!("Deleting empty collections");
    let mut c = s.begin().await?;
    let to_delete = collections::find_all_empty(&mut c).await?;
    if to_delete.is_empty() {
        return Ok(());
    }
    let ids: Vec<String> = to_delete.iter().map(|d| d.id.clone()).collect();
    thumbnail::delete_by_owner_ids(&mut c, COLLECTION, &ids).await?;
    collections::delete_by_ids(&mut c, &ids).await?;
    c.commit().await?;
    for collection in to_delete {
        s.events.publish(DomainEvent::CollectionDeleted(collection));
    }
    Ok(())
}

/// Returns the thumbnail without its bytes.
pub async fn add_thumbnail(s: &Services, mut thumbnail: Thumbnail) -> Result<Thumbnail> {
    let mut c = s.begin().await?;
    dao::thumbnail::insert(&mut c, COLLECTION, &thumbnail).await?;
    if thumbnail.selected {
        dao::thumbnail::mark_selected(&mut c, COLLECTION, &thumbnail).await?;
    }
    c.commit().await?;
    thumbnail.thumbnail = None;
    s.events
        .publish(DomainEvent::ThumbnailCollectionAdded(thumbnail.clone()));
    Ok(thumbnail)
}

pub async fn mark_selected_thumbnail(s: &Services, mut thumbnail: Thumbnail) -> Result<()> {
    let mut c = s.begin().await?;
    dao::thumbnail::mark_selected(&mut c, COLLECTION, &thumbnail).await?;
    c.commit().await?;
    thumbnail.thumbnail = None;
    thumbnail.selected = true;
    s.events.publish(DomainEvent::ThumbnailCollectionAdded(thumbnail));
    Ok(())
}

pub async fn delete_thumbnail(s: &Services, mut thumbnail: Thumbnail) -> Result<()> {
    let mut c = s.begin().await?;
    dao::thumbnail::delete(&mut c, COLLECTION, &thumbnail.id).await?;
    c.commit().await?;
    thumbnails_house_keeping(s, COLLECTION, &thumbnail.owner_id).await?;
    thumbnail.thumbnail = None;
    s.events.publish(DomainEvent::ThumbnailCollectionDeleted(thumbnail));
    Ok(())
}

/// The selected poster, or a mosaic of the first series.
pub async fn get_thumbnail_bytes(s: &Services, collection: &SeriesCollection, user_id: &str) -> Result<Vec<u8>> {
    let mut c = s.read().await?;
    let selected = thumbnail::find_selected_by_owner_id_or_null(&mut c, COLLECTION, &collection.id).await?;
    drop(c);
    if let Some(bytes) = selected.and_then(|t| t.thumbnail) {
        return Ok(bytes);
    }
    let mut images = vec![];
    for id in first_four(collection.series_ids.iter()) {
        images.extend(series_lifecycle::get_thumbnail_bytes(s, id, user_id).await?);
    }
    let height = s.settings.get().thumbnail_size.max_edge();
    blocking(move || create_mosaic(&images, height)).await
}

/// Starts again from the first one if there are less than 4.
pub(crate) fn first_four<'a>(ids: impl Iterator<Item = &'a String> + Clone) -> impl Iterator<Item = &'a String> {
    ids.take(4).cycle().take(4)
}
