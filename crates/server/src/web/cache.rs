//! A cache for things which come from other servers.
use super::error::ApiError;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tokio::time::Instant;

const EXPIRE_AFTER_ACCESS: Duration = Duration::from_secs(3600);

/// Keeps a value until nobody asked for it for an hour. Errors are not kept.
pub struct ExpiringCache<T>(Mutex<Option<(Instant, Arc<T>)>>);

impl<T> ExpiringCache<T> {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        ExpiringCache(Mutex::const_new(None))
    }

    /// Only one caller fetches the value, the others wait for it.
    pub async fn get<F: Future<Output = Result<T, ApiError>>>(
        &self,
        fetch: impl FnOnce() -> F,
    ) -> Result<Arc<T>, ApiError> {
        let mut cached = self.0.lock().await;
        let value = match cached.take() {
            Some((accessed, value)) if accessed.elapsed() < EXPIRE_AFTER_ACCESS => value,
            _ => Arc::new(fetch().await?),
        };
        *cached = Some((Instant::now(), value.clone()));
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn expires_after_the_last_access() {
        let cache = ExpiringCache::new();
        let minutes = |n: u64| Duration::from_secs(n * 60);
        assert!(
            cache
                .get(|| async { Err(ApiError::internal("offline")) })
                .await
                .is_err()
        );
        assert_eq!(*cache.get(|| async { Ok(1) }).await.unwrap(), 1);
        tokio::time::advance(minutes(50)).await;
        assert_eq!(*cache.get(|| async { Ok(2) }).await.unwrap(), 1);
        tokio::time::advance(minutes(50)).await;
        assert_eq!(*cache.get(|| async { Ok(3) }).await.unwrap(), 1);
        tokio::time::advance(minutes(61)).await;
        assert_eq!(*cache.get(|| async { Ok(4) }).await.unwrap(), 4);
    }
}
