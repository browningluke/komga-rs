//! Limits how many passwords can be guessed. The original server has no limit.
use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
use tokio::time::Instant;

/// Different wrong passwords for one account from one address. The same one again doesn't count: this is a device with
/// an old password.
const MAX_PASSWORDS: usize = 10;
/// Counts from the last password which was new.
pub const DURATION: Duration = Duration::from_secs(5 * 60);
/// Anyone can use any name, so the memory needs a limit.
const MAX_ENTRIES: usize = 10_000;

#[derive(Default)]
pub struct LoginLimit {
    /// Passwords, names, and addresses are only kept as hashes, with a random key.
    hasher: RandomState,
    entries: Mutex<HashMap<u64, Entry>>,
}

struct Entry {
    passwords: Vec<u64>,
    end: Instant,
}

impl LoginLimit {
    /// Call it before the password is checked: it counts as wrong until [`LoginLimit::succeeded`]. Otherwise, many
    /// requests at once would all be accepted. Returns how long to wait if there were too many.
    pub fn attempt(&self, name: &str, address: &str, password: &str) -> Result<(), Duration> {
        let (key, password) = (self.key(name, address), self.hasher.hash_one(password));
        let now = Instant::now();
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if !entries.contains_key(&key) && entries.len() >= MAX_ENTRIES {
            entries.retain(|_, e| e.end > now);
            if entries.len() >= MAX_ENTRIES
                && let Some(oldest) = entries.iter().min_by_key(|(_, e)| e.end).map(|(key, _)| *key)
            {
                entries.remove(&oldest);
            }
        }
        let end = now + DURATION;
        let entry = entries.entry(key).or_insert(Entry { passwords: vec![], end });
        if entry.end <= now {
            entry.passwords.clear();
        }
        if entry.passwords.contains(&password) {
            return Ok(());
        }
        if entry.passwords.len() >= MAX_PASSWORDS {
            return Err(entry.end - now);
        }
        entry.passwords.push(password);
        entry.end = end;
        if entry.passwords.len() == MAX_PASSWORDS {
            tracing::warn!(
                "Too many different passwords for one user from {address:?}, others are refused for a while"
            );
        }
        Ok(())
    }

    /// The other passwords still count: a user of the same address must not help someone who is guessing.
    pub fn succeeded(&self, name: &str, address: &str, password: &str) {
        let (key, password) = (self.key(name, address), self.hasher.hash_one(password));
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = entries.get_mut(&key) {
            entry.passwords.retain(|p| *p != password);
            if entry.passwords.is_empty() {
                entries.remove(&key);
            }
        }
    }

    fn key(&self, name: &str, address: &str) -> u64 {
        // the case of the name doesn't matter for logins either
        self.hasher.hash_one((name.to_lowercase(), network(address)))
    }
}

/// The address without its port. A client with IPv6 usually has all addresses of a /64 network.
fn network(address: &str) -> String {
    let ip = address.parse::<SocketAddr>().map(|a| a.ip());
    let ip = ip.or_else(|_| address.trim_matches(['[', ']']).parse::<IpAddr>());
    match ip.map(|ip| ip.to_canonical()) {
        Ok(IpAddr::V6(ip)) => Ipv6Addr::from_bits(ip.to_bits() >> 64 << 64).to_string(),
        Ok(ip) => ip.to_string(),
        Err(_) => address.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fail(limit: &LoginLimit, count: usize) {
        for i in 0..count {
            limit.attempt("a", "1.1.1.1", &format!("wrong {i}")).unwrap();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_different_passwords_count() {
        let limit = LoginLimit::default();
        for _ in 0..100 {
            limit.attempt("a", "1.1.1.1", "old").unwrap();
        }
        fail(&limit, MAX_PASSWORDS - 1);
        assert_eq!(limit.attempt("A", "1.1.1.1:99", "x"), Err(DURATION));
        // these are known to be wrong, others are not affected
        for (name, address, password) in [("a", "1.1.1.1", "old"), ("b", "1.1.1.1", "x"), ("a", "1.1.1.2", "x")] {
            limit.attempt(name, address, password).unwrap();
        }
        // requests which are refused don't make it longer
        tokio::time::advance(DURATION / 2).await;
        assert_eq!(limit.attempt("a", "1.1.1.1", "x"), Err(DURATION / 2));
        tokio::time::advance(DURATION / 2).await;
        fail(&limit, MAX_PASSWORDS);
        assert!(limit.attempt("a", "1.1.1.1", "x").is_err());
    }

    #[test]
    fn valid_passwords_do_not_count() {
        let limit = LoginLimit::default();
        for i in 0..100 {
            limit.attempt("a", "1.1.1.1", &i.to_string()).unwrap();
            limit.succeeded("a", "1.1.1.1", &i.to_string());
        }
        assert!(limit.entries.lock().unwrap().is_empty());
        // but they don't reset the others
        fail(&limit, MAX_PASSWORDS - 1);
        limit.attempt("a", "1.1.1.1", "valid").unwrap();
        limit.succeeded("a", "1.1.1.1", "valid");
        limit.attempt("a", "1.1.1.1", "last").unwrap();
        assert!(limit.attempt("a", "1.1.1.1", "x").is_err());
    }

    #[test]
    fn the_memory_is_limited() {
        let limit = LoginLimit::default();
        for i in 0..MAX_ENTRIES + 10 {
            limit.attempt(&i.to_string(), "1.1.1.1", "x").unwrap();
        }
        assert_eq!(limit.entries.lock().unwrap().len(), MAX_ENTRIES);
    }

    #[test]
    fn networks() {
        for (address, expected) in [
            ("1.2.3.4", "1.2.3.4"),
            ("1.2.3.4:99", "1.2.3.4"),
            ("::ffff:1.2.3.4", "1.2.3.4"),
            ("2001:db8:1:2:3:4:5:6", "2001:db8:1:2::"),
            ("[2001:db8:1:2::9]:44", "2001:db8:1:2::"),
            ("[2001:db8:1:2::9]", "2001:db8:1:2::"),
            ("unknown", "unknown"),
        ] {
            assert_eq!(network(address), expected);
        }
    }
}
