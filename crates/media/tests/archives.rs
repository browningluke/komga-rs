//! Expected values come from Komga reading the same files.
use komga_core::model::{Dimension, MediaContainerEntry};
use komga_core::{Error, Result};
use komga_media::hash::compute_hash;
use komga_media::mediacontainer::content_detector::detect_media_type_file;
use komga_media::mediacontainer::divina::DivinaExtractor::{self, Rar, Zip};
use komga_media::zip_file::{MAX_FILE_SIZE, ZipFile, ZipStream, ZipWriter, get_zip_entry_bytes};
use std::path::{Path, PathBuf};

const PNG: &str = "b7fe3281eff6157695ecbb76bb89f8a2";
const JPEG: &str = "451c00101166cca03fe7dd8941f89c5c";

fn upstream(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/archives")
        .join(name)
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/archives")
        .join(name)
}

fn entries(extractor: DivinaExtractor, name: &str) -> Vec<MediaContainerEntry> {
    extractor.get_entries(&fixture(name), true).unwrap()
}

fn names(extractor: DivinaExtractor, name: &str) -> Vec<String> {
    entries(extractor, name).into_iter().map(|e| e.name).collect()
}

/// Names of the entries which can be read, checking that they can also be found by that name.
fn readable(extractor: DivinaExtractor, name: &str) -> Vec<String> {
    let entries = entries(extractor, name).into_iter().filter(|e| e.media_type.is_some());
    entries
        .map(|e| {
            let bytes = extractor
                .get_entry_stream(&fixture(name), &e.name, MAX_FILE_SIZE)
                .unwrap();
            if e.media_type.as_deref() == Some("image/png") {
                assert_eq!(compute_hash(&bytes), PNG, "{}", e.name);
                assert_eq!(
                    e.dimension,
                    Some(Dimension {
                        width: 300,
                        height: 200
                    })
                );
            }
            e.name
        })
        .collect()
}

fn code<T>(result: Result<T>) -> String {
    match result {
        Err(e) => e.code().to_owned(),
        Ok(_) => panic!("expected an error"),
    }
}

#[test]
fn given_archives_when_parsing_for_entries_then_returns_all_images() {
    let zips = ["zip", "zip-copy", "zip-bzip2", "zip-deflate64", "zip-lzma", "zip-ppmd"];
    let zips = zips.map(|n| (Zip, format!("{n}.zip"), 1));
    let rars = [("rar4", 3), ("rar4-solid", 3), ("rar5", 1), ("rar5-solid", 3)];
    let rars = rars.map(|(n, count)| (Rar, format!("{n}.rar"), count));
    for (extractor, name, count) in zips.into_iter().chain(rars) {
        for analyze_dimensions in [true, false] {
            let entries = extractor.get_entries(&upstream(&name), analyze_dimensions).unwrap();
            assert_eq!(entries.len(), count, "{name}");
            for (i, entry) in entries.iter().enumerate() {
                let expected = if count == 1 {
                    "komga.png".to_owned()
                } else {
                    format!("komga-{}.png", i + 1)
                };
                assert_eq!(entry.name, expected);
                assert_eq!(entry.media_type.as_deref(), Some("image/png"));
                assert_eq!(
                    entry.dimension,
                    analyze_dimensions.then_some(Dimension { width: 48, height: 48 })
                );
                assert_eq!(entry.file_size, Some(3108));
                let bytes = extractor
                    .get_entry_stream(&upstream(&name), &entry.name, MAX_FILE_SIZE)
                    .unwrap();
                assert_eq!(bytes.len(), 3108);
            }
        }
    }
}

#[test]
fn media_types_of_archives() {
    for (name, media_type) in [
        ("zip.zip", "application/zip"),
        ("zip-as-epub.epub", "application/zip"),
        ("epub3.epub", "application/epub+zip"),
        ("rar4.rar", "application/x-rar-compressed; version=4"),
        ("rar5.rar", "application/x-rar-compressed; version=5"),
        ("7zip.7z", "application/x-7z-compressed"),
    ] {
        assert_eq!(detect_media_type_file(&upstream(name)).unwrap(), media_type);
    }
}

#[test]
fn encrypted_archives() {
    for name in ["rar4-encrypted.rar", "rar5-encrypted.rar"] {
        assert_eq!(code(Rar.get_entries(&upstream(name), true)), "ERR_1002");
    }
    assert_eq!(code(Rar.get_entries(&fixture("r4partenc.rar"), true)), "ERR_1002");

    // for ZIP only the files are encrypted, not the archive
    let entries = Zip.get_entries(&upstream("zip-encrypted.zip"), true).unwrap();
    assert_eq!((entries.len(), &entries[0].media_type), (1, &None));
    assert!(entries[0].comment.is_some());
    assert_eq!(readable(Zip, "partenc.zip"), ["b.png"]);
}

#[test]
fn volumes_are_refused_for_rar4_only() {
    assert_eq!(code(Rar.get_entries(&fixture("r4volume.rar"), true)), "ERR_1004");
    assert_eq!(readable(Rar, "r5volume.rar"), ["a.png"]);
}

#[test]
fn entries_are_in_natural_order_without_directories() {
    assert_eq!(
        readable(Zip, "order.zip"),
        ["a/p1.png", "p1.png", "P2.png", "p10.png", "style.css"]
    );
    assert_eq!(
        readable(Rar, "r5dirs.rar"),
        ["dir/p2.png", "dir/p10.png", "x\\y.png", "\u{e9}\u{65e5}.jpg"]
    );
    // folders of RAR 4 are separated by backslashes
    assert_eq!(
        readable(Rar, "r4dirs.rar"),
        ["cover.jpg", "dir\\p2.png", "dir\\p10.png", "style.css"]
    );
}

#[test]
fn name_encodings() {
    assert_eq!(names(Zip, "cp437.zip"), ["?1.png", "?.jpg", "???.png"]);
    assert_eq!(
        readable(Zip, "unicodeextra.zip"),
        ["central.png", "local.png", "x.png", "\u{e9}1.png"]
    );
    assert_eq!(
        readable(Zip, "backslash.zip"),
        ["dir/a.png", "dir\\b.png", "x/dir\\c.png"]
    );
    assert_eq!(
        readable(Rar, "r4names.rar"),
        ["a\\b/c.png", "\u{82}.png", "\u{e9}\u{65e5}.png"]
    );
}

#[test]
fn duplicate_names_return_the_first_file() {
    for (extractor, name) in [(Zip, "dups.zip"), (Rar, "r4dups.rar")] {
        assert_eq!(names(extractor, name), ["a.png", "a.png"]);
        assert_eq!(
            compute_hash(
                &extractor
                    .get_entry_stream(&fixture(name), "a.png", MAX_FILE_SIZE)
                    .unwrap()
            ),
            PNG
        );
    }
}

#[test]
fn unusual_zip_structures() {
    for name in ["prefix.zip", "comment.zip", "stream.zip", "nonseek.zip", "bzip2.zip"] {
        assert_eq!(readable(Zip, name).len(), 1, "{name}");
    }
    assert_eq!(entries(Zip, "wrongsize.zip")[0].file_size, Some(5));
    assert_eq!(readable(Zip, "wrongsize.zip"), ["a.png"]);
    let empty = &entries(Zip, "emptyfile.zip")[0];
    assert_eq!(
        (empty.media_type.as_deref(), empty.file_size),
        (Some("application/octet-stream"), Some(0))
    );
}

#[test]
fn damaged_files_dont_hide_the_others() {
    assert_eq!(readable(Zip, "method.zip"), ["c.png"]);
    assert_eq!(readable(Zip, "lzma.zip"), [""; 0]);
    assert_eq!(readable(Zip, "garbage_deflate.zip"), ["b.png"]);
    for name in ["r4badcrc.rar", "r5badcrc.rar"] {
        assert_eq!(readable(Rar, name), ["b.png"]);
        assert_eq!(names(Rar, name), ["a.png", "b.png"]);
        assert!(Rar.get_entry_stream(&fixture(name), "a.png", MAX_FILE_SIZE).is_err());
    }
    assert_eq!(readable(Rar, "r4trunc.rar"), ["dir\\p2.png", "dir\\p10.png"]);
}

#[test]
fn damaged_archives_are_errors() {
    for name in ["trunc_cd.zip", "badoffset.zip"] {
        assert_eq!(code(Zip.get_entries(&fixture(name), true)), "", "{name}");
    }
    let missing = Path::new("/missing");
    assert!(matches!(Zip.get_entries(missing, true), Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound));
    assert!(Rar.get_entries(missing, true).is_err());
    assert!(Rar.get_entries(&fixture("order.zip"), true).is_err());
}

#[test]
fn missing_entries() {
    assert!(matches!(
        get_zip_entry_bytes(&fixture("order.zip"), "nope", MAX_FILE_SIZE),
        Err(Error::EntryNotFound(_))
    ));
    assert!(matches!(
        Rar.get_entry_stream(&fixture("r4dirs.rar"), "nope", MAX_FILE_SIZE),
        Err(Error::EntryNotFound(_))
    ));
}

#[test]
fn every_truncation_is_handled() {
    let file = tempfile::NamedTempFile::new().unwrap();
    for (extractor, name) in [
        (Zip, "comment.zip"),
        (Zip, "stream.zip"),
        (Rar, "r4names.rar"),
        (Rar, "r5badcrc.rar"),
    ] {
        let bytes = std::fs::read(fixture(name)).unwrap();
        for len in (0..bytes.len()).step_by(61) {
            std::fs::write(&file, &bytes[..len]).unwrap();
            let _ = extractor.get_entries(file.path(), true);
        }
    }
}

#[test]
fn converts_rar_to_zip() {
    let rar = fixture("r4dirs.rar");
    let mut zip = ZipWriter::new(vec![]);
    for entry in entries(Rar, "r4dirs.rar") {
        zip.add(
            &entry.name,
            &Rar.get_entry_stream(&rar, &entry.name, MAX_FILE_SIZE).unwrap()[..],
        )
        .unwrap();
    }
    let large = vec![7; 200_000];
    zip.add("\u{e9}/large.bin", &large[..]).unwrap();
    zip.add("empty", &b""[..]).unwrap();
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(&file, zip.finish().unwrap()).unwrap();

    assert_eq!(detect_media_type_file(file.path()).unwrap(), "application/zip");
    let read = |name: &str| get_zip_entry_bytes(file.path(), name, MAX_FILE_SIZE).unwrap();
    // a backslash without any slash becomes one, which Komga does too when it reads the archives it wrote
    assert_eq!(compute_hash(&read("dir/p10.png")), PNG);
    assert_eq!(compute_hash(&read("cover.jpg")), JPEG);
    assert_eq!(read("\u{e9}/large.bin"), large);
    assert_eq!(read("empty"), b"");
    let zip = ZipFile::open(file.path()).unwrap();
    assert_eq!(zip.entries.len(), 6);
    let large = zip.entry("\u{e9}/large.bin").unwrap();
    assert!(
        large.size == 200_000 && large.compressed_size > large.size,
        "deflate without compression"
    );
}

#[test]
fn streams_archives() {
    let mut zip = ZipStream::default();
    let mut out = vec![];
    let large = vec![7; 200_000];
    zip.start_entry("1 - \u{e9}.cbz", &mut out).unwrap();
    for piece in large.chunks(70_000) {
        zip.write_content(piece, &mut out);
    }
    zip.end_entry(&mut out);
    zip.start_entry("2 - empty.cbz", &mut out).unwrap();
    zip.end_entry(&mut out);
    zip.finish(&mut out);
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(&file, &out).unwrap();
    let zip = ZipFile::open(file.path()).unwrap();
    let entries: Vec<_> = zip.entries.iter().map(|e| (e.name.as_str(), e.size)).collect();
    assert_eq!(entries, [("1 - \u{e9}.cbz", 200_000), ("2 - empty.cbz", 0)]);
    assert_eq!(
        get_zip_entry_bytes(file.path(), "1 - \u{e9}.cbz", MAX_FILE_SIZE).unwrap(),
        large
    );
    assert_eq!(
        get_zip_entry_bytes(file.path(), "2 - empty.cbz", MAX_FILE_SIZE).unwrap(),
        b""
    );

    let mut out = vec![];
    ZipStream::default().finish(&mut out);
    std::fs::write(&file, &out).unwrap();
    assert!(ZipFile::open(file.path()).unwrap().entries.is_empty());
    let name = "x".repeat(usize::from(u16::MAX) + 1);
    assert!(ZipStream::default().start_entry(&name, &mut vec![]).is_err());
}
