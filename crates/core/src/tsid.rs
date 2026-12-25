//! Time-sorted ids, like `TsidCreator.getTsid256()`: 42 bits of milliseconds since 2020, 8 bits of node, 14 bits of counter.
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const EPOCH_MS: u64 = 1_577_836_800_000;
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

fn random() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new().build_hasher().finish()
}

static NODE: LazyLock<u64> = LazyLock::new(|| random() & 0xFF);
static LAST: Mutex<(u64, u64)> = Mutex::new((0, 0));

pub fn new_id() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let (time, counter) = {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if now > last.0 {
            *last = (now, random() & 0x3FFF);
        } else {
            // same millisecond, or the clock went back: ids must still increase
            last.1 += 1;
            if last.1 > 0x3FFF {
                *last = (last.0 + 1, 0);
            }
        }
        *last
    };
    encode(((time.saturating_sub(EPOCH_MS)) << 22) | (*NODE << 14) | counter)
}

fn encode(value: u64) -> String {
    (0..13)
        .rev()
        .map(|i| ALPHABET[(value >> (i * 5) & 31) as usize] as char)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_sorted() {
        let ids: Vec<String> = (0..50_000).map(|_| new_id()).collect();
        assert!(ids.windows(2).all(|w| w[0] < w[1]));
        assert!(ids.iter().all(|i| i.len() == 13));
    }
}
