//! Ports `TempDirectoryChecker.kt`.
use komga_core::{Error, Result};
use std::path::Path;

/// Creates the directory for temporary files if it is missing, and checks that it is writable.
pub fn check_temp_directory() -> Result<()> {
    check(&std::env::temp_dir())
}

fn check(dir: &Path) -> Result<()> {
    if !dir.exists() {
        tracing::warn!(
            "Temp directory does not exist, attempting to create it: {}",
            dir.display()
        );
        std::fs::create_dir_all(dir).map_err(|e| {
            let message = format!("Could not create missing temp directory: {}: {e}", dir.display());
            Error::Configuration(message)
        })?;
        tracing::info!("Created missing temp directory: {}", dir.display());
    }
    tempfile::tempfile_in(dir)
        .map(drop)
        .map_err(|e| Error::Configuration(format!("Temp directory is not writable: {}: {e}", dir.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_missing_directories() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("a/b");
        check(&missing).unwrap();
        assert!(missing.is_dir());
        check(&missing).unwrap();

        let file = dir.path().join("file");
        std::fs::write(&file, "").unwrap();
        assert!(check(&file).unwrap_err().to_string().contains("not writable"));
        assert!(
            check(&file.join("x"))
                .unwrap_err()
                .to_string()
                .contains("Could not create")
        );
    }
}
