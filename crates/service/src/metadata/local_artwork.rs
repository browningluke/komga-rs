//! Ports `LocalArtworkProvider.kt`: images next to books and in series folders.
use crate::path::{extension, name, name_without_extension};
use komga_core::model::{Book, Dimension, Series, Thumbnail, ThumbnailType};
use komga_core::text::fold_case;
use komga_core::url::path_to_url;
use komga_media::image::analyzer::get_dimension;
use komga_media::mediacontainer::content_detector::{detect_media_type, is_image, read_prefix};
use komga_media::zip_file::MAX_PAGE_SIZE;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

pub const SUPPORTED_EXTENSIONS: [&str; 6] = ["png", "jpeg", "jpg", "tbn", "webp", "gif"];
pub const SUPPORTED_SERIES_FILES: [&str; 5] = ["cover", "default", "folder", "poster", "series"];

/// The first one is selected.
pub fn get_book_thumbnails(book: &Book) -> io::Result<Vec<Thumbnail>> {
    let path = book.path();
    let Some(parent) = path.parent() else { return Ok(vec![]) };
    let book_name = name(&path);
    let book_name = fold_case(name_without_extension(&book_name));
    get_thumbnails(parent, &book.id, |name| names_with_number(name).any(|n| n == book_name))
}

/// The first one is selected. One-shots have none.
pub fn get_series_thumbnails(series: &Series) -> io::Result<Vec<Thumbnail>> {
    if series.oneshot {
        tracing::debug!("Disabled for oneshot series, skipping");
        return Ok(vec![]);
    }
    get_thumbnails(&series.path(), &series.id, |name| {
        SUPPORTED_SERIES_FILES.contains(&name.to_lowercase().as_str())
    })
}

/// `is_match` gets names without extension.
fn get_thumbnails(directory: &Path, owner_id: &str, is_match: impl Fn(&str) -> bool) -> io::Result<Vec<Thumbnail>> {
    let mut thumbnails = vec![];
    for entry in std::fs::read_dir(directory)? {
        let path = entry?.path();
        let name = name(&path);
        let is_supported = SUPPORTED_EXTENSIONS.contains(&extension(&name).to_lowercase().as_str());
        if !is_supported || !is_match(name_without_extension(&name)) || !path.is_file() {
            continue;
        }
        let mut file = File::open(&path)?;
        let mut data = read_prefix(&mut file)?;
        let media_type = detect_media_type(&data);
        if !is_image(media_type) {
            continue;
        }
        tracing::info!("Found file: {}", path.display());
        // the start of the file is enough for most images
        let mut dimension = get_dimension(&data);
        if dimension.is_none() {
            file.take(MAX_PAGE_SIZE).read_to_end(&mut data)?;
            dimension = get_dimension(&data);
        }
        let dimension = dimension.unwrap_or(Dimension { width: 0, height: 0 });
        let mut thumbnail = Thumbnail::new(owner_id, ThumbnailType::Sidecar, media_type, dimension);
        thumbnail.url = Some(path_to_url(&path, false));
        thumbnail.selected = thumbnails.is_empty();
        thumbnail.file_size = path.metadata()?.len() as i64;
        thumbnails.push(thumbnail);
    }
    Ok(thumbnails)
}

/// Only looks at the extension.
pub(crate) fn could_be_book_sidecar(file_name: &str) -> bool {
    let is_line_end = |c| matches!(c, '\n' | '\r' | '\u{85}' | '\u{2028}' | '\u{2029}');
    SUPPORTED_EXTENSIONS.contains(&fold_case(extension(file_name)).as_str()) && !file_name.contains(is_line_end)
}

/// Names of the books this file can belong to, for comparisons with [`fold_case`].
pub(crate) fn sidecar_book_names(file_name: &str) -> impl Iterator<Item = String> {
    // the original takes backslashes for separators
    let file_name = file_name.rsplit('\\').next().unwrap_or(file_name);
    names_with_number(name_without_extension(file_name))
}

/// A name, and the same without a number at the end: `book-1` is an image of `book`.
fn names_with_number(name: &str) -> impl Iterator<Item = String> + use<> {
    let is_number = |n: &str| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit());
    let without_number = name.rsplit_once('-').filter(|(_, n)| is_number(n));
    let without_number = without_number.map(|(name, _)| fold_case(name));
    std::iter::once(fold_case(name)).chain(without_number)
}

pub(crate) fn is_series_sidecar(file_name: &str) -> bool {
    let file_name = fold_case(file_name);
    SUPPORTED_SERIES_FILES.contains(&name_without_extension(&file_name))
        && SUPPORTED_EXTENSIONS.contains(&extension(&file_name))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = include_bytes!("../../../../tests/fixtures/barcode/komga.png");

    fn write(directory: &Path, names: &[&str]) {
        for name in names {
            std::fs::write(directory.join(name), PNG).unwrap();
        }
    }

    fn sorted_names(thumbnails: &[Thumbnail]) -> Vec<String> {
        assert_eq!(thumbnails.iter().filter(|t| t.selected).count(), 1);
        let mut names: Vec<_> = thumbnails
            .iter()
            .map(|t| {
                assert_eq!((t.media_type.as_str(), t.file_size), ("image/png", PNG.len() as i64));
                assert_eq!(Some(t.dimension), get_dimension(PNG));
                t.url.as_ref().unwrap().rsplit('/').next().unwrap().to_owned()
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn given_book_with_sidecar_files_when_getting_thumbnails_then_return_valid_ones() {
        let dir = tempfile::tempdir().unwrap();
        let mut valid = [
            "bOOk(e).jpeg",
            "Book(e).tbn",
            "book(e).PNG",
            "book(e).webp",
            "book(e)-1.jpeg",
            "book(e)-2.tbn",
            "book(e)-123.gif",
        ];
        write(dir.path(), &valid);
        write(
            dir.path(),
            &[
                "book(e).cbz",
                "book12(e).jpeg",
                "cover.png",
                "book.webp",
                "book(e).avif",
                "book(e)-.png",
                "book(e)-1-2.png",
                "book(e)-a.png",
            ],
        );
        std::fs::write(dir.path().join("book(e)-3.png"), "not an image").unwrap();
        std::fs::create_dir(dir.path().join("book(e)-4.png")).unwrap();
        let book = Book::new(
            "Book",
            path_to_url(&dir.path().join("book(e).cbz"), false),
            Default::default(),
        );
        valid.sort();
        assert_eq!(sorted_names(&get_book_thumbnails(&book).unwrap()), valid);
    }

    #[test]
    fn given_series_with_sidecar_files_when_getting_thumbnails_then_return_valid_ones() {
        let dir = tempfile::tempdir().unwrap();
        let mut valid = ["CoVeR.jpeg", "DefauLt.tbn", "POSter.PNG", "FoLDer.jpeg", "serIes.WebP"];
        write(dir.path(), &valid);
        write(dir.path(), &["artwork.jpg", "cover.avif", "series.jxl", "cover-1.png"]);
        let mut series = Series::new("Series", path_to_url(dir.path(), true), Default::default());
        valid.sort();
        assert_eq!(sorted_names(&get_series_thumbnails(&series).unwrap()), valid);
        series.oneshot = true;
        assert!(get_series_thumbnails(&series).unwrap().is_empty());
    }

    #[test]
    fn names() {
        let names = |name| sidecar_book_names(name).collect::<Vec<_>>();
        assert_eq!(names("Book-1.png"), ["book-1", "book"]);
        assert_eq!(names("a\\b.png"), ["b"]);
        assert!(could_be_book_sidecar("a.PNG") && could_be_book_sidecar(".png") && !could_be_book_sidecar("png"));
        assert!(is_series_sidecar("Cover.JPG") && !is_series_sidecar("cover.jxl"));
    }
}
