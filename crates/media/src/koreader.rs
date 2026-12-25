//! Ports `KoreaderHasher.kt`: the partial MD5 used by KOReader to identify documents.
use md5::{Digest, Md5};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

const SIZE: u64 = 1024;

/// Hashes 1024 bytes at offsets 0, 1 KiB, 4 KiB, 16 KiB, up to 1 GiB.
pub fn compute_hash(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut content = vec![];
    for i in 0..12 {
        // the original shifts a 64 bits 1024 by -2 for the first block, which wraps around and gives 0
        let offset = if i == 0 { 0 } else { SIZE << (2 * (i - 1)) };
        file.seek(SeekFrom::Start(offset))?;
        (&file).take(SIZE).read_to_end(&mut content)?;
    }
    Ok(hex::encode(Md5::digest(&content)))
}
