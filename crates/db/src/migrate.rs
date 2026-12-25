//! Migrations, compatible with Flyway: the original server can open the same database.
use crc32fast::Hasher;

/// Same as Flyway: CRC32 of all lines, without line endings nor BOM.
pub fn checksum(script: &str) -> i32 {
    let mut hasher = Hasher::new();
    for line in script.strip_prefix('\u{feff}').unwrap_or(script).lines() {
        hasher.update(line.as_bytes());
    }
    hasher.finalize() as i32
}
