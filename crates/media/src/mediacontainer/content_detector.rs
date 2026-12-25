//! Ports `ContentDetector.kt`. Komga detects types from the content only: file names are never looked at.
use super::mime_types::{self, MimeTypes};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

/// How many bytes are looked at.
pub const PREFIX_LEN: usize = 64 * 1024;

pub fn detect_media_type_file(path: &Path) -> io::Result<&'static str> {
    Ok(detect_media_type(&read_prefix(&mut File::open(path)?)?))
}

/// Detects the type of a document from its first [`PREFIX_LEN`] bytes. Longer slices are fine.
pub fn detect_media_type(data: &[u8]) -> &'static str {
    MimeTypes::get().detect(&data[..data.len().min(PREFIX_LEN)])
}

/// Reads what [`detect_media_type`] needs, or less if the document is shorter.
pub fn read_prefix(reader: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut prefix = Vec::new();
    reader.take(PREFIX_LEN as u64).read_to_end(&mut prefix)?;
    Ok(prefix)
}

pub fn is_image(media_type: &str) -> bool {
    media_type.starts_with("image/")
}

/// The usual extension with a leading dot, empty if the type has none, or `None` if `media_type` is not a valid name.
pub fn media_type_to_extension(media_type: &str) -> Option<&'static str> {
    let name = mime_types::normalize_name(media_type)?;
    Some(MimeTypes::get().extension(&name).unwrap_or(""))
}
