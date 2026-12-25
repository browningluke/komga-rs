//! Ports `KoreaderHasher.kt`: the partial MD5 used by KOReader to identify documents.
use md5::{Digest, Md5};
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;

const SIZE: usize = 1024;

/// Hashes 1024 bytes at offsets 0, 1 KiB, 4 KiB, 16 KiB, up to 1 GiB.
pub fn compute_hash(path: &Path) -> io::Result<String> {
    let file = File::open(path)?;
    let mut digest = Md5::new();
    let mut buffer = [0; SIZE];
    for i in 0..12 {
        // the original shifts a 64 bits 1024 by -2 for the first block, which wraps around and gives 0
        let offset = if i == 0 { 0 } else { (SIZE as u64) << (2 * (i - 1)) };
        let mut len = 0;
        while len < SIZE {
            match file.read_at(&mut buffer[len..], offset + len as u64) {
                Ok(0) => break,
                Ok(n) => len += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        digest.update(&buffer[..len]);
    }
    Ok(hex::encode(digest.finalize()))
}
