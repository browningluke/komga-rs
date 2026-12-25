//! Names of files like in Kotlin, where `.cbz` has an extension but no name, unlike in Rust.
use chrono::{DateTime, Local, NaiveDateTime};
use std::fs::Metadata;
use std::path::Path;

/// Empty for the root directory.
pub fn name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// Without the dot, empty if there is none.
pub fn extension(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(_, extension)| extension)
}

pub fn name_without_extension(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(name, _)| name)
}

/// The latest of the creation and modification dates, in the timezone of the server.
pub fn updated_time(metadata: &Metadata) -> std::io::Result<NaiveDateTime> {
    let modified = metadata.modified()?;
    // not all file systems have a creation date
    let time = metadata.created().map_or(modified, |created| created.max(modified));
    Ok(DateTime::<Local>::from(time).naive_local())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        for (path, stem, ext) in [
            ("/a/b.c.cbz", "b.c", "cbz"),
            ("/a/.cbz", "", "cbz"),
            ("/a/b", "b", ""),
            ("/a/b.", "b", ""),
            ("/a.b/c", "c", ""),
            ("/", "", ""),
        ] {
            let name = name(Path::new(path));
            assert_eq!((name_without_extension(&name), extension(&name)), (stem, ext), "{path}");
        }
    }
}
