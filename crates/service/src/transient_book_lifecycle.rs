//! Ports `TransientBookLifecycle.kt`: looks at books before they are imported.
use crate::book_analyzer::{self, AnalyzeOptions};
use crate::file_system_scanner::{self, ScanOptions};
use crate::metadata::{BookMetadataProvider, SeriesMetadataFromBookProvider};
use crate::services::{Services, blocking};
use komga_core::model::{
    Book, BookMetadataPatchCapability, BookWithMedia, Library, Media, MediaProfile, TransientBook, TypedBytes,
};
use komga_core::page::Pageable;
use komga_core::search::{SearchContext, SeriesCondition, StringOp};
use komga_core::{Error, Result};
use komga_db::dao;
use komga_media::image::ImageType;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Books of a directory which is not in a library, in no particular order.
pub async fn scan_and_persist(s: &Services, path: &str) -> Result<Vec<Arc<TransientBook>>> {
    let folder = PathBuf::from(path);
    let libraries = dao::library::find_all(&mut s.read().await?).await?;
    let books = blocking(move || {
        if is_in_a_library(&folder, &libraries) {
            return Err(Error::PathContainedInPath {
                message: "Cannot scan folder that is part of an existing library".to_owned(),
                code: "ERR_1017".to_owned(),
            });
        }
        let scan = file_system_scanner::scan_root_folder(&folder, &ScanOptions::default())?;
        let books = scan.series.into_iter().flat_map(|(_, books)| books);
        let to_transient = |book| {
            Arc::new(TransientBook {
                book,
                media: Media::default(),
                number: None,
                series_id: None,
            })
        };
        Ok(books.map(to_transient).collect::<Vec<_>>())
    })
    .await?;
    s.transient_books.save(books.iter().cloned());
    Ok(books)
}

/// Unlike in the original, links and `..` can't be used to go around this.
pub(crate) fn is_in_a_library(path: &Path, libraries: &[Library]) -> bool {
    let real = |path: &Path| std::fs::canonicalize(path).ok();
    let real_path = real(path);
    libraries.iter().any(|library| {
        let root = library.path();
        let is_really_inside = || Some(real_path.as_ref()?.starts_with(real(&root)?));
        path.starts_with(&root) || is_really_inside().unwrap_or(false)
    })
}

pub async fn analyze_and_persist(s: &Services, transient: &TransientBook) -> Result<Arc<TransientBook>> {
    let threshold = s.config.komga.epub_divina_letter_count_threshold as usize;
    let kepubify = s.kepub_converter.program();
    let book = transient.book.clone();
    let analyzed = blocking(move || {
        let options = AnalyzeOptions {
            analyze_dimensions: true,
            epub_divina_letter_count_threshold: threshold,
            kepubify: kepubify.as_deref(),
        };
        let media = book_analyzer::analyze(&book, options).media;
        Ok(BookWithMedia { book, media })
    })
    .await?;
    let (series_id, number) = get_metadata(s, &analyzed).await?;
    let updated = Arc::new(TransientBook {
        book: analyzed.book,
        media: analyzed.media,
        number,
        series_id,
    });
    s.transient_books.save([updated.clone()]);
    Ok(updated)
}

/// The series it could belong to, and its number.
pub async fn get_metadata(s: &Services, book: &BookWithMedia) -> Result<(Option<String>, Option<f32>)> {
    let book = book.clone();
    let (number, names) = blocking(move || Ok((get_number(&book)?, get_series_names(&book)?))).await?;
    Ok((find_series(s, &names).await?, number))
}

fn get_number(book: &BookWithMedia) -> Result<Option<f32>> {
    for provider in BookMetadataProvider::ALL {
        if provider
            .capabilities()
            .contains(&BookMetadataPatchCapability::NumberSort)
        {
            let patch = provider.get_book_metadata_from_book(book)?;
            if let Some(number) = patch.and_then(|p| p.number_sort) {
                return Ok(Some(number));
            }
        }
    }
    Ok(None)
}

fn get_series_names(book: &BookWithMedia) -> Result<Vec<String>> {
    let mut names = vec![];
    for provider in SeriesMetadataFromBookProvider::ALL {
        for append_volume in [true, false] {
            if append_volume && !provider.supports_append_volume() {
                continue;
            }
            let patch = provider.get_series_metadata_from_book(book, append_volume)?;
            names.extend(patch.and_then(|p| p.title).filter(|t| !t.trim().is_empty()));
        }
    }
    Ok(names)
}

/// A series with exactly one of these titles, or else which contains one.
async fn find_series(s: &Services, names: &[String]) -> Result<Option<String>> {
    if names.is_empty() {
        return Ok(None);
    }
    let is = |value: String| StringOp::Is { value };
    let contains = |value: String| StringOp::Contains { value };
    for to_condition in [&is as &(dyn Fn(String) -> StringOp + Sync), &contains] {
        let conditions = names.iter().map(|n| SeriesCondition::Title(to_condition(n.clone())));
        let condition = SeriesCondition::AnyOf(conditions.collect());
        let (context, all) = (SearchContext::anonymous(), Pageable::unpaged());
        let found = dao::series::find_all_by_condition(&mut s.read().await?, Some(&condition), &context, &all).await?;
        if let Some(series) = found.content.into_iter().next() {
            return Ok(Some(series.id));
        }
    }
    Ok(None)
}

/// Numbers start at 1.
pub async fn get_book_page(transient: &TransientBook, number: i32) -> Result<TypedBytes> {
    let book = BookWithMedia {
        book: Book::clone(&transient.book),
        media: transient.media.clone(),
    };
    blocking(move || {
        let bytes = book_analyzer::get_page_content(&book, number)?;
        let page = usize::try_from(number - 1).ok().and_then(|i| book.media.pages.get(i));
        let media_type = match (book.media.profile(), page) {
            (Some(MediaProfile::Pdf), _) => ImageType::Jpeg.media_type().to_owned(),
            (_, Some(page)) => page.media_type.clone(),
            (_, None) => return Err(Error::IndexOutOfBounds(format!("Page {number} does not exist"))),
        };
        Ok(TypedBytes { bytes, media_type })
    })
    .await
}
