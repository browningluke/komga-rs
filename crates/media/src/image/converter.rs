//! Ports `ImageConverter.kt`.
use super::analyzer::dimension;
use super::decoder::{decode, flatten};
use super::jpeg::{self, JpegInfo};
use super::{Error, ImageType};
use crate::hash::compute_hash;
use crate::mediacontainer::content_detector::detect_media_type;
use fast_image_resize::{FilterType, ResizeAlg, ResizeOptions, Resizer};
use image::{DynamicImage, ImageFormat, Rgb};
use komga_core::Result;
use std::io::Cursor;

const READ_MEDIA_TYPES: &[&str] = &[
    "image/jpeg",
    "image/png",
    "image/x-png",
    "image/gif",
    "image/webp",
    "image/bmp",
    "image/x-bmp",
    "image/x-windows-bmp",
    "image/tiff",
    "image/x-tiff",
    "image/jxl",
    "image/avif",
    "image/heif",
    "image/heic",
    "image/heif-sequence",
    "image/heic-sequence",
    "image/x-portable-anymap",
    "image/x-portable-bitmap",
    "image/x-portable-graymap",
    "image/x-portable-pixmap",
];

/// All readable types can be converted to both [`ImageType`]s.
pub fn can_convert_media_type(from: &str) -> bool {
    READ_MEDIA_TYPES.contains(&from)
}

/// Transparent areas become white in JPEG. The EXIF orientation is ignored.
pub fn convert_image(data: &[u8], format: ImageType) -> Result<Vec<u8>> {
    let image = decode(data, None).map_err(to_error)?;
    encode(image, format).map_err(to_error)
}

fn encode(image: DynamicImage, format: ImageType) -> Result<Vec<u8>, Error> {
    match format {
        ImageType::Jpeg => jpeg::encode(&flatten(image, Rgb([255; 3]))),
        ImageType::Png => {
            let mut png = vec![];
            image.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)?;
            Ok(png)
        }
    }
}

/// Makes the longest edge at most `size`, and never enlarges. Returns the same bytes if there is nothing to do.
pub fn resize_image(data: Vec<u8>, format: ImageType, size: u32) -> Result<Vec<u8>> {
    match resize(&data, format, size).map_err(to_error)? {
        Some(image) => encode(image, format).map_err(to_error),
        None => Ok(data),
    }
}

pub(super) fn resize_to_image(data: &[u8], format: ImageType, size: u32) -> Result<DynamicImage> {
    match resize(data, format, size).map_err(to_error)? {
        Some(image) => Ok(image),
        None => decode(data, None).map_err(to_error),
    }
}

/// None if the image is already small enough, and in the right format.
fn resize(data: &[u8], format: ImageType, size: u32) -> Result<Option<DynamicImage>, Error> {
    let (width, height) = dimension(data)?;
    let longest = width.max(height);
    let media_type = detect_media_type(data);
    if media_type == format.media_type() && longest <= size {
        return Ok(None);
    }
    let size = longest.min(size).max(1);
    // twice the size keeps enough detail for the filter
    let mut image = decode(data, Some(size.saturating_mul(2)))?;
    if format == ImageType::Jpeg {
        // Komga draws thumbnails on black, unlike converted images
        image = flatten(image, Rgb([0; 3]));
    }
    // JPEG can already be reduced, use the original size for the proportions
    let (width, height) = fit(width, height, size);
    if (image.width(), image.height()) != (width, height) {
        let mut resized = DynamicImage::new(width, height, image.color());
        let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::CatmullRom));
        Resizer::new().resize(&image, &mut resized, &options)?;
        image = resized;
    }
    if media_type == ImageType::Jpeg.media_type() {
        image = apply_orientation(image, JpegInfo::parse(data)?.orientation);
    }
    Ok(Some(image))
}

/// Largest size with the same proportions inside of a square.
fn fit(width: u32, height: u32, size: u32) -> (u32, u32) {
    let ratio = f64::from(width) / f64::from(height);
    let edge = |value: f64| (value.round() as u32).max(1);
    if ratio > 1.0 {
        (size, edge(f64::from(size) / ratio))
    } else {
        (edge(f64::from(size) * ratio), size)
    }
}

fn apply_orientation(image: DynamicImage, orientation: u8) -> DynamicImage {
    match orientation {
        2 => image.fliph(),
        3 => image.rotate180(),
        4 => image.flipv(),
        5 => image.rotate90().fliph(),
        6 => image.rotate90(),
        7 => image.rotate270().fliph(),
        8 => image.rotate270(),
        _ => image,
    }
}

/// Hash of a JPEG which doesn't depend on its metadata: the image is decoded and encoded again before.
/// Gives the same hash as Komga, see `BookAnalyzer.hashPage`.
pub fn hash_jpeg_without_metadata(data: &[u8]) -> Result<String> {
    let image = jpeg::decode(data, None).map_err(to_error)?;
    Ok(compute_hash(&jpeg::encode(&image).map_err(to_error)?))
}

pub(super) fn to_error(e: Error) -> komga_core::Error {
    komga_core::Error::Internal(e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_keep_proportions() {
        assert_eq!(fit(300, 200, 100), (100, 67));
        assert_eq!(fit(151, 97, 100), (100, 64));
        assert_eq!(fit(1000, 37, 300), (300, 11));
        assert_eq!(fit(3, 1500, 100), (1, 100));
        assert_eq!(fit(1000, 1200, 100), (83, 100));
    }
}
