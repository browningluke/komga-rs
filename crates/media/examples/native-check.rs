//! Reads one file with each native library, to check that a release image has all of them, and that they work on its
//! platform. Used by `scripts/smoke-test`, and not part of the release.
//!
//! `native-check <directory>`, which has the fixtures of this crate in `media`, and the ones of Komga in `upstream`.
use komga_core::model::Dimension;
use komga_media::hash::compute_hash;
use komga_media::image::ImageType::Jpeg;
use komga_media::image::analyzer::get_dimension;
use komga_media::image::converter::{convert_image, resize_image};
use komga_media::mediacontainer::divina::DivinaExtractor::{self, Rar, Zip};
use komga_media::mediacontainer::pdf_extractor;
use komga_media::zip_file::MAX_FILE_SIZE;
use std::error::Error;
use std::path::Path;

/// The name, the hash of the JPEG file if it is the same as the one of Komga, and the size.
const IMAGES: [(&str, Option<&str>, (i32, i32)); 5] = [
    ("lossy.jxl", None, (300, 200)),
    ("exif6.heic", None, (200, 300)),
    ("still.avif", None, (300, 200)),
    ("lossy.webp", Some("6171d105b9ba42f1276b5943afe09411"), (300, 200)),
    ("rgb420.jpg", Some("b5e9c93a6466bac1eb18e49208605684"), (300, 200)),
];

const ARCHIVES: [(DivinaExtractor, &str); 5] = [
    (Rar, "rar4.rar"),
    (Rar, "rar5.rar"),
    (Rar, "rar5-solid.rar"),
    (Zip, "zip.zip"),
    (Zip, "zip-bzip2.zip"),
];

fn check_image(name: &str, data: Vec<u8>, hash: Option<&str>, size: (i32, i32)) -> Result<(), Box<dyn Error>> {
    let jpeg = convert_image(&data, Jpeg)?;
    let Some(Dimension { width, height }) = get_dimension(&jpeg) else {
        return Err(format!("{name}: not converted to JPEG").into());
    };
    if (width, height) != size {
        return Err(format!("{name}: the size is {width} x {height}").into());
    }
    if let Some(expected) = hash {
        let actual = compute_hash(&jpeg);
        if actual != expected {
            return Err(format!("{name}: the hash is {actual} instead of {expected}").into());
        }
    }
    resize_image(data, Jpeg, 100)?;
    println!("{name}: ok");
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    let directory = std::env::args().nth(1).ok_or("usage: native-check <directory>")?;
    let directory = Path::new(&directory);
    for (name, hash, size) in IMAGES {
        let data = std::fs::read(directory.join("media/images").join(name))?;
        check_image(name, data, hash, size).map_err(|e| format!("{name}: {e}"))?;
    }
    for (extractor, name) in ARCHIVES {
        let path = directory.join("upstream/archives").join(name);
        let entries = extractor.get_entries(&path, true)?;
        let entry = entries.iter().find(|e| e.dimension.is_some());
        let entry = entry.ok_or_else(|| format!("{name}: no images"))?;
        let bytes = extractor.get_entry_stream(&path, &entry.name, MAX_FILE_SIZE)?;
        if get_dimension(&bytes) != entry.dimension {
            return Err(format!("{name}: {} is not the same", entry.name).into());
        }
        println!("{name}: ok");
    }
    let page = pdf_extractor::get_page_content_as_image(&directory.join("upstream/pdf/komga.pdf"), 1)?;
    let size = get_dimension(&page.bytes).ok_or("komga.pdf: not rendered")?;
    println!("komga.pdf: ok, {} x {}", size.width, size.height);
    Ok(())
}
