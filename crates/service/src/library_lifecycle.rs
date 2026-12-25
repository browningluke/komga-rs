//! Ports `LibraryLifecycle.kt`.
use crate::series_lifecycle;
use crate::services::{Services, blocking};
use komga_core::event::DomainEvent;
use komga_core::model::Library;
use komga_core::task::{DEFAULT_PRIORITY, LOWEST_PRIORITY};
use komga_core::{Error, Result};
use komga_db::dao;
use std::io;

/// Fails with [`Error::Io`] if the directory doesn't exist, [`Error::DirectoryNotFound`], [`Error::DuplicateName`], or
/// [`Error::PathContainedInPath`]. Returns the library as it's stored.
pub async fn add_library(s: &Services, library: &Library) -> Result<Library> {
    tracing::info!(
        "Adding new library: {} with root folder: {}",
        library.name,
        library.root
    );
    let existing = dao::library::find_all(&mut s.read().await?).await?;
    check_library_validity(library, existing).await?;

    let mut c = s.begin().await?;
    dao::library::insert(&mut c, library).await?;
    let created = dao::library::find_by_id(&mut c, &library.id).await?;
    c.commit().await?;
    s.task_emitter
        .scan_library(&library.id, false, DEFAULT_PRIORITY)
        .await?;
    s.events.publish(DomainEvent::LibraryAdded(library.clone()));
    // the original only does it at the next start, or when the interval changes
    s.library_scan_scheduler.schedule_scan(library);
    Ok(created)
}

/// Fails like [`add_library`].
pub async fn update_library(s: &Services, to_update: &Library) -> Result<()> {
    tracing::info!("Updating library: {}", to_update.id);
    let mut libraries = dao::library::find_all(&mut s.read().await?).await?;
    let current = libraries.iter().position(|l| l.id == to_update.id);
    let current = current.ok_or_else(|| Error::EntryNotFound(format!("Library {} does not exist", to_update.id)))?;
    let current = libraries.remove(current);
    check_library_validity(to_update, libraries).await?;

    let mut c = s.begin().await?;
    dao::library::update(&mut c, to_update).await?;
    c.commit().await?;

    if current.scan_interval != to_update.scan_interval {
        s.library_scan_scheduler.schedule_scan(to_update);
    }
    let emitter = &s.task_emitter;
    if check_library_should_rescan(&current, to_update) {
        emitter.scan_library(&to_update.id, false, DEFAULT_PRIORITY).await?;
    }
    if to_update.hash_files && !current.hash_files {
        emitter.hash_books_without_hash(to_update).await?;
    }
    if to_update.hash_koreader && !current.hash_koreader {
        emitter.hash_books_without_hash_koreader(to_update).await?;
    }
    if to_update.hash_pages && !current.hash_pages {
        emitter
            .find_books_with_missing_page_hash(to_update, LOWEST_PRIORITY)
            .await?;
    }
    if to_update.repair_extensions && !current.repair_extensions {
        emitter.repair_extensions(to_update, LOWEST_PRIORITY).await?;
    }
    if to_update.convert_to_cbz && !current.convert_to_cbz {
        emitter.find_books_to_convert(to_update, LOWEST_PRIORITY).await?;
    }
    s.events.publish(DomainEvent::LibraryUpdated(to_update.clone()));
    Ok(())
}

fn check_library_should_rescan(existing: &Library, updated: &Library) -> bool {
    existing.root != updated.root
        || existing.oneshots_directory != updated.oneshots_directory
        || existing.scan_cbx != updated.scan_cbx
        || existing.scan_pdf != updated.scan_pdf
        || existing.scan_epub != updated.scan_epub
        || existing.scan_force_modified_time != updated.scan_force_modified_time
        || !same_values(&existing.scan_directory_exclusions, &updated.scan_directory_exclusions)
}

/// The original compares sets.
fn same_values(a: &[String], b: &[String]) -> bool {
    a.iter().all(|v| b.contains(v)) && b.iter().all(|v| a.contains(v))
}

async fn check_library_validity(library: &Library, existing: Vec<Library>) -> Result<()> {
    let (path, root) = (library.path(), library.root.clone());
    blocking(move || {
        if !path.exists() {
            let message = format!("Library root folder does not exist: {root}");
            return Err(io::Error::new(io::ErrorKind::NotFound, message).into());
        }
        if !path.is_dir() {
            return Err(Error::DirectoryNotFound {
                message: format!("Library root folder is not a folder: {root}"),
                code: String::new(),
            });
        }
        Ok(())
    })
    .await?;
    if existing.iter().any(|l| l.name == library.name) {
        return Err(Error::DuplicateName {
            message: "Library name already exists".to_owned(),
            code: String::new(),
        });
    }
    let path = library.path();
    for other in existing {
        let other_path = other.path();
        let relation = if path.starts_with(&other_path) {
            "child"
        } else if other_path.starts_with(&path) {
            "parent"
        } else {
            continue;
        };
        return Err(Error::PathContainedInPath {
            message: format!(
                "Library path {} is a {relation} of existing library {}: {}",
                path.display(),
                other.name,
                other_path.display()
            ),
            code: String::new(),
        });
    }
    Ok(())
}

pub async fn delete_library(s: &Services, library: &Library) -> Result<()> {
    tracing::info!("Deleting library: {} ({})", library.name, library.id);
    s.library_scan_scheduler.cancel_scan(&library.id);
    // in several transactions, so that others don't have to wait
    let series = dao::series::find_all_by_library_id(&mut s.read().await?, &library.id).await?;
    series_lifecycle::delete_many(s, series).await?;

    let mut c = s.begin().await?;
    // added by a scan meanwhile
    let series = dao::series::find_all_by_library_id(&mut c, &library.id).await?;
    let events = series_lifecycle::delete_in(&mut c, series).await?;
    dao::sidecar::delete_by_library_id(&mut c, &library.id).await?;
    dao::library::delete(&mut c, &library.id).await?;
    c.commit().await?;
    for event in events {
        s.events.publish(event);
    }
    s.events.publish(DomainEvent::LibraryDeleted(library.clone()));
    Ok(())
}
