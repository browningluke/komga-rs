//! Ports `LocalArtworkLifecycle.kt`.
use crate::metadata::local_artwork;
use crate::services::{Services, blocking};
use crate::{book_lifecycle, series_lifecycle};
use komga_core::Result;
use komga_core::model::{Book, MarkSelectedPreference, Series, Thumbnail};
use komga_db::dao;

pub async fn refresh_book_local_artwork(s: &Services, book: &Book) -> Result<()> {
    tracing::info!("Refresh local artwork for book: {}", book.url);
    if !should_import(s, &book.library_id).await? {
        return Ok(());
    }
    let book = book.clone();
    for thumbnail in blocking(move || Ok(local_artwork::get_book_thumbnails(&book)?)).await? {
        let mark_selected = preference(&thumbnail);
        book_lifecycle::add_thumbnail_for_book(s, thumbnail, mark_selected).await?;
    }
    Ok(())
}

pub async fn refresh_series_local_artwork(s: &Services, series: &Series) -> Result<()> {
    tracing::info!("Refresh local artwork for series: {}", series.url);
    if !should_import(s, &series.library_id).await? {
        return Ok(());
    }
    let series = series.clone();
    for thumbnail in blocking(move || Ok(local_artwork::get_series_thumbnails(&series)?)).await? {
        let mark_selected = preference(&thumbnail);
        series_lifecycle::add_thumbnail_for_series(s, thumbnail, mark_selected).await?;
    }
    Ok(())
}

async fn should_import(s: &Services, library_id: &str) -> Result<bool> {
    let library = dao::library::find_by_id(&mut s.read().await?, library_id).await?;
    if !library.import_local_artwork {
        tracing::info!("Library is not set to import local artwork, skipping");
    }
    Ok(library.import_local_artwork)
}

fn preference(thumbnail: &Thumbnail) -> MarkSelectedPreference {
    if thumbnail.selected {
        MarkSelectedPreference::IfNoneOrGenerated
    } else {
        MarkSelectedPreference::No
    }
}
