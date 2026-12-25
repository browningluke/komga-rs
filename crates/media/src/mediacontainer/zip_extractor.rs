//! Ports `ZipExtractor.kt`.
use super::content_detector::{detect_media_type, is_image, read_prefix};
use super::divina::failed_entry;
use crate::image::analyzer::get_dimension;
use crate::natsort;
use crate::zip_file::{MAX_ENTRY_SIZE, ZipEntry, ZipFile};
use komga_core::Result;
use komga_core::model::{Dimension, MediaContainerEntry};
use std::io::{self, Read};
use std::path::Path;

pub fn get_entries(path: &Path, analyze_dimensions: bool) -> Result<Vec<MediaContainerEntry>> {
    let zip = ZipFile::open(path)?;
    let files = zip.entries.iter().filter(|e| !e.is_directory());
    let mut entries: Vec<_> = files
        .map(|entry| match analyze(&zip, entry, analyze_dimensions) {
            Ok((media_type, dimension)) => MediaContainerEntry {
                name: entry.name.clone(),
                media_type: Some(media_type.to_owned()),
                comment: None,
                dimension,
                file_size: Some(entry.size as i64),
            },
            Err(e) => failed_entry(&entry.name, &e),
        })
        .collect();
    entries.sort_by(|a, b| natsort::compare(&a.name, &b.name));
    Ok(entries)
}

pub fn get_entry_names(path: &Path) -> Result<Vec<String>> {
    let files = ZipFile::open(path)?.entries.into_iter().filter(|e| !e.is_directory());
    Ok(files.map(|e| e.name).collect())
}

/// Reads as little as possible of the entry.
fn analyze(zip: &ZipFile, entry: &ZipEntry, dimensions: bool) -> io::Result<(&'static str, Option<Dimension>)> {
    let mut reader = zip.reader(entry)?;
    let mut data = read_prefix(&mut reader)?;
    let media_type = detect_media_type(&data);
    if !dimensions || !is_image(media_type) {
        return Ok((media_type, None));
    }
    let mut dimension = get_dimension(&data);
    if dimension.is_none() && reader.take(MAX_ENTRY_SIZE).read_to_end(&mut data)? > 0 {
        dimension = get_dimension(&data);
    }
    Ok((media_type, dimension))
}
