//! Hashes of passwords and tokens. Ports `PasswordEncoderConfiguration.kt` and `TokenEncoder.kt`.
use bcrypt::Version;
use komga_core::{Error, Result};
use sha2::{Digest, Sha512};
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio::task::spawn_blocking;

/// The strength of `BCryptPasswordEncoder`.
const COST: u32 = 10;
/// bcrypt ignores what comes after.
const MAX_LENGTH: usize = 72;
/// A hash of the same strength which matches no known password.
const DUMMY_HASH: &str = "$2a$10$abcdefghijklmnopqrstuuFGIYi5lYSfhThM4nDCS51t9VXnkUwDm";

/// Cheap to clone.
#[derive(Clone)]
pub struct PasswordEncoder {
    /// Hashes are slow on purpose. Many logins at once must not use all the threads for blocking work.
    permits: Arc<Semaphore>,
}

impl Default for PasswordEncoder {
    fn default() -> Self {
        let processors = std::thread::available_parallelism().map_or(1, |n| n.get());
        PasswordEncoder {
            permits: Arc::new(Semaphore::new(processors)),
        }
    }
}

impl PasswordEncoder {
    pub async fn encode(&self, password: &str) -> Result<String> {
        if password.len() > MAX_LENGTH {
            return Err(Error::InvalidArgument(format!(
                "password cannot be more than {MAX_LENGTH} bytes"
            )));
        }
        let password = password.to_string();
        let hash = self.run(move || bcrypt::hash_with_result(password, COST)).await?;
        // the version written by the original server
        Ok(hash.map_err(Error::internal)?.format_for_version(Version::TwoA))
    }

    /// Without a hash, it takes as long as with one: nobody should be able to find out which users exist.
    pub async fn matches(&self, password: &str, hash: Option<&str>) -> Result<bool> {
        let hash = hash.filter(|h| !h.is_empty());
        let exists = hash.is_some();
        let (password, hash) = (password.to_string(), hash.unwrap_or(DUMMY_HASH).to_string());
        let matches = self.run(move || bcrypt::verify(password, &hash)).await?;
        Ok(matches.unwrap_or(false) && exists)
    }

    async fn run<T: Send + 'static>(&self, task: impl FnOnce() -> T + Send + 'static) -> Result<T> {
        let permit = self.permits.clone().acquire_owned().await.map_err(Error::internal)?;
        let task = move || {
            // kept until the end, even if the client is gone
            let _permit = permit;
            task()
        };
        spawn_blocking(task).await.map_err(Error::internal)
    }
}

/// Tokens are random, so they don't need a slow hash.
pub fn encode_token(token: &str) -> String {
    hex::encode(Sha512::digest(token))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[tokio::test]
    async fn passwords() {
        let encoder = PasswordEncoder::default();
        let hash = encoder.encode("pä:ß").await.unwrap();
        assert!(hash.starts_with("$2a$10$"), "{hash}");
        assert!(encoder.matches("pä:ß", Some(&hash)).await.unwrap());
        assert!(!encoder.matches("pä:s", Some(&hash)).await.unwrap());
        assert!(!encoder.matches("", Some("")).await.unwrap());
        assert!(!encoder.matches("x", Some("not a hash")).await.unwrap());

        // the length is in bytes
        assert!(encoder.encode(&"é".repeat(36)).await.is_ok());
        assert!(encoder.encode(&"é".repeat(37)).await.is_err());
    }

    /// Created by the original server.
    #[tokio::test]
    async fn hashes_of_the_original_server_are_valid() {
        let encoder = PasswordEncoder::default();
        let hash = "$2a$10$v0Yeh80VHgAiWeuDeYqp6udaTd8U41PJw7GP0/qlPrbN6a2eW6Oiy";
        assert!(encoder.matches("password", Some(hash)).await.unwrap());
    }

    #[tokio::test]
    async fn users_which_do_not_exist_take_as_long() {
        let encoder = PasswordEncoder::default();
        // an invalid hash would return at once
        assert!(bcrypt::verify("x", DUMMY_HASH).is_ok());
        let hash = encoder.encode("password").await.unwrap();
        let start = Instant::now();
        assert!(!encoder.matches("bad", Some(&hash)).await.unwrap());
        let known = start.elapsed();
        let start = Instant::now();
        assert!(!encoder.matches("bad", None).await.unwrap());
        assert!(start.elapsed() > known / 4);
    }

    #[test]
    fn tokens() {
        assert!(encode_token("abc").starts_with("ddaf35a193617abacc417349ae204131"));
    }
}
