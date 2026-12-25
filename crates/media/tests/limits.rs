//! Files made to use a lot of memory. They are small, and made here.
use flate2::write::{DeflateEncoder, ZlibEncoder};
use flate2::{Compression, Crc};
use komga_core::model::Dimension;
use komga_media::image::analyzer::get_dimension;
use komga_media::image::converter::resize_image;
use komga_media::image::{ImageType, decode_to_luminance};
use komga_media::markup::{Document, Syntax};
use komga_media::mediacontainer::divina::DivinaExtractor::{Rar, Zip};
use komga_media::zip_file::{MAX_DOCUMENT_SIZE, MAX_PAGE_SIZE, ZipFile};
use std::io::Write;
use tempfile::NamedTempFile;

fn crc32(data: &[u8]) -> u32 {
    let mut crc = Crc::new();
    crc.update(data);
    crc.sum()
}

fn save(content: &[u8]) -> NamedTempFile {
    let mut file = NamedTempFile::new().unwrap();
    file.write_all(content).unwrap();
    file
}

struct Entry<'a> {
    name: String,
    /// Of the uncompressed content, as declared.
    size: u32,
    /// Compressed, or None to use the content of the previous entry.
    content: Option<&'a [u8]>,
}

fn entry<'a>(name: &str, size: u32, content: &'a [u8]) -> Entry<'a> {
    Entry {
        name: name.to_owned(),
        size,
        content: Some(content),
    }
}

fn zip(entries: &[Entry]) -> NamedTempFile {
    let (mut file, mut directory) = (vec![], vec![]);
    let (mut offset, mut len) = (0, 0);
    for entry in entries {
        if let Some(content) = entry.content {
            (offset, len) = (file.len() as u32, content.len() as u32);
            file.extend(b"PK\x03\x04\x14\0\0\0\x08\0\0\0\0\0\0\0\0\0");
            file.extend(len.to_le_bytes());
            file.extend(entry.size.to_le_bytes());
            file.extend((entry.name.len() as u16).to_le_bytes());
            file.extend([0; 2]);
            file.extend(entry.name.as_bytes());
            file.extend(content);
        }
        directory.extend(b"PK\x01\x02\x14\0\x14\0\0\0\x08\0\0\0\0\0\0\0\0\0");
        directory.extend(len.to_le_bytes());
        directory.extend(entry.size.to_le_bytes());
        directory.extend((entry.name.len() as u16).to_le_bytes());
        directory.extend([0; 12]);
        directory.extend(offset.to_le_bytes());
        directory.extend(entry.name.as_bytes());
    }
    let start = file.len() as u32;
    file.extend(&directory);
    file.extend(b"PK\x05\x06\0\0\0\0\0\0\0\0");
    file.extend((directory.len() as u32).to_le_bytes());
    file.extend(start.to_le_bytes());
    file.extend([0; 2]);
    save(&file)
}

fn deflated_zeros(size: usize) -> Vec<u8> {
    let mut encoder = DeflateEncoder::new(vec![], Compression::best());
    let block = vec![0; 1 << 20];
    for _ in 0..size >> 20 {
        encoder.write_all(&block).unwrap();
    }
    encoder.finish().unwrap()
}

#[test]
fn entries_which_lie_about_their_size_are_errors() {
    let (small, big) = (deflated_zeros(1 << 20), deflated_zeros(300 << 20));
    let file = zip(&[
        entry("good", 1 << 20, &small),
        entry("inexact", 1000, &small),
        entry("small", 1000, &big),
        entry("huge", u32::MAX - 1, &small),
        entry("honest", 300 << 20, &big),
    ]);
    let read = |name| Zip.get_entry_stream(file.path(), name, MAX_PAGE_SIZE);
    assert_eq!(read("good").unwrap().len(), 1 << 20);
    assert_eq!(read("inexact").unwrap().len(), 1 << 20);
    for name in ["small", "huge", "honest"] {
        let error = read(name).unwrap_err().to_string();
        assert!(error.contains("too big"), "{error}");
    }
    // the others can still be used
    assert_eq!(Zip.get_entries(file.path(), true).unwrap().len(), 5);
}

#[test]
fn limits_depend_on_the_use() {
    let content = deflated_zeros(65 << 20);
    let file = zip(&[entry("a", 65 << 20, &content)]);
    assert!(Zip.get_entry_stream(file.path(), "a", MAX_DOCUMENT_SIZE).is_err());
    assert!(Zip.get_entry_stream(file.path(), "a", MAX_PAGE_SIZE).is_ok());
}

#[test]
fn archives_with_too_many_entries_are_errors() {
    let entries = |count| {
        let entries = (0..count).map(|i| entry(&i.to_string(), 0, &[3, 0]));
        ZipFile::open(zip(&entries.collect::<Vec<_>>()).path()).map(|zip| zip.entries.len())
    };
    assert_eq!(entries(100_000).unwrap(), 100_000);
    assert!(entries(100_001).is_err());
}

#[test]
fn archives_which_repeat_the_same_content_are_errors() {
    let content = deflated_zeros(100 << 20);
    let open = |count| {
        let repeated = (0..count).map(|i| Entry {
            name: i.to_string(),
            size: 100 << 20,
            content: (i == 0).then_some(content.as_slice()),
        });
        ZipFile::open(zip(&repeated.collect::<Vec<_>>()).path()).map(|zip| zip.entries.len())
    };
    assert_eq!(open(2).unwrap(), 2);
    assert!(open(1000).is_err());
}

fn png(profile: &[u8]) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut add = |kind: &[u8; 4], data: &[u8]| {
        png.extend((data.len() as u32).to_be_bytes());
        let chunk = [kind.as_slice(), data].concat();
        png.extend(&chunk);
        png.extend(crc32(&chunk).to_be_bytes());
    };
    // 2 x 1 gray pixels
    add(b"IHDR", b"\0\0\0\x02\0\0\0\x01\x08\0\0\0\0");
    add(b"iCCP", &[b"a\0\0", profile].concat());
    let mut pixels = ZlibEncoder::new(vec![], Compression::best());
    pixels.write_all(&[0, 10, 200]).unwrap();
    add(b"IDAT", &pixels.finish().unwrap());
    add(b"IEND", b"");
    png
}

fn peak_memory() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmHWM")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() >> 10
}

#[test]
fn compressed_metadata_of_images_is_limited() {
    let mut profile = ZlibEncoder::new(vec![], Compression::best());
    let block = vec![0; 1 << 20];
    for _ in 0..2000 {
        profile.write_all(&block).unwrap();
    }
    let png = png(&profile.finish().unwrap());
    let before = peak_memory();
    let size = Dimension { width: 2, height: 1 };
    // whether the image is refused or not does not matter
    assert!(get_dimension(&png).is_none_or(|d| d == size));
    let _ = decode_to_luminance(&png);
    let _ = resize_image(png, ImageType::Jpeg, 1);
    // other tests use memory too
    assert!(peak_memory() - before < 1500);
}

#[test]
fn documents_with_too_many_elements_are_cut() {
    for (repeated, count) in [("<a/>", 2_000_001), ("<a b c d>", 500_001), ("<", 1)] {
        let xml = format!("<r>{}<end/>", repeated.repeat(2_500_000));
        let document = Document::parse(&xml, Syntax::Xml);
        assert!(document.elements().count() <= count, "{repeated}");
        assert!(!document.elements().any(|e| e.is("end")), "{repeated}");
    }
}

/// Two empty files in a solid RAR 5 archive.
fn solid_rar(window_bits: u64, size: u64) -> NamedTempFile {
    fn number(mut value: u64) -> Vec<u8> {
        let mut bytes = vec![];
        while value > 0x7f {
            bytes.push(value as u8 | 0x80);
            value >>= 7;
        }
        bytes.push(value as u8);
        bytes
    }
    let mut rar = b"Rar!\x1a\x07\x01\x00".to_vec();
    let mut add = |fields: &[u64], name: &[u8]| {
        let mut header: Vec<u8> = fields.iter().flat_map(|f| number(*f)).collect();
        header.extend(name);
        let header = [number(header.len() as u64), header].concat();
        rar.extend(crc32(&header).to_le_bytes());
        rar.extend(header);
    };
    add(&[1, 0, 4], b"");
    for (is_solid, name) in [(0, b"a"), (1, b"b")] {
        // the default method
        let compression = is_solid << 6 | 3 << 7 | window_bits << 10;
        add(&[2, 2, 0, 0, size, 0, compression, 1, 1], name);
    }
    add(&[5, 0, 0], b"");
    save(&rar)
}

#[test]
fn huge_dictionaries_of_solid_archives_are_errors() {
    let error = |file: &NamedTempFile| {
        let read = Rar.get_entry_stream(file.path(), "b", MAX_PAGE_SIZE);
        read.is_err_and(|e| e.to_string().contains("dictionary"))
    };
    // 4 GB, and 2 files of 1 GB
    assert!(error(&solid_rar(15, 1 << 30)));
    assert!(Rar.get_entries(solid_rar(15, 1 << 30).path(), true).is_err());
    // a big dictionary is not used by small files
    assert!(!error(&solid_rar(15, 1 << 20)));
    // 32 MB
    assert!(!error(&solid_rar(8, 1 << 30)));
}
