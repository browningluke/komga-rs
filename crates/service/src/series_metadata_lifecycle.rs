//! Ports `SeriesMetadataLifecycle.kt`.
use crate::book_lifecycle::with_media;
use crate::metadata::{SeriesMetadataFromBookProvider, mylar, oneshot};
use crate::services::{Services, blocking};
use crate::{metadata_aggregator, metadata_applier, series_collection_lifecycle};
use indexmap::IndexSet;
use komga_core::Result;
use komga_core::event::DomainEvent;
use komga_core::language::most_frequent;
use komga_core::model::{Library, MetadataPatchTarget, Series, SeriesMetadataPatch};
use komga_db::dao;

pub async fn refresh_metadata(s: &Services, series: &Series) -> Result<()> {
    tracing::info!("Refresh metadata for series: {}", series.url);
    let library = dao::library::find_by_id(&mut s.read().await?, &series.library_id).await?;
    let mut changed = false;
    for provider in SeriesMetadataFromBookProvider::ALL {
        let for_series = provider.should_library_handle_patch(&library, MetadataPatchTarget::Series);
        let for_collections = provider.should_library_handle_patch(&library, MetadataPatchTarget::Collection);
        if !for_series && !for_collections {
            tracing::info!(
                "Library is not set to import series or collection metadata for this provider, skipping: {provider:?}"
            );
            continue;
        }
        let mut patches = get_patches(s, provider, series, &library).await?;
        let collections: IndexSet<String> = patches
            .iter_mut()
            .flat_map(|p| std::mem::take(&mut p.collections))
            .collect();
        if for_series {
            handle_patch_for_series_metadata(s, aggregate_patches(patches), &series.id).await?;
            changed = true;
        }
        if for_collections {
            for collection in collections {
                series_collection_lifecycle::add_series_to_collection(s, &collection, series).await?;
            }
        }
    }

    if mylar::should_library_handle_patch(&library, MetadataPatchTarget::Series) {
        let source = series.clone();
        // errors are already in the log
        if let Some(patch) = blocking(move || Ok(mylar::get_series_metadata(&source))).await? {
            handle_patch_for_series_metadata(s, patch, &series.id).await?;
        }
        changed = true;
    }
    if oneshot::should_library_handle_patch(&library, MetadataPatchTarget::Series) {
        if let Some(patch) = get_oneshot_patch(s, series).await? {
            handle_patch_for_series_metadata(s, patch, &series.id).await?;
        }
        changed = true;
    }

    if changed {
        s.events.publish(DomainEvent::SeriesUpdated(series.clone()));
    }
    Ok(())
}

/// What a provider finds in each book.
async fn get_patches(
    s: &Services,
    provider: SeriesMetadataFromBookProvider,
    series: &Series,
    library: &Library,
) -> Result<Vec<SeriesMetadataPatch>> {
    let append_volume = library.import_comicinfo_series_append_volume;
    let books = dao::book::find_all_by_series_id(&mut s.read().await?, &series.id).await?;
    let mut patches = vec![];
    for book in books {
        let patch = match with_media(s, &book).await {
            Ok(source) => blocking(move || provider.get_series_metadata_from_book(&source, append_volume)).await,
            Err(e) => Err(e),
        };
        match patch {
            Ok(patch) => patches.extend(patch),
            Err(e) => tracing::error!(
                "Error while getting metadata from {provider:?} for book: {}: {e}",
                book.url
            ),
        }
    }
    Ok(patches)
}

fn aggregate_patches(patches: Vec<SeriesMetadataPatch>) -> SeriesMetadataPatch {
    let genres: IndexSet<String> = patches
        .iter()
        .flat_map(|p| p.genres.iter().flatten())
        .cloned()
        .collect();
    SeriesMetadataPatch {
        status: most_frequent(patches.iter().filter_map(|p| p.status)),
        genres: (!genres.is_empty()).then_some(genres),
        reading_direction: most_frequent(patches.iter().filter_map(|p| p.reading_direction)),
        age_rating: patches.iter().filter_map(|p| p.age_rating).max(),
        total_book_count: patches.iter().filter_map(|p| p.total_book_count).max(),
        title: most_frequent(patches.iter().filter_map(|p| p.title.clone())),
        title_sort: most_frequent(patches.iter().filter_map(|p| p.title_sort.clone())),
        language: most_frequent(patches.iter().filter_map(|p| p.language.clone())),
        publisher: most_frequent(patches.iter().filter_map(|p| p.publisher.clone())),
        summary: None,
        collections: IndexSet::new(),
    }
}

async fn get_oneshot_patch(s: &Services, series: &Series) -> Result<Option<SeriesMetadataPatch>> {
    if !series.oneshot {
        return Ok(None);
    }
    let mut c = s.read().await?;
    let ids = dao::book::find_all_ids_by_series_id(&mut c, &series.id).await?;
    let Some(id) = ids.first() else {
        tracing::error!("Oneshot series has no book: {}", series.url);
        return Ok(None);
    };
    let metadata = dao::book_metadata::find_by_id(&mut c, id).await?;
    Ok(oneshot::get_series_metadata(series, &metadata))
}

async fn handle_patch_for_series_metadata(s: &Services, patch: SeriesMetadataPatch, series_id: &str) -> Result<()> {
    let mut c = s.begin().await?;
    let metadata = dao::series_metadata::find_by_id(&mut c, series_id).await?;
    let patched = metadata_applier::apply_to_series(patch, metadata);
    dao::series_metadata::update(&mut c, &patched).await?;
    Ok(c.commit().await?)
}

/// Updates the metadata of the series which is made from the one of its books.
pub async fn aggregate_metadata(s: &Services, series: &Series) -> Result<()> {
    tracing::info!("Aggregate book metadata for series: {}", series.url);
    let mut c = s.begin().await?;
    let ids = dao::book::find_all_ids_by_series_id(&mut c, &series.id).await?;
    let metadatas = dao::book_metadata::find_all_by_ids(&mut c, &ids).await?;
    let mut aggregation = metadata_aggregator::aggregate(&metadatas);
    aggregation.series_id = series.id.clone();
    dao::book_metadata_aggregation::update(&mut c, &aggregation).await?;
    c.commit().await?;
    s.events.publish(DomainEvent::SeriesUpdated(series.clone()));
    Ok(())
}
