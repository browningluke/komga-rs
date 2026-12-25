//! Ports `DivinaExtractor.kt`: books which are archives of images.
use super::{rar_extractor, zip_extractor};
use crate::zip_file::get_zip_entry_bytes;
use komga_core::Result;
use komga_core::model::{MediaContainerEntry, MediaType};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DivinaExtractor {
    Zip,
    Rar,
}

impl DivinaExtractor {
    pub fn for_media_type(media_type: MediaType) -> Option<Self> {
        match media_type {
            MediaType::Zip => Some(DivinaExtractor::Zip),
            MediaType::RarGeneric | MediaType::Rar4 | MediaType::Rar5 => Some(DivinaExtractor::Rar),
            MediaType::Epub | MediaType::Pdf => None,
        }
    }

    /// All files in natural order. The ones which can't be read have a comment, and no media type.
    pub fn get_entries(self, path: &Path, analyze_dimensions: bool) -> Result<Vec<MediaContainerEntry>> {
        match self {
            DivinaExtractor::Zip => zip_extractor::get_entries(path, analyze_dimensions),
            DivinaExtractor::Rar => rar_extractor::get_entries(path, analyze_dimensions),
        }
    }

    /// All files in the order of the archive, including the ones which can't be read.
    pub fn get_entry_names(self, path: &Path) -> Result<Vec<String>> {
        match self {
            DivinaExtractor::Zip => zip_extractor::get_entry_names(path),
            DivinaExtractor::Rar => rar_extractor::get_entry_names(path),
        }
    }

    /// Fails if the content is above `max_size`, see the limits in [`crate::zip_file`].
    pub fn get_entry_stream(self, path: &Path, entry_name: &str, max_size: u64) -> Result<Vec<u8>> {
        match self {
            DivinaExtractor::Zip => get_zip_entry_bytes(path, entry_name, max_size),
            DivinaExtractor::Rar => rar_extractor::get_entry_stream(path, entry_name, max_size),
        }
    }
}

pub(super) fn failed_entry(name: &str, error: &dyn std::fmt::Display) -> MediaContainerEntry {
    tracing::warn!("Could not analyze entry: {name}: {error}");
    MediaContainerEntry {
        name: name.to_owned(),
        media_type: None,
        comment: Some(error.to_string()),
        dimension: None,
        file_size: None,
    }
}
