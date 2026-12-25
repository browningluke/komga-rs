//! Ports `Hasher.kt`: XXH3 128 bits with seed 0, as lowercase hexadecimal.
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use xxhash_rust::xxh3::{Xxh3Default, xxh3_128};

pub fn compute_hash_file(path: &Path) -> io::Result<String> {
    compute_hash_reader(File::open(path)?)
}

pub fn compute_hash_reader(mut reader: impl Read) -> io::Result<String> {
    let mut hasher = Xxh3Default::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(format!("{:032x}", hasher.digest128())),
            Ok(n) => hasher.update(&buffer[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

pub fn compute_hash(bytes: &[u8]) -> String {
    format!("{:032x}", xxh3_128(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_and_one_shot_agree() {
        let data: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        assert_eq!(compute_hash_reader(&data[..]).unwrap(), compute_hash(&data));
        assert_eq!(compute_hash(b""), "99aa06d3014798d86001c324468d497f");
    }
}
