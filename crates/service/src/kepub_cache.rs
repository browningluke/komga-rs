//! Books converted to KEPUB for downloads. Ports `cachedKepub` of `KoboController.kt`.
//!
//! A device which lost the connection asks for the same book again. Converted files have no name on the disk: the
//! system deletes them once they are closed, even if the server is killed.
use crate::kepub_converter::convert_epub_to_kepub;
use crate::services::{Services, blocking, uninterrupted};
use komga_core::model::BookWithMedia;
use komga_core::{Error, Result};
use std::collections::HashMap;
use std::fs::File;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::Semaphore;
use tokio::time::Instant;

const EXPIRE_AFTER_ACCESS: Duration = Duration::from_secs(5 * 60);
/// The oldest one is removed first.
const MAX_FILES: usize = 10;
/// At the same time, for different books.
const MAX_CONVERSIONS: usize = 2;

/// Several clients can read it at the same time, so it must be read by position.
#[derive(Debug)]
pub struct ConvertedKepub {
    pub file: File,
    pub size: u64,
}

struct CachedKepub {
    key: String,
    accessed: Instant,
    kepub: Arc<ConvertedKepub>,
}

#[derive(Clone)]
pub struct KepubCache(Arc<Inner>);

struct Inner {
    files: Mutex<Vec<CachedKepub>>,
    /// Held during a conversion, by key of the book.
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    conversions: Arc<Semaphore>,
}

impl Default for KepubCache {
    fn default() -> Self {
        KepubCache(Arc::new(Inner {
            files: Mutex::default(),
            locks: Mutex::default(),
            conversions: Arc::new(Semaphore::new(MAX_CONVERSIONS)),
        }))
    }
}

impl KepubCache {
    fn files(&self) -> MutexGuard<'_, Vec<CachedKepub>> {
        self.0.files.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn find(&self, key: &str) -> Option<Arc<ConvertedKepub>> {
        let mut files = self.files();
        let cached = files.iter_mut().find(|f| f.key == key)?;
        cached.accessed = Instant::now();
        Some(cached.kepub.clone())
    }

    fn insert(&self, key: String, kepub: Arc<ConvertedKepub>) {
        let mut files = self.files();
        if files.is_empty() {
            tokio::spawn(self.clone().remove_expired());
        }
        if files.len() >= MAX_FILES {
            let oldest = files.iter().enumerate().min_by_key(|(_, f)| f.accessed);
            if let Some((i, _)) = oldest {
                files.swap_remove(i);
            }
        }
        files.push(CachedKepub {
            key,
            accessed: Instant::now(),
            kepub,
        });
    }

    /// Runs as long as there are files.
    async fn remove_expired(self) {
        loop {
            let next = self.files().iter().map(|f| f.accessed + EXPIRE_AFTER_ACCESS).min();
            tokio::time::sleep_until(next.unwrap_or_else(Instant::now)).await;
            let mut files = self.files();
            files.retain(|f| f.accessed.elapsed() < EXPIRE_AFTER_ACCESS);
            if files.is_empty() {
                return;
            }
        }
    }

    fn lock_of(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.0.locks.lock().unwrap_or_else(PoisonError::into_inner);
        // those which nobody holds or waits for
        locks.retain(|_, lock| Arc::strong_count(lock) > 1);
        locks.entry(key.to_owned()).or_default().clone()
    }
}

/// The book as a KEPUB. A book is only converted once, also when it's requested several times at the same time.
/// Returns the same errors as [`convert_epub_to_kepub`], and None if the conversion failed.
pub async fn get_kepub(s: &Services, book: BookWithMedia) -> Result<Option<Arc<ConvertedKepub>>> {
    let cache = s.kepub_cache.clone();
    let key = format!("{}-{}", book.book.id, book.book.file_last_modified);
    let guard = cache.lock_of(&key).lock_owned().await;
    if let Some(kepub) = cache.find(&key) {
        tracing::debug!("Found kepub in cache");
        return Ok(Some(kepub));
    }
    let permit = cache.0.conversions.clone().acquire_owned();
    let permit = permit.await.map_err(Error::internal)?;
    // continues when the client disconnects, it will ask again
    let s = s.clone();
    uninterrupted(async move {
        let _guards = (guard, permit);
        // books in different directories can have the same name
        let directory = tempfile::Builder::new().prefix("komga-kepub-").tempdir()?;
        let Some(path) = convert_epub_to_kepub(&s, &book, directory.path()).await? else {
            return Ok(None);
        };
        let kepub = blocking(move || {
            let file = File::open(path)?;
            directory.close()?;
            let size = file.metadata()?.len();
            Ok(Arc::new(ConvertedKepub { file, size }))
        })
        .await?;
        cache.insert(key, kepub.clone());
        Ok(Some(kepub))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kepub() -> Arc<ConvertedKepub> {
        let file = tempfile::tempfile().unwrap();
        Arc::new(ConvertedKepub { file, size: 0 })
    }

    #[tokio::test(start_paused = true)]
    async fn files_are_removed_after_a_while() {
        let cache = KepubCache::default();
        let minutes = |n: u64| tokio::time::sleep(Duration::from_secs(n * 60 + 1));
        cache.insert("a".to_owned(), kepub());
        cache.insert("b".to_owned(), kepub());
        minutes(4).await;
        assert!(cache.find("a").is_some());
        minutes(4).await;
        // without any other access
        let keys: Vec<String> = cache.files().iter().map(|f| f.key.clone()).collect();
        assert_eq!(keys, ["a"]);
        minutes(5).await;
        assert!(cache.files().is_empty());
        cache.insert("c".to_owned(), kepub());
        minutes(6).await;
        assert!(cache.files().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn the_number_of_files_is_limited() {
        let cache = KepubCache::default();
        for i in 0..MAX_FILES + 2 {
            cache.insert(i.to_string(), kepub());
            tokio::time::advance(Duration::from_secs(1)).await;
            assert!(cache.find("0").is_some());
        }
        assert_eq!(cache.files().len(), MAX_FILES);
        assert!(cache.find("1").is_none() && cache.find("2").is_none() && cache.find("3").is_some());
    }

    #[test]
    fn unused_locks_are_forgotten() {
        let cache = KepubCache::default();
        let used = cache.lock_of("a");
        drop(cache.lock_of("b"));
        assert!(Arc::ptr_eq(&used, &cache.lock_of("a")));
        assert_eq!(cache.0.locks.lock().unwrap().len(), 1);
    }
}
