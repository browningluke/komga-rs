//! Writes the content of a book to a new archive. This is what `BookConverter.kt` and `BookPageEditor.kt` share.
use crate::book_analyzer::{self, AnalyzeOptions};
use crate::new_file::{is_unchanged, scan_as, temporary_path};
use komga_core::model::{Book, BookPage, BookWithMedia, Media, MediaFile, MediaStatus, MediaType};
use komga_core::{Error, Result};
use komga_media::hash::compute_hash;
use komga_media::mediacontainer::divina::DivinaExtractor;
use komga_media::zip_file::{MAX_FILE_SIZE, ZipFile, ZipWriter};
use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::BufWriter;
use std::path::Path;
use tempfile::TempPath;

/// An archive which is complete and checked, but not at its destination.
pub(crate) struct NewArchive {
    pub file: TempPath,
    /// As it will be at its destination, with the ids of the original.
    pub book: Book,
    /// Without hashes.
    pub media: Media,
}

/// Fails with [`Error::BookConversion`] when it can't work with this book, and there is no point in trying again.
pub(crate) fn create(
    original: &BookWithMedia,
    pages: &[BookPage],
    destination: &Path,
    analyze_dimensions: bool,
) -> Result<NewArchive> {
    let (book, media) = (&original.book, &original.media);
    check_all_entries_are_known(original)?;
    let file = temporary_path(destination.parent().unwrap_or(Path::new("/")), &book.id)?;
    tracing::info!("Copying archive content to {}", file.display());
    let names: Vec<&str> = pages
        .iter()
        .map(|p| p.file_name.as_str())
        .chain(media.files.iter().map(|f| f.file_name.as_str()))
        .collect();
    let hashes = write(original, &names, &file)?;
    check_content(&file, &names, &hashes)?;

    let scanned = Book {
        id: book.id.clone(),
        series_id: book.series_id.clone(),
        library_id: book.library_id.clone(),
        ..scan_as(&file, &file)?
    };
    let options = AnalyzeOptions {
        analyze_dimensions,
        epub_divina_letter_count_threshold: 0,
        kepubify: None,
    };
    let new = book_analyzer::analyze(&scanned, options).media;
    check_media(&new, pages, &media.files)?;
    // it has been read for a while
    if !is_unchanged(book)? {
        let message = format!("Book has changed on disk while it was copied: {}", book.url);
        return Err(Error::IllegalState(message));
    }
    let at_destination = scan_as(&file, destination)?;
    Ok(NewArchive {
        file,
        book: Book {
            name: at_destination.name,
            url: at_destination.url,
            ..scanned
        },
        media: new,
    })
}

/// Files that the analysis did not find, or several files with the same name, would be lost.
fn check_all_entries_are_known(original: &BookWithMedia) -> Result<()> {
    let media = &original.media;
    let extractor = media.media_type.as_deref().and_then(MediaType::from_media_type);
    let extractor = extractor.and_then(DivinaExtractor::for_media_type);
    let extractor = extractor.ok_or_else(|| conversion_error("Not an archive of images"))?;
    let mut names = extractor.get_entry_names(&original.book.path())?;
    let pages = media.pages.iter().map(|p| &p.file_name);
    let mut known: Vec<&String> = pages.chain(media.files.iter().map(|f| &f.file_name)).collect();
    names.sort();
    known.sort();
    if !names.iter().eq(known) {
        return Err(conversion_error(
            "Archive has files which are not in the analysis, aborting",
        ));
    }
    names.dedup();
    if names.len() != media.pages.len() + media.files.len() {
        return Err(conversion_error(
            "Archive has several files with the same name, aborting",
        ));
    }
    Ok(())
}

/// Returns the hashes of the entries. One of them is in memory at a time.
fn write(original: &BookWithMedia, names: &[&str], file: &Path) -> Result<Vec<String>> {
    let path = original.book.path();
    // a damaged entry would become a valid one
    let source = match original.media.media_type.as_deref() == Some(MediaType::Zip.as_str()) {
        true => Some(ZipFile::open(&path)?),
        false => None,
    };
    let output = OpenOptions::new().write(true).create_new(true).open(file)?;
    let mut zip = ZipWriter::new(BufWriter::new(output));
    let mut hashes = Vec::with_capacity(names.len());
    for name in names {
        let content = match &source {
            Some(source) => {
                let entry = source.entry(name);
                let entry = entry.ok_or_else(|| Error::EntryNotFound(format!("Entry does not exist: {name}")))?;
                source.read_verified(entry)?
            }
            None => book_analyzer::get_file_content(original, name, MAX_FILE_SIZE)?,
        };
        zip.add(name, content.as_slice())?;
        hashes.push(compute_hash(&content));
    }
    let output = zip.finish()?.into_inner().map_err(|e| e.into_error())?;
    output.sync_all()?;
    Ok(hashes)
}

/// Reads everything again.
fn check_content(file: &Path, names: &[&str], hashes: &[String]) -> Result<()> {
    let zip = ZipFile::open(file)?;
    let mut is_same = zip.entries.len() == names.len();
    for ((entry, name), hash) in zip.entries.iter().zip(names).zip(hashes) {
        is_same &= entry.name == *name && compute_hash(&zip.read_verified(entry)?) == *hash;
    }
    match is_same {
        true => Ok(()),
        false => Err(conversion_error("New file does not have the same content, aborting")),
    }
}

/// The checks of the original. They only look at the last part of the names.
fn check_media(new: &Media, pages: &[BookPage], files: &[MediaFile]) -> Result<()> {
    fn base_name(name: &str) -> &str {
        name.rsplit(['/', '\\']).next().unwrap_or(name)
    }
    if new.status != MediaStatus::Ready {
        return Err(conversion_error("New file could not be analyzed, aborting"));
    }
    if new.media_type.as_deref() != Some(MediaType::Zip.as_str()) {
        return Err(conversion_error("New file is not a zip file, aborting"));
    }
    let page = |p: &BookPage| (base_name(&p.file_name).to_owned(), p.media_type.clone());
    let new_pages: HashSet<_> = new.pages.iter().map(page).collect();
    if new.pages.len() != pages.len() || !pages.iter().all(|p| new_pages.contains(&page(p))) {
        return Err(conversion_error(
            "New file does not contain all pages from existing file, aborting",
        ));
    }
    let new_files: HashSet<_> = new.files.iter().map(|f| base_name(&f.file_name)).collect();
    if !files.iter().all(|f| new_files.contains(base_name(&f.file_name))) {
        return Err(conversion_error(
            "New file does not contain all files from existing file, aborting",
        ));
    }
    Ok(())
}

fn conversion_error(message: &str) -> Error {
    Error::BookConversion(message.to_owned())
}
