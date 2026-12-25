//! Ports `BookImporter.kt`.
//!
//! All files are first prepared next to their destination. Then the book is put in place and saved in one step, and
//! only after that are the replaced files and the source deleted.
use crate::file_system_scanner::{belongs_to_another_book, scan_book_sidecars};
use crate::library_content_lifecycle::{move_progress_and_read_lists, move_thumbnails};
use crate::new_file::{
    NewFile, already_exists, copy_verified, exists, is_missing, place_and_commit, scan_as, sync_directory,
    temporary_path,
};
use crate::path::{extension, name, name_without_extension, updated_time};
use crate::services::{Services, blocking, uninterrupted};
use crate::transient_book_lifecycle::is_in_a_library;
use crate::{book_lifecycle, series_lifecycle};
use chrono::NaiveDateTime;
use indexmap::IndexMap;
use komga_core::event::DomainEvent;
use komga_core::model::{Book, CopyMode, HistoricalEvent, Library, MediaStatus, Series, Sidecar, ThumbnailType};
use komga_core::task::DEFAULT_PRIORITY;
use komga_core::url::{path_to_url, url_to_path};
use komga_core::{Error, Result};
use komga_db::dao;
use komga_db::dao::thumbnail::ThumbnailOwner;
use komga_media::hash::compute_hash;
use regex::{NoExpand, RegexBuilder};
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use tempfile::TempPath;

pub async fn import_book(
    s: &Services,
    source_file: &Path,
    series: &Series,
    copy_mode: CopyMode,
    destination_name: Option<&str>,
    upgrade_book_id: Option<&str>,
) -> Result<Book> {
    let source_url = path_to_url(&std::path::absolute(source_file)?, false);
    let request = Request {
        source: source_file.to_owned(),
        copy_mode,
        destination_name: destination_name.map(str::to_owned),
        upgrade_book_id: upgrade_book_id.map(str::to_owned),
    };
    let result = match prepare(s, request, series).await {
        Ok(import) => {
            let s = s.clone();
            uninterrupted(async move { import.run(&s).await }).await
        }
        Err(e) => Err(e),
    };
    let message = result.as_ref().err().map(|e| match e.code() {
        "" => e.to_string(),
        code => code.to_owned(),
    });
    s.events.publish(DomainEvent::BookImported {
        book: result.as_ref().ok().cloned(),
        source_file: source_url,
        success: result.is_ok(),
        message,
    });
    result
}

struct Request {
    source: PathBuf,
    copy_mode: CopyMode,
    destination_name: Option<String>,
    upgrade_book_id: Option<String>,
}

/// Everything is checked and copied, but nothing has changed yet.
struct Import {
    request: Request,
    series: Series,
    upgraded: Option<Book>,
    destination: PathBuf,
    file: NewFile,
    /// The source as it was when it was prepared.
    source_state: FileState,
    book: Book,
    sidecars: Vec<NewSidecar>,
}

struct NewSidecar {
    source: PathBuf,
    source_state: FileState,
    destination: PathBuf,
    file: TempPath,
    /// As it will be at its destination.
    sidecar: Sidecar,
}

type FileState = (u64, NaiveDateTime);

fn state(path: &Path) -> Result<FileState> {
    let metadata = path.metadata()?;
    Ok((metadata.len(), updated_time(&metadata)?))
}

async fn prepare(s: &Services, request: Request, series: &Series) -> Result<Import> {
    let mut c = s.read().await?;
    let libraries = dao::library::find_all(&mut c).await?;
    let upgraded = match &request.upgrade_book_id {
        Some(id) => dao::book::find_by_id_or_null(&mut c, id).await?,
        None => None,
    };
    drop(c);
    let series = series.clone();
    blocking(move || prepare_files(request, series, &libraries, upgraded)).await
}

fn prepare_files(request: Request, series: Series, libraries: &[Library], upgraded: Option<Book>) -> Result<Import> {
    let source = &request.source;
    let path = series.path();
    let directory = if series.oneshot {
        path.parent().unwrap_or(&path)
    } else {
        &path
    };
    let source_name = name(source);
    // several imports can write to the same directory
    let key = |name: &str| compute_hash(format!("{}/{name}", series.id).as_bytes());
    // if the server was killed during this import, it can be refused now, for example because the book is in place
    let images = scan_book_sidecars(source).unwrap_or_default();
    let images = images.iter().filter_map(|s| url_to_path(&s.url)).map(|p| name(&p));
    for name in images.chain([source_name.clone()]) {
        drop(temporary_path(directory, &key(&name))?);
    }

    match source.metadata() {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return Err(Error::InvalidArgument(format!("Not a file: {}", source.display()))),
        Err(e) if is_missing(&e) => {
            return Err(coded("ERR_1018", format!("File not found: {}", source.display())));
        }
        Err(e) => return Err(e.into()),
    }
    if series.oneshot && request.upgrade_book_id.as_deref().unwrap_or_default().is_empty() {
        let message = "Destination series is oneshot but upgradeBookId is missing";
        return Err(Error::InvalidArgument(message.to_owned()));
    }
    if is_in_a_library(source, libraries) {
        return Err(Error::PathContainedInPath {
            message: "Cannot import file that is part of an existing library".to_owned(),
            code: "ERR_1019".to_owned(),
        });
    }
    if let Some(book) = upgraded.as_ref().filter(|b| b.series_id != series.id) {
        let message = format!(
            "Book to upgrade ({}) does not belong to series: {}",
            book.id, series.url
        );
        return Err(coded("ERR_1020", message));
    }

    let destination = directory.join(match &request.destination_name {
        Some(new) => last_name(&format!("{new}.{}", extension(&source_name)))?,
        None => source_name.clone(),
    });
    if exists(&destination) && old_file(&upgraded).as_ref() != Some(&destination) {
        let message = format!("Destination file already exists: {}", destination.display());
        return Err(coded("ERR_1021", message));
    }
    let source_directory = source.parent().filter(|p| !p.as_os_str().is_empty());
    if request.copy_mode == CopyMode::Move && !book_lifecycle::is_writable(source_directory.unwrap_or(Path::new("."))) {
        // otherwise this would only be found when the book is already imported
        let message = format!("Cannot move, directory is not writable: {}", source.display());
        return Err(std::io::Error::new(ErrorKind::PermissionDenied, message).into());
    }

    let temporary = temporary_path(directory, &key(&source_name))?;
    let source_state = state(source)?;
    let file = prepare_file(source, temporary, request.copy_mode, true)?;
    let book = Book {
        library_id: series.library_id.clone(),
        oneshot: series.oneshot,
        ..scan_as(file.path(), &destination).map_err(|e| coded("ERR_1022", e.to_string()))?
    };

    let mut sidecars: IndexMap<PathBuf, NewSidecar> = IndexMap::new();
    for sidecar in scan_book_sidecars(source)? {
        let Some(source) = url_to_path(&sidecar.url).filter(|p| p.is_file()) else {
            continue;
        };
        let file_name = name(&source);
        let to = directory.join(match &request.destination_name {
            Some(new) => last_name(&replace_ignore_case(
                &file_name,
                name_without_extension(&source_name),
                new,
            )?)?,
            None => file_name.clone(),
        });
        let temporary = temporary_path(directory, &key(&file_name))?;
        let source_state = state(&source)?;
        let NewFile::Temporary(file) = prepare_file(&source, temporary, request.copy_mode, false)? else {
            continue;
        };
        let sidecar = Sidecar {
            url: path_to_url(&to, false),
            parent_url: path_to_url(directory, true),
            last_modified_time: updated_time(&file.metadata()?)?,
            ..sidecar
        };
        // when two have the same name, the last one is used, and the other one stays where it is
        let new = NewSidecar {
            source,
            source_state,
            destination: to.clone(),
            file,
            sidecar,
        };
        sidecars.insert(to, new);
    }
    Ok(Import {
        request,
        upgraded,
        destination,
        file,
        source_state,
        book,
        sidecars: sidecars.into_values().collect(),
        series,
    })
}

/// The file of the upgraded book. The one of a book in the trash belongs to someone else, if there is one.
fn old_file(upgraded: &Option<Book>) -> Option<PathBuf> {
    let book = upgraded.as_ref().filter(|b| b.deleted_date.is_none());
    book.map(Book::path)
}

/// Links the file instead of copying it when possible, except for copies. A source is never deleted here.
fn prepare_file(source: &Path, temporary: TempPath, mode: CopyMode, can_rename: bool) -> Result<NewFile> {
    if mode != CopyMode::Copy {
        match std::fs::hard_link(source, &temporary) {
            Ok(()) => {
                // a relative link would lead somewhere else
                let is_same = |a: std::fs::Metadata, b: std::fs::Metadata| (a.dev(), a.ino()) == (b.dev(), b.ino());
                if temporary
                    .metadata()
                    .is_ok_and(|t| source.metadata().is_ok_and(|s| is_same(s, t)))
                {
                    return Ok(NewFile::Temporary(temporary));
                }
                std::fs::remove_file(&temporary)?;
            }
            Err(e) if mode == CopyMode::Hardlink => {
                tracing::warn!("Filesystem does not support hardlinks, copying instead: {e}");
            }
            Err(e) if e.kind() == ErrorKind::CrossesDevices => {}
            // it can still be renamed, which doesn't need more space
            Err(_) if can_rename => return Ok(NewFile::Original(source.to_owned())),
            Err(_) => {}
        }
    }
    tracing::info!("Copying file {} to {}", source.display(), temporary.display());
    copy_verified(source, &temporary)?;
    if mode == CopyMode::Move {
        // like `mv`, which keeps the date
        let modified = source.metadata()?.modified()?;
        std::fs::File::open(&temporary)?.set_modified(modified)?;
    }
    Ok(NewFile::Temporary(temporary))
}

impl Import {
    async fn run(self, s: &Services) -> Result<Book> {
        let _lock = s.lock_library(&self.series.library_id).await;
        let mut c = s.begin().await?;
        let series = dao::series::find_by_id_or_null(&mut c, &self.series.id).await?;
        let series = series.ok_or_else(|| Error::IllegalState("Series does not exist".to_owned()))?;
        let added = series_lifecycle::add_books_in(&mut c, &series, vec![self.book]).await?;
        let imported = added.into_iter().next();
        let imported = imported.ok_or_else(|| Error::Internal("the book was not added".to_owned()))?;
        if let Some(old) = &self.upgraded {
            let current = dao::book::find_by_id_or_null(&mut c, &old.id).await?;
            if !current.is_some_and(|b| (&b.url, b.deleted_date) == (&old.url, old.deleted_date)) {
                let message = format!("Book to upgrade has changed: {}", old.url);
                return Err(Error::IllegalState(message));
            }
            let mut media = dao::media::find_by_id(&mut c, &old.id).await?;
            media.book_id = imported.id.clone();
            media.status = MediaStatus::Outdated;
            dao::media::update(&mut c, &media).await?;
            let mut metadata = dao::book_metadata::find_by_id(&mut c, &old.id).await?;
            metadata.book_id = imported.id.clone();
            dao::book_metadata::update(&mut c, &metadata).await?;
            let types = [ThumbnailType::UserUploaded];
            move_thumbnails(&mut c, ThumbnailOwner::Book, &old.id, &imported.id, &types).await?;
            move_progress_and_read_lists(&mut c, &old.id, &imported.id).await?;
            book_lifecycle::delete_in(&mut c, std::slice::from_ref(old)).await?;
            if series.oneshot {
                // so that it's not marked as not found during the next scan
                let series = Series {
                    url: imported.url.clone(),
                    file_last_modified: imported.file_last_modified,
                    ..series.clone()
                };
                dao::series::update(&mut c, &series, true).await?;
            }
        }
        for sidecar in &self.sidecars {
            dao::sidecar::save(&mut c, &imported.library_id, &sidecar.sidecar).await?;
        }

        let old_path = old_file(&self.upgraded);
        let is_same_path = old_path.as_ref() == Some(&self.destination);
        let old_exists = match old_path.clone() {
            Some(path) => blocking(move || Ok(exists(&path))).await?,
            None => false,
        };
        // it comes first in the history, but is only saved once the file is deleted
        let deleted = self.upgraded.as_ref().filter(|_| old_exists);
        let deleted = deleted.map(|b| HistoricalEvent::book_file_deleted(b, "File was deleted to import an upgrade"));
        if let Some(event) = deleted.as_ref().filter(|_| is_same_path) {
            dao::historical_event::insert(&mut c, event).await?;
        }
        let is_upgrade = self.request.upgrade_book_id.is_some();
        let event = HistoricalEvent::book_imported(&imported, &series, &self.request.source, is_upgrade);
        dao::historical_event::insert(&mut c, &event).await?;

        let (source, destination) = (self.request.source.clone(), self.destination.clone());
        let (file, source_state) = (self.file, self.source_state);
        let is_renamed = matches!(file, NewFile::Original(_));
        tracing::info!("Importing {} to {}", source.display(), destination.display());
        place_and_commit(s, c, &imported, move || {
            if state(&source)? != source_state {
                let message = format!("File has changed during its import: {}", source.display());
                return Err(Error::IllegalState(message));
            }
            match is_same_path && exists(&destination) {
                true => file.replace(&destination),
                false if exists(&destination) => Err(already_exists(&destination)),
                false => file.place(&destination),
            }
        })
        .await?;

        // the book is imported, what follows must not make it look like a failure
        let source = (self.request.copy_mode == CopyMode::Move && !is_renamed)
            .then(|| (self.request.source.clone(), source_state));
        let count_of_sidecars = self.sidecars.len();
        let (sidecars, old_book) = (self.sidecars, old_path.filter(|_| old_exists));
        let is_move = self.request.copy_mode == CopyMode::Move;
        let destination = self.destination;
        let is_deleted = blocking(move || Ok(clean_up(old_book, &destination, sidecars, source, is_move))).await;
        if let (Ok(true), Some(event), false) = (is_deleted, deleted, is_same_path) {
            let saved = async {
                let mut c = s.begin().await?;
                dao::historical_event::insert(&mut c, &event).await?;
                Ok::<_, Error>(c.commit().await?)
            };
            log_error(saved.await, "save the history");
        }
        s.events.publish(DomainEvent::BookAdded(imported.clone()));
        if let Some(old) = self.upgraded {
            s.events.publish(DomainEvent::BookDeleted(old));
        }
        log_error(series_lifecycle::sort_books(s, &series).await, "sort the books");
        if count_of_sidecars > 0 {
            let books = std::slice::from_ref(&imported);
            let added = s.task_emitter.refresh_book_local_artwork(books, DEFAULT_PRIORITY).await;
            log_error(added, "refresh the images of the book");
        }
        Ok(imported)
    }
}

/// Deletes the old book, replaces its images, and deletes what was moved. Returns whether the old book was deleted.
fn clean_up(
    old_book: Option<PathBuf>,
    destination: &Path,
    sidecars: Vec<NewSidecar>,
    source: Option<(PathBuf, FileState)>,
    is_move: bool,
) -> bool {
    let mut is_deleted = false;
    if let Some(path) = old_book {
        let is_new = |path: &Path| sidecars.iter().any(|s| s.destination == path);
        let old = scan_book_sidecars(&path).unwrap_or_default();
        let old = old.iter().filter_map(|s| url_to_path(&s.url));
        let books = [path.clone(), destination.to_owned()];
        for sidecar in old.filter(|p| p.is_file() && !is_new(p) && !belongs_to_another_book(p, &books)) {
            delete(&sidecar);
        }
        is_deleted = path != destination && delete(&path);
    }
    let mut to_delete: Vec<(PathBuf, FileState)> = source.into_iter().collect();
    for sidecar in sidecars {
        let NewSidecar { file, destination, .. } = sidecar;
        // without checking if there is one, like the original
        match std::fs::rename(&file, &destination) {
            Ok(()) if is_move => to_delete.push((sidecar.source, sidecar.source_state)),
            Ok(()) => {}
            Err(e) => tracing::error!("Could not import {}: {e}", destination.display()),
        }
        sync_directory(&destination);
    }
    for (path, before) in to_delete {
        match state(&path) {
            Ok(now) if now == before => _ = delete(&path),
            _ => tracing::warn!("Not deleting a file which has changed: {}", path.display()),
        }
    }
    is_deleted
}

fn delete(path: &Path) -> bool {
    tracing::info!("Deleting file: {}", path.display());
    let deleted = std::fs::remove_file(path);
    if let Err(e) = &deleted {
        tracing::error!("Could not delete {}: {e}", path.display());
    }
    deleted.is_ok()
}

fn log_error<T>(result: Result<T>, action: &str) {
    if let Err(e) = result {
        tracing::error!("The book was imported, but could not {action}: {e}");
    }
}

fn coded(code: &str, message: String) -> Error {
    Error::Coded {
        message,
        code: code.to_owned(),
    }
}

/// Names given by users can't lead to another directory.
fn last_name(name: &str) -> Result<String> {
    let last = Path::new(name).file_name().map(|n| n.to_string_lossy().into_owned());
    last.ok_or_else(|| Error::InvalidArgument(format!("Invalid destination name: {name}")))
}

fn replace_ignore_case(text: &str, old: &str, new: &str) -> Result<String> {
    if old.is_empty() {
        return Ok(text.to_owned());
    }
    let pattern = RegexBuilder::new(&regex::escape(old)).case_insensitive(true).build();
    Ok(pattern
        .map_err(Error::internal)?
        .replace_all(text, NoExpand(new))
        .into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_in_the_directory() {
        for (name, expected) in [("a.cbz", "a.cbz"), ("../../a.cbz", "a.cbz"), ("/etc/a.cbz", "a.cbz")] {
            assert_eq!(last_name(name).unwrap(), expected);
        }
        assert!(last_name("a/..").is_err());
        let replaced = replace_ignore_case("BOOK (2)-1.jpg", "book (2)", "$1 5").unwrap();
        assert_eq!(replaced, "$1 5-1.jpg");
    }
}
