//! Ports `PageHashLifecycle.kt`.
use crate::book_lifecycle;
use crate::services::Services;
use indexmap::IndexMap;
use komga_core::Result;
use komga_core::model::{BookPageNumbered, Library, MediaType, PageHashAction, PageHashKnown, TypedBytes};
use komga_core::page::Pageable;
use komga_db::dao;

const HASHABLE_MEDIA_TYPES: [MediaType; 1] = [MediaType::Zip];

pub async fn get_book_ids_with_missing_page_hash(s: &Services, library: &Library) -> Result<Vec<String>> {
    if !library.hash_pages {
        tracing::info!("Page hashing is not enabled, skipping");
        return Ok(vec![]);
    }
    let mut c = s.read().await?;
    let ids = dao::media::find_all_book_ids_by_library_id_and_media_type_and_with_missing_page_hash(
        &mut c,
        &library.id,
        &HASHABLE_MEDIA_TYPES.map(MediaType::as_str),
        s.config.komga.page_hashing as i32,
    )
    .await?;
    tracing::info!("Found {} books with missing page hash", ids.len());
    Ok(ids)
}

/// The image of a page which has this hash, or None if there is none.
pub async fn get_page(s: &Services, page_hash: &str, resize_to: Option<u32>) -> Result<Option<TypedBytes>> {
    let mut c = s.read().await?;
    let matches = dao::page_hash::find_matches_by_hash(&mut c, page_hash, &Pageable::paged(0, 1)).await?;
    let Some(found) = matches.content.into_iter().next() else {
        return Ok(None);
    };
    let book = dao::book::find_by_id_or_null(&mut c, &found.book_id).await?;
    drop(c);
    let Some(book) = book else { return Ok(None) };
    let book = book_lifecycle::with_media(s, &book).await?;
    let page = book_lifecycle::get_book_page(s, book, found.page_number, None, resize_to).await?;
    Ok(Some(page))
}

/// By book id.
pub async fn get_book_pages_to_delete_automatically(
    s: &Services,
    library: &Library,
) -> Result<IndexMap<String, Vec<BookPageNumbered>>> {
    let mut c = s.read().await?;
    let actions = [PageHashAction::DeleteAuto];
    Ok(dao::page_hash::find_matches_by_known_hash_action(&mut c, &actions, Some(&library.id)).await?)
}

/// Only the action changes when the hash is already known.
pub async fn create_or_update(s: &Services, page_hash: &PageHashKnown) -> Result<()> {
    let existing = dao::page_hash::find_known(&mut s.read().await?, &page_hash.hash).await?;
    let thumbnail = match existing {
        Some(_) => None,
        None => get_page(s, &page_hash.hash, Some(500)).await?.map(|p| p.bytes),
    };
    let mut c = s.begin().await?;
    match dao::page_hash::find_known(&mut c, &page_hash.hash).await? {
        Some(mut existing) => {
            existing.action = page_hash.action;
            dao::page_hash::update(&mut c, &existing).await?;
        }
        None => dao::page_hash::insert(&mut c, page_hash, thumbnail).await?,
    }
    Ok(c.commit().await?)
}
