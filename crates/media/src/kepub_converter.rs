//! Ports the part of `KepubConverter.kt` which runs kepubify.
use komga_core::{Error, Result};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// True for an executable file, or for the name of a program in the `PATH`.
pub fn is_executable(kepubify: &Path) -> bool {
    if kepubify
        .metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    {
        return true;
    }
    let child = Command::new(kepubify)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let status = child
        .map_err(Error::from)
        .and_then(|mut c| wait(&mut c, Duration::from_secs(3)));
    status
        .inspect_err(|e| tracing::warn!("Error while verifying executable: {}: {e}", kepubify.display()))
        .is_ok_and(|s| s.success())
}

/// Converts a book, and returns the path of the new file in `destination_dir`. It replaces an existing file.
/// The caller has to check that the book is an EPUB, but not a KEPUB, and to save the size as a book projection.
pub fn convert_epub_to_kepub(kepubify: &Path, book: &Path, destination_dir: &Path) -> Result<PathBuf> {
    if !destination_dir.is_dir() {
        let message = format!("Destination directory does not exist: {}", destination_dir.display());
        return Err(Error::InvalidArgument(message));
    }
    // kepubify needs this extension to convert
    let mut file_name = book.file_stem().unwrap_or_default().to_owned();
    file_name.push(".kepub.epub");
    let destination = destination_dir.join(file_name);
    match std::fs::remove_file(&destination) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }

    // the output goes to a file, because a full pipe would block the program
    let mut errors = tempfile::tempfile()?;
    let mut child = Command::new(kepubify)
        .arg(book)
        .arg("-o")
        .arg(&destination)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(errors.try_clone()?)
        .spawn()?;
    let status = wait(&mut child, Duration::from_secs(10))?;
    if !status.success() {
        use std::io::{Read, Seek};
        let mut message = vec![];
        errors.rewind()?;
        errors.take(4096).read_to_end(&mut message)?;
        let message = String::from_utf8_lossy(&message).trim().replace('\n', " ");
        return Err(Error::Internal(format!("Kepub conversion failed: {message}")));
    }
    if !destination.exists() {
        return Err(Error::Internal(format!(
            "Converted file not found: {}",
            destination.display()
        )));
    }
    Ok(destination)
}

/// Stops the program if it takes too long.
fn wait(child: &mut Child, timeout: Duration) -> Result<ExitStatus> {
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if start.elapsed() > timeout {
            child.kill()?;
            child.wait()?;
            return Err(Error::Internal("Kepub conversion timeout".to_owned()));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, PoisonError};

    /// A program can't be started while another thread forks with the file still open for writing.
    static PROGRAMS: Mutex<()> = Mutex::new(());

    fn program(dir: &Path, script: &str) -> PathBuf {
        let path = dir.join("kepubify");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, PermissionsExt::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn converts() {
        let _guard = PROGRAMS.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = tempfile::tempdir().unwrap();
        let book = dir.path().join("My book.epub");
        std::fs::write(&book, "content").unwrap();
        let kepubify = program(dir.path(), "cp \"$1\" \"$3\"");
        assert!(is_executable(&kepubify));
        let kepub = convert_epub_to_kepub(&kepubify, &book, dir.path()).unwrap();
        assert_eq!(kepub, dir.path().join("My book.kepub.epub"));
        assert_eq!(std::fs::read(kepub).unwrap(), b"content");
        assert!(convert_epub_to_kepub(&kepubify, &book, &dir.path().join("missing")).is_err());
    }

    #[test]
    fn given_dummy_kepubify_when_converting_then_conversion_fails() {
        let _guard = PROGRAMS.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = tempfile::tempdir().unwrap();
        let book = dir.path().join("book.epub");
        std::fs::write(&book, "").unwrap();
        for (script, message) in [
            ("", "Converted file not found"),
            ("echo oops >&2; exit 1", "failed: oops"),
        ] {
            let error = convert_epub_to_kepub(&program(dir.path(), script), &book, dir.path()).unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
        }
        assert!(!is_executable(&dir.path().join("missing")));
        assert!(!is_executable(&book));
        assert!(is_executable(Path::new("true")));
    }
}
