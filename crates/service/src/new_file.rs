//! Puts new files in the place of those of users, without ever losing one.
//!
//! A new file is first written next to its destination, with a hidden name that scans ignore. It's checked and flushed
//! to the disk, and only then renamed. So a book is always the old or the new one, never a part of it, and a temporary
//! file is never the only copy of something.
use crate::path::{name, name_without_extension, updated_time};
use crate::services::{Services, blocking};
use komga_core::language::date_not_equals;
use komga_core::model::Book;
use komga_core::url::path_to_url;
use komga_core::{Error, Result};
use komga_db::{Conn, dao};
use komga_media::hash::{compute_hash_file, compute_hash_reader};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use rustix::io::Errno;
use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use tempfile::TempPath;

/// The name of a temporary file, which is deleted when this is dropped.
///
/// The name only depends on the key. If the server was killed, the task runs again at the next start, and deletes what
/// it left behind here.
pub(crate) fn temporary_path(directory: &Path, key: &str) -> Result<TempPath> {
    let path = directory.join(format!(".komga_{key}.tmp"));
    // on a disk which is read-only, deleting fails even if there is nothing
    if path.symlink_metadata().is_ok() {
        tracing::info!("Deleting a file which was not finished: {}", path.display());
        std::fs::remove_file(&path)?;
    }
    Ok(TempPath::try_from_path(path)?)
}

/// Copies the content, reads it again, and compares. The permissions are those of the source, limited by the umask.
pub(crate) fn copy_verified(source: &Path, destination: &Path) -> Result<()> {
    struct Copy<R, W>(R, W);
    impl<R: Read, W: Write> Read for Copy<R, W> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let len = self.0.read(buffer)?;
            self.1.write_all(&buffer[..len])?;
            Ok(len)
        }
    }

    let input = File::open(source)?;
    let before = input.metadata()?;
    let mut options = OpenOptions::new();
    let options = options.write(true).create_new(true).mode(before.mode() & 0o777);
    let output = options.open(destination)?;
    let hash = compute_hash_reader(Copy(&input, &output))?;
    output.sync_all()?;
    let after = input.metadata()?;
    if (before.len(), before.modified()?) != (after.len(), after.modified()?) || output.metadata()?.len() != after.len()
    {
        let message = format!("File has changed while it was copied: {}", source.display());
        return Err(Error::IllegalState(message));
    }
    if compute_hash_file(destination)? != hash {
        let message = format!("The copy is not the same as the file: {}", source.display());
        return Err(Error::Internal(message));
    }
    Ok(())
}

/// The book which a file will be, once it's at its destination.
pub(crate) fn scan_as(file: &Path, destination: &Path) -> Result<Book> {
    let metadata = file.metadata()?;
    let file_name = name(destination);
    let url = path_to_url(destination, false);
    let mut book = Book::new(name_without_extension(&file_name), url, updated_time(&metadata)?);
    book.file_size = metadata.len() as i64;
    Ok(book)
}

/// Compares the file with what the last scan found.
pub(crate) fn is_unchanged(book: &Book) -> Result<bool> {
    let path = book.path();
    match path.metadata() {
        Ok(metadata) => Ok(!date_not_equals(updated_time(&metadata)?, book.file_last_modified)
            && metadata.len() as i64 == book.file_size),
        Err(e) if is_missing(&e) => Err(not_found(&path)),
        Err(e) => Err(e.into()),
    }
}

pub(crate) fn is_missing(e: &io::Error) -> bool {
    matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

pub(crate) fn not_found(path: &Path) -> Error {
    io::Error::new(ErrorKind::NotFound, format!("File not found: {}", path.display())).into()
}

pub(crate) fn already_exists(path: &Path) -> Error {
    let message = format!("Destination file already exists: {}", path.display());
    io::Error::new(ErrorKind::AlreadyExists, message).into()
}

/// Whether there is something with this name, even a broken link.
pub(crate) fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

pub(crate) enum NewFile {
    Temporary(TempPath),
    /// A file of a user, which is renamed itself.
    Original(PathBuf),
}

impl NewFile {
    pub fn path(&self) -> &Path {
        match self {
            NewFile::Temporary(path) => path,
            NewFile::Original(path) => path,
        }
    }

    /// Never replaces a file.
    pub fn place(self, destination: &Path) -> Result<Placed> {
        let renamed = match renameat_with(CWD, self.path(), CWD, destination, RenameFlags::NOREPLACE) {
            Err(e) if is_unsupported(e) && exists(destination) => Err(Errno::EXIST.into()),
            // for example on a network share, where nothing is better than checking first
            Err(e) if is_unsupported(e) => std::fs::rename(self.path(), destination),
            renamed => renamed.map_err(Into::into),
        };
        match renamed {
            Ok(()) => self.placed(destination, Change::Added),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Err(already_exists(destination)),
            Err(e) => Err(e.into()),
        }
    }

    /// Replaces a file in a single step.
    pub fn replace(self, destination: &Path) -> Result<Placed> {
        if matches!(self, NewFile::Temporary(_)) {
            // the old file gets the temporary name, and can be put back until the changes are saved
            match renameat_with(CWD, self.path(), CWD, destination, RenameFlags::EXCHANGE) {
                Ok(()) => return self.placed(destination, Change::Exchanged),
                Err(e) if is_unsupported(e) => {}
                Err(e) => return Err(io::Error::from(e).into()),
            }
        }
        std::fs::rename(self.path(), destination)?;
        self.placed(destination, Change::Replaced)
    }

    fn placed(self, destination: &Path, change: Change) -> Result<Placed> {
        sync_directory(destination);
        Ok(Placed {
            file: self,
            destination: destination.to_owned(),
            change,
        })
    }
}

fn is_unsupported(e: Errno) -> bool {
    matches!(e, Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP)
}

/// Makes sure that the new names of files are on the disk.
pub(crate) fn sync_directory(file: &Path) {
    let directory = file.parent().unwrap_or(Path::new("/"));
    if let Err(e) = File::open(directory).and_then(|d| d.sync_all()) {
        // not all file systems can do this
        tracing::debug!("Could not flush the directory {}: {e}", directory.display());
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    Added,
    Exchanged,
    Replaced,
}

/// A new file at its destination. Dropping this deletes the file which was replaced, if it still exists.
pub(crate) struct Placed {
    file: NewFile,
    destination: PathBuf,
    change: Change,
}

impl Placed {
    fn undo(self) -> io::Result<()> {
        let (from, to) = (&self.destination, self.file.path());
        match self.change {
            Change::Added => renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE).or_else(|e| {
                if is_unsupported(e) {
                    rustix::fs::rename(from, to)
                } else {
                    Err(e)
                }
            })?,
            Change::Exchanged => renameat_with(CWD, from, CWD, to, RenameFlags::EXCHANGE)?,
            // the new file is complete, and the next scan finds that it has changed
            Change::Replaced => {}
        }
        sync_directory(from);
        Ok(())
    }
}

/// Changes the file, then commits. `book` is what was saved by the transaction. The file is changed as late as
/// possible, because only the commit can fail after it, and it's undone in that case.
pub(crate) async fn place_and_commit(
    s: &Services,
    c: Conn,
    book: &Book,
    place: impl FnOnce() -> Result<Placed> + Send + 'static,
) -> Result<()> {
    let placed = blocking(place).await?;
    let Err(e) = c.commit().await else {
        return Ok(());
    };
    // when the connection is lost, the changes can be saved even if there is an error
    let saved = match s.read().await {
        Ok(mut c) => dao::book::find_by_id_or_null(&mut c, &book.id)
            .await
            .map_err(Error::from),
        Err(e) => Err(e),
    };
    match saved {
        Ok(Some(saved))
            if saved.url == book.url && !date_not_equals(saved.file_last_modified, book.file_last_modified) =>
        {
            tracing::warn!("The changes were saved despite an error: {e}");
            return Ok(());
        }
        Ok(_) => {
            if let Err(e) = blocking(move || Ok(placed.undo()?)).await {
                tracing::error!("Could not put back the files of {}: {e}", book.url);
            }
        }
        // both files are kept, the next scan finds out
        Err(_) => tracing::error!("The database is not available, {} could be there twice", book.url),
    }
    Err(e.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(directory: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(directory)
            .unwrap()
            .map(|e| name(&e.unwrap().path()))
            .collect();
        names.sort();
        names
    }

    fn temporary(directory: &Path, content: &str) -> NewFile {
        let path = temporary_path(directory, "key").unwrap();
        std::fs::write(&path, content).unwrap();
        NewFile::Temporary(path)
    }

    #[test]
    fn a_new_file_never_replaces_another() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("a.cbz");
        std::fs::write(&destination, "old").unwrap();
        let error = temporary(dir.path(), "new").place(&destination).err().unwrap();
        assert!(matches!(error, Error::Io(e) if e.kind() == ErrorKind::AlreadyExists));
        assert_eq!(std::fs::read_to_string(&destination).unwrap(), "old");
        assert_eq!(names(dir.path()), ["a.cbz"]);
        // a broken link is something too
        let link = dir.path().join("b.cbz");
        std::os::unix::fs::symlink("nowhere", &link).unwrap();
        assert!(temporary(dir.path(), "new").place(&link).is_err());
        assert!(link.is_symlink());
    }

    #[test]
    fn changes_are_undone() {
        let dir = tempfile::tempdir().unwrap();
        let destination = dir.path().join("a.cbz");
        let read = || std::fs::read_to_string(&destination).unwrap();
        let placed = temporary(dir.path(), "1").place(&destination).unwrap();
        assert_eq!(read(), "1");
        placed.undo().unwrap();
        assert!(names(dir.path()).is_empty());

        drop(temporary(dir.path(), "1").place(&destination).unwrap());
        let placed = temporary(dir.path(), "2").replace(&destination).unwrap();
        assert_eq!((placed.change, read().as_str()), (Change::Exchanged, "2"));
        placed.undo().unwrap();
        assert_eq!((read().as_str(), names(dir.path())), ("1", vec!["a.cbz".to_owned()]));
        drop(temporary(dir.path(), "2").replace(&destination).unwrap());
        assert_eq!((read().as_str(), names(dir.path())), ("2", vec!["a.cbz".to_owned()]));

        // a file of a user goes back where it was
        let original = dir.path().join("original");
        std::fs::rename(&destination, &original).unwrap();
        let placed = NewFile::Original(original.clone()).place(&destination).unwrap();
        assert!(!original.exists());
        placed.undo().unwrap();
        assert_eq!(names(dir.path()), ["original"]);
    }

    #[test]
    fn files_of_a_killed_server_are_deleted() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".komga_key.tmp"), "half").unwrap();
        std::fs::write(dir.path().join(".komga_other.tmp"), "someone else").unwrap();
        let path = temporary_path(dir.path(), "key").unwrap();
        assert_eq!(names(dir.path()), [".komga_other.tmp"]);
        std::fs::write(&path, "x").unwrap();
        drop(path);
        assert_eq!(names(dir.path()), [".komga_other.tmp"]);
    }

    #[test]
    fn copies() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (source, copy) = (dir.path().join("a"), dir.path().join("b"));
        std::fs::write(&source, vec![7; 200_000]).unwrap();
        std::fs::set_permissions(&source, PermissionsExt::from_mode(0o440)).unwrap();
        copy_verified(&source, &copy).unwrap();
        assert_eq!(std::fs::read(&copy).unwrap(), vec![7; 200_000]);
        assert_eq!(copy.metadata().unwrap().mode() & 0o777, 0o440);
        assert!(copy_verified(&source, &copy).is_err());
        assert!(copy_verified(dir.path(), &dir.path().join("c")).is_err());
    }
}
