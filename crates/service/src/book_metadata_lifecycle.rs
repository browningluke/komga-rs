//! Ports `BookMetadataLifecycle.kt`.
use crate::book_lifecycle::with_media;
use crate::metadata::BookMetadataProvider;
use crate::services::{Services, blocking};
use crate::{metadata_applier, read_list_lifecycle};
use komga_core::Result;
use komga_core::event::DomainEvent;
use komga_core::model::{Book, BookMetadataPatch, BookMetadataPatchCapability, MetadataPatchTarget};
use komga_db::dao;

pub async fn refresh_metadata(s: &Services, book: &Book, capabilities: &[BookMetadataPatchCapability]) -> Result<()> {
    tracing::info!(
        "Refresh metadata for book: {} with capabilities: {capabilities:?}",
        book.url
    );
    let library = dao::library::find_by_id(&mut s.read().await?, &book.library_id).await?;
    let with_media = with_media(s, book).await?;
    let mut changed = false;
    for provider in BookMetadataProvider::ALL {
        if !provider.capabilities().iter().any(|c| capabilities.contains(c)) {
            tracing::info!("Provider does not support requested capabilities, skipping: {provider:?}");
            continue;
        }
        let for_book = provider.should_library_handle_patch(&library, MetadataPatchTarget::Book);
        let for_read_lists = provider.should_library_handle_patch(&library, MetadataPatchTarget::ReadList);
        if !for_book && !for_read_lists {
            tracing::info!(
                "Library is not set to import book or read lists metadata for this provider, skipping: {provider:?}"
            );
            continue;
        }
        if provider == BookMetadataProvider::IsbnBarcode && is_isbn_locked(s, &book.id).await? {
            // this takes the most time, and would be ignored
            changed = true;
            continue;
        }
        let source = with_media.clone();
        let mut patch = blocking(move || provider.get_book_metadata_from_book(&source))
            .await
            .unwrap_or_else(|e| {
                tracing::error!(
                    "Error while getting metadata from {provider:?} for book: {}: {e}",
                    book.url
                );
                None
            });
        let read_lists = patch
            .as_mut()
            .map(|p| std::mem::take(&mut p.read_lists))
            .unwrap_or_default();
        if for_book {
            if let Some(patch) = patch {
                handle_patch_for_book_metadata(s, patch, &book.id).await?;
            }
            changed = true;
        }
        if for_read_lists {
            for read_list in read_lists {
                read_list_lifecycle::add_book_to_read_list(s, &read_list.name, book, read_list.number).await?;
            }
        }
    }
    if changed {
        s.events.publish(DomainEvent::BookUpdated(book.clone()));
    }
    Ok(())
}

async fn is_isbn_locked(s: &Services, book_id: &str) -> Result<bool> {
    let metadata = dao::book_metadata::find_by_id(&mut s.read().await?, book_id).await?;
    Ok(metadata.isbn_lock)
}

async fn handle_patch_for_book_metadata(s: &Services, patch: BookMetadataPatch, book_id: &str) -> Result<()> {
    let mut c = s.begin().await?;
    let metadata = dao::book_metadata::find_by_id(&mut c, book_id).await?;
    let patched = metadata_applier::apply_to_book(patch, metadata);
    dao::book_metadata::update(&mut c, &patched).await?;
    Ok(c.commit().await?)
}
