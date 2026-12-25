//! Metadata found in books and next to them. Ports `infrastructure/metadata`.
pub mod barcode;
pub mod comicrack;
pub mod epub;
pub mod local_artwork;
pub mod mylar;
pub mod oneshot;

use komga_core::Result;
use komga_core::model::{
    BookMetadataPatch, BookMetadataPatchCapability, BookWithMedia, Library, MetadataPatchTarget, SeriesMetadataPatch,
};

/// Ports `BookMetadataProvider.kt`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BookMetadataProvider {
    IsbnBarcode,
    ComicInfo,
    Epub,
}

impl BookMetadataProvider {
    /// In the order they are applied: the last one wins.
    pub const ALL: [Self; 3] = [Self::IsbnBarcode, Self::ComicInfo, Self::Epub];

    pub fn capabilities(self) -> &'static [BookMetadataPatchCapability] {
        match self {
            Self::IsbnBarcode => barcode::CAPABILITIES,
            Self::ComicInfo => comicrack::CAPABILITIES,
            Self::Epub => epub::CAPABILITIES,
        }
    }

    pub fn should_library_handle_patch(self, library: &Library, target: MetadataPatchTarget) -> bool {
        match self {
            Self::IsbnBarcode => barcode::should_library_handle_patch(library, target),
            Self::ComicInfo => comicrack::should_library_handle_patch(library, target),
            Self::Epub => epub::should_library_handle_patch(library, target),
        }
    }

    pub fn get_book_metadata_from_book(self, book: &BookWithMedia) -> Result<Option<BookMetadataPatch>> {
        match self {
            Self::IsbnBarcode => Ok(barcode::get_book_metadata_from_book(book)),
            Self::ComicInfo => comicrack::get_book_metadata_from_book(book),
            Self::Epub => epub::get_book_metadata_from_book(book),
        }
    }
}

/// Ports `SeriesMetadataFromBookProvider.kt`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeriesMetadataFromBookProvider {
    ComicInfo,
    Epub,
}

impl SeriesMetadataFromBookProvider {
    /// In the order they are applied: the last one wins.
    pub const ALL: [Self; 2] = [Self::ComicInfo, Self::Epub];

    pub fn supports_append_volume(self) -> bool {
        self == Self::ComicInfo
    }

    pub fn should_library_handle_patch(self, library: &Library, target: MetadataPatchTarget) -> bool {
        match self {
            Self::ComicInfo => comicrack::should_library_handle_patch(library, target),
            Self::Epub => epub::should_library_handle_patch(library, target),
        }
    }

    pub fn get_series_metadata_from_book(
        self,
        book: &BookWithMedia,
        append_volume_to_title: bool,
    ) -> Result<Option<SeriesMetadataPatch>> {
        match self {
            Self::ComicInfo => Ok(comicrack::get_series_metadata_from_book(book, append_volume_to_title)),
            Self::Epub => epub::get_series_metadata_from_book(book),
        }
    }
}

/// None for blank texts.
fn not_blank(text: Option<String>) -> Option<String> {
    text.filter(|t| !t.trim().is_empty())
}
