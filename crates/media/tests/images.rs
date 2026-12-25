//! Expected hashes come from Komga converting the same files.
use komga_core::model::Dimension;
use komga_media::hash::compute_hash;
use komga_media::image::ImageType::{Jpeg, Png};
use komga_media::image::analyzer::get_dimension;
use komga_media::image::converter::{can_convert_media_type, convert_image, hash_jpeg_without_metadata, resize_image};
use komga_media::image::mosaic::create_mosaic;
use komga_media::mediacontainer::content_detector::detect_media_type;
use std::path::Path;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/images")
            .join(name),
    )
    .unwrap()
}

fn size(image: &[u8]) -> Option<(i32, i32)> {
    get_dimension(image).map(|Dimension { width, height }| (width, height))
}

#[test]
fn formats() {
    for (name, media_type, dimension) in [
        ("rgb420.jpg", "image/jpeg", (300, 200)),
        ("cmyk.jpg", "image/jpeg", (300, 200)),
        // the orientation is ignored for JPEG, but is part of the format for HEIC
        ("exif6.jpg", "image/jpeg", (300, 200)),
        ("exif6.heic", "image/heic", (200, 300)),
        ("alpha.png", "image/png", (300, 200)),
        ("anim.gif", "image/gif", (300, 200)),
        // smaller than the canvas
        ("offset.gif", "image/gif", (70, 60)),
        ("lossy.webp", "image/webp", (300, 200)),
        ("anim.webp", "image/webp", (300, 200)),
        ("palette.bmp", "image/bmp", (300, 200)),
        ("tiff_lzw.tif", "image/tiff", (300, 200)),
        ("lossy.jxl", "image/jxl", (300, 200)),
        ("still.avif", "image/avif", (300, 200)),
        ("photo.ppm", "image/x-portable-pixmap", (300, 200)),
    ] {
        let image = fixture(name);
        assert_eq!(detect_media_type(&image), media_type, "{name}");
        assert!(can_convert_media_type(media_type), "{name}");
        assert_eq!(size(&image), Some(dimension), "{name}");
        for format in [Jpeg, Png] {
            let converted = convert_image(&image, format).unwrap();
            assert_eq!(size(&converted), Some(dimension), "{name}");
            assert_eq!(detect_media_type(&converted), format.media_type());
        }
    }
    assert!(!can_convert_media_type("application/pdf"));
}

#[test]
fn conversion_gives_the_same_bytes() {
    for (name, hash) in [
        ("rgb420.jpg", "b5e9c93a6466bac1eb18e49208605684"),
        ("exif6.jpg", "b5e9c93a6466bac1eb18e49208605684"),
        ("cmyk.jpg", "a63c0b432f69ccf31f13262440713b0f"),
        ("gray.jpg", "97ede7c8345b8f1a87049679cb58e94b"),
        ("progressive.jpg", "27bca59923446038d2b097a5a19aaa6e"),
        ("trunc.jpg", "769cf502bfcba460495507f674ce639b"),
        ("alpha.png", "4146fa3f1cfe4638711aecc14e5daedc"),
        ("alpha.webp", "a083652529d37389689ddc3b4cf5c0a0"),
        ("lossy.webp", "6171d105b9ba42f1276b5943afe09411"),
        ("anim.webp", "45d74724efce4e49a7302c95b0ff1dd0"),
        ("offset.gif", "4d0caad42b6c3e6a4bac83e220ab1666"),
        ("tiff_lzw.tif", "2cb83afecfc225a2aeb270ab65dd8541"),
        ("palette.bmp", "edf792ac69241d590e06f0253a1a76d6"),
    ] {
        assert_eq!(
            compute_hash(&convert_image(&fixture(name), Jpeg).unwrap()),
            hash,
            "{name}"
        );
    }
}

#[test]
fn page_hashes_ignore_metadata() {
    let hash = "b5e9c93a6466bac1eb18e49208605684";
    assert_eq!(hash_jpeg_without_metadata(&fixture("rgb420.jpg")).unwrap(), hash);
    assert_eq!(hash_jpeg_without_metadata(&fixture("exif6.jpg")).unwrap(), hash);
    assert!(hash_jpeg_without_metadata(&fixture("garbage.jpg")).is_err());
}

#[test]
fn given_2_exact_pages_when_hashing_then_hashes_are_the_same() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/hashpage");
    let mut count = 0;
    for dir in std::fs::read_dir(root).unwrap() {
        let dir = dir.unwrap().path();
        let is_jpeg = dir.extension().unwrap() == "jpeg";
        let hashes: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|file| std::fs::read(file.unwrap().path()).unwrap())
            .map(|b| {
                if is_jpeg {
                    hash_jpeg_without_metadata(&b).unwrap()
                } else {
                    compute_hash(&b)
                }
            })
            .collect();
        assert_eq!(hashes.len(), 2);
        assert_eq!(hashes[0], hashes[1], "{}", dir.display());
        count += 1;
    }
    assert_eq!(count, 9);
}

#[test]
fn resizing_never_enlarges() {
    let sizes = |name: &str| [100, 300, 2000].map(|s| size(&resize_image(fixture(name), Jpeg, s).unwrap()).unwrap());
    assert_eq!(sizes("alpha.png"), [(100, 67), (300, 200), (300, 200)]);
    assert_eq!(sizes("offset.gif"), [(70, 60); 3]);

    // small enough and already in the right format
    let jpeg = fixture("rgb420.jpg");
    assert_eq!(resize_image(jpeg.clone(), Jpeg, 300).unwrap(), jpeg);
    assert_ne!(resize_image(jpeg.clone(), Png, 300).unwrap(), jpeg);
    assert_ne!(resize_image(jpeg.clone(), Jpeg, 299).unwrap(), jpeg);
}

#[test]
fn resizing_applies_the_exif_orientation() {
    let resized = resize_image(fixture("exif6.jpg"), Jpeg, 100).unwrap();
    assert_eq!(size(&resized), Some((67, 100)));
    // the red channel grows from left to right, so from top to bottom once rotated
    let image = image::load_from_memory(&resized).unwrap().to_rgb8();
    assert!(image.get_pixel(33, 97)[0] > 200 && image.get_pixel(33, 2)[0] < 60);
    // not applied when nothing is resized
    assert_eq!(
        size(&resize_image(fixture("exif6.jpg"), Jpeg, 300).unwrap()),
        Some((300, 200))
    );
}

/// The meaning of the 8 values of EXIF: where each pixel of the file is shown.
#[test]
fn resizing_applies_all_orientations() {
    let jpeg = fixture("exif6.jpg");
    // the tag, its type, the number of values, and the value
    let entry = [0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6];
    let at = jpeg.windows(entry.len()).position(|w| w == entry).unwrap() + entry.len() - 1;
    let resized = |orientation: u8| {
        let mut jpeg = jpeg.clone();
        jpeg[at] = orientation;
        // PNG, so that pixels stay the same
        let png = resize_image(jpeg, Png, 30).unwrap();
        image::load_from_memory(&png).unwrap().to_rgb8()
    };
    let stored = resized(1);
    let (w, h) = stored.dimensions();
    for orientation in 1..=8 {
        let shown = resized(orientation);
        assert_eq!(shown.dimensions(), if orientation < 5 { (w, h) } else { (h, w) });
        for (x, y, pixel) in stored.enumerate_pixels() {
            let (right, bottom) = (w - 1 - x, h - 1 - y);
            let (x, y) = match orientation {
                1 => (x, y),
                2 => (right, y),
                3 => (right, bottom),
                4 => (x, bottom),
                5 => (y, x),
                6 => (bottom, x),
                7 => (bottom, right),
                _ => (y, right),
            };
            assert_eq!(shown.get_pixel(x, y), pixel, "orientation {orientation}");
        }
    }
    // otherwise some of these would look the same
    let corners = [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)].map(|(x, y)| stored.get_pixel(x, y).0);
    assert!((1..4).all(|i| !corners[..i].contains(&corners[i])), "{corners:?}");
}

#[test]
fn transparency_is_white_when_converted_and_black_in_thumbnails() {
    let corner = |jpeg: &[u8]| image::load_from_memory(jpeg).unwrap().to_rgb8().get_pixel(0, 0).0;
    assert!(
        corner(&convert_image(&fixture("alpha.png"), Jpeg).unwrap())
            .iter()
            .all(|c| *c > 240)
    );
    assert!(
        corner(&resize_image(fixture("alpha.png"), Jpeg, 100).unwrap())
            .iter()
            .all(|c| *c < 15)
    );
}

#[test]
fn mosaic_has_the_proportions_of_a_cover() {
    let images: Vec<_> = ["rgb420.jpg", "alpha.png", "lossy.webp", "gray.jpg", "cmyk.jpg"]
        .map(fixture)
        .into();
    for count in 0..=5 {
        let mosaic = create_mosaic(&images[..count], 300).unwrap();
        assert_eq!(size(&mosaic), Some((212, 300)));
    }
    assert!(create_mosaic(&[fixture("garbage.jpg")], 300).is_err());
}

#[test]
fn damaged_images_are_errors() {
    assert_eq!(get_dimension(&fixture("garbage.jpg")), None);
    assert_eq!(get_dimension(b""), None);
    assert!(convert_image(b"text", Jpeg).is_err());
    assert!(resize_image(b"text".to_vec(), Jpeg, 100).is_err());
    for entry in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/images")).unwrap() {
        let image = std::fs::read(entry.unwrap().path()).unwrap();
        for len in (0..image.len()).step_by(image.len() / 40 + 1) {
            let _ = get_dimension(&image[..len]);
            let _ = resize_image(image[..len].to_vec(), Jpeg, 50);
        }
    }
}

#[test]
fn huge_images_are_refused() {
    // a PNG header which declares 100000 x 100000 pixels
    let mut png = fixture("alpha.png");
    png[16..24].copy_from_slice(&[0, 1, 0x86, 0xa0, 0, 1, 0x86, 0xa0]);
    let mut crc = flate2::Crc::new();
    crc.update(&png[12..29]);
    png[29..33].copy_from_slice(&crc.sum().to_be_bytes());
    assert_eq!(size(&png), Some((100_000, 100_000)));
    assert!(convert_image(&png, Jpeg).unwrap_err().to_string().contains("too big"));
}
