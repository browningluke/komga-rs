//! Ports `IsbnBarcodeProvider.kt`.
use crate::book_analyzer::get_page_content;
use komga_core::model::{
    BookMetadataPatch, BookMetadataPatchCapability, BookWithMedia, Library, MediaProfile, MetadataPatchTarget,
};
use komga_core::{Result, isbn};
use komga_media::image::decode_to_rgb;
use rxing::common::HybridBinarizer;
use rxing::{BarcodeFormat, BinaryBitmap, DecodeHints, MultiFormatReader, RGBLuminanceSource, Reader};

const PAGES_LAST: i32 = 3;
const PAGES_FIRST: i32 = 3;

pub const CAPABILITIES: &[BookMetadataPatchCapability] = &[BookMetadataPatchCapability::Isbn];

pub fn should_library_handle_patch(library: &Library, target: MetadataPatchTarget) -> bool {
    target == MetadataPatchTarget::Book && library.import_barcode_isbn
}

/// Looks for an ISBN on the last pages, then on the first ones.
pub fn get_book_metadata_from_book(book: &BookWithMedia) -> Option<BookMetadataPatch> {
    if book.media.profile() == Some(MediaProfile::Epub) {
        return None;
    }
    let isbn = pages_to_try(book.media.page_count).into_iter().find_map(|page| {
        let isbn = get_page_content(book, page).and_then(|image| find_isbn(&image));
        isbn.unwrap_or_else(|e| {
            tracing::error!("Error while processing page {page} of {}: {e}", book.book.url);
            None
        })
    })?;
    Some(BookMetadataPatch {
        isbn: Some(isbn),
        ..Default::default()
    })
}

fn pages_to_try(count: i32) -> Vec<i32> {
    let mut pages: Vec<i32> = (1.max(count - PAGES_LAST + 1)..=count).rev().collect();
    let first: Vec<_> = (1..=count.min(PAGES_FIRST)).filter(|p| !pages.contains(p)).collect();
    pages.extend(first);
    pages
}

/// Rows are read in both directions, but the image is not rotated.
fn find_isbn(image: &[u8]) -> Result<Option<String>> {
    let (width, height, pixels) = decode_to_rgb(image)?;
    let Ok(source) = RGBLuminanceSource::new_with_width_height_pixels(width, height, &pixels) else {
        return Ok(None);
    };
    drop(pixels);
    let hints = DecodeHints {
        PossibleFormats: Some([BarcodeFormat::EAN_13].into()),
        TryHarder: Some(true),
        ..Default::default()
    };
    let mut bitmap = BinaryBitmap::new(HybridBinarizer::new(source));
    let result = MultiFormatReader::default().decode_with_hints(&mut bitmap, &hints);
    Ok(result.ok().and_then(|r| isbn::validate(r.getText())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!(
            "{}/../../tests/fixtures/barcode/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    #[test]
    fn given_page_with_barcode_then_isbn_is_returned() {
        assert_eq!(
            find_isbn(&fixture("page_384.jpg")).unwrap().as_deref(),
            Some("9782811632397")
        );
    }

    #[test]
    fn given_page_without_barcode_then_there_is_no_isbn() {
        assert_eq!(find_isbn(&fixture("komga.png")).unwrap(), None);
        assert!(find_isbn(&[]).is_err());
    }

    #[test]
    fn order_of_pages() {
        assert_eq!(pages_to_try(10), [10, 9, 8, 1, 2, 3]);
        assert_eq!(pages_to_try(4), [4, 3, 2, 1]);
        assert_eq!(pages_to_try(1), [1]);
        assert!(pages_to_try(0).is_empty());
    }
}
