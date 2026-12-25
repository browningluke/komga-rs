//! Hashes stored in the database of Komga after scanning the same files.
use komga_media::{hash, koreader};
use std::path::Path;

#[test]
fn hashes_of_books() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    for (name, file_hash, koreader_hash) in [
        (
            "archives/zip.zip",
            "a68c42c7d487fdea6466e164dead07a5",
            "77aca71b6c0e4343d35c6317c1eeb0f8",
        ),
        (
            "archives/rar4.rar",
            "3782e0705246385607383d878e8acc26",
            "096e6cb614ca252385cce9e313eecf80",
        ),
        (
            "archives/epub3.epub",
            "7d8bddd17117f70cd033e2c166a1a3a0",
            "4300992b56baf3d82b11490010eb2487",
        ),
        (
            "pdf/komga.pdf",
            "e339d4a8edb00b42bd2d2fb48066f054",
            "3a5e9b4f9a9b5422767ea04193a07093",
        ),
        (
            "epub/The Incomplete Theft - Ralph Burke.epub",
            "9bd543fe13dd88a418d079635b584af6",
            "240b04159212dab2c938d14b4b976af6",
        ),
    ] {
        assert_eq!(hash::compute_hash_file(&root.join(name)).unwrap(), file_hash, "{name}");
        assert_eq!(
            koreader::compute_hash(&root.join(name)).unwrap(),
            koreader_hash,
            "{name}"
        );
    }
    assert!(hash::compute_hash_file(Path::new("/missing")).is_err());
    assert!(koreader::compute_hash(Path::new("/missing")).is_err());
}
