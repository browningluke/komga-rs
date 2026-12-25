//! Ports `TransientBookCache.kt`: books outside of libraries, which are only in memory.
use komga_core::model::TransientBook;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::time::Instant;

const EXPIRE_AFTER_ACCESS: Duration = Duration::from_secs(3600);

/// Books are forgotten when nobody asked for them for an hour.
#[derive(Default)]
pub struct TransientBookCache(Mutex<HashMap<String, (Instant, Arc<TransientBook>)>>);

impl TransientBookCache {
    pub fn find_by_id_or_null(&self, id: &str) -> Option<Arc<TransientBook>> {
        let mut books = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        books.retain(|_, (accessed, _)| accessed.elapsed() < EXPIRE_AFTER_ACCESS);
        let (accessed, book) = books.get_mut(id)?;
        *accessed = Instant::now();
        Some(book.clone())
    }

    pub fn save(&self, new: impl IntoIterator<Item = Arc<TransientBook>>) {
        let mut books = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        books.retain(|_, (accessed, _)| accessed.elapsed() < EXPIRE_AFTER_ACCESS);
        let now = Instant::now();
        books.extend(new.into_iter().map(|b| (b.book.id.clone(), (now, b))));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use komga_core::model::{Book, Media};

    #[tokio::test(start_paused = true)]
    async fn books_expire_an_hour_after_the_last_access() {
        let cache = TransientBookCache::default();
        let book = |name: &str| {
            Arc::new(TransientBook {
                book: Book::new(name, "file:/x.cbz", Default::default()),
                media: Media::default(),
                number: None,
                series_id: None,
            })
        };
        let (a, b) = (book("a"), book("b"));
        cache.save([a.clone(), b.clone()]);
        for _ in 0..3 {
            tokio::time::advance(Duration::from_secs(50 * 60)).await;
            assert_eq!(cache.find_by_id_or_null(&a.book.id), Some(a.clone()));
        }
        assert_eq!(cache.find_by_id_or_null(&b.book.id), None);
        assert_eq!(cache.0.lock().unwrap().len(), 1);
    }
}
