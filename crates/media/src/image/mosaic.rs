//! Ports `MosaicGenerator.kt`.
use super::ImageType;
use super::converter::{resize_to_image, to_error};
use super::decoder::flatten;
use super::jpeg;
use image::imageops::replace;
use image::{Rgb, RgbImage};
use komga_core::Result;

const RATIO: f64 = 0.7066666667;

/// Poster made of up to 4 images. `height` is the longest edge from the thumbnail size setting.
pub fn create_mosaic(images: &[Vec<u8>], height: u32) -> Result<Vec<u8>> {
    let width = (f64::from(height) * RATIO).round() as u32;
    let mut mosaic = RgbImage::new(width, height);
    let positions = [(0, 0), (width / 2, 0), (0, height / 2), (width / 2, height / 2)];
    for (image, (x, y)) in images.iter().zip(positions) {
        let thumbnail = resize_to_image(image, ImageType::Jpeg, height / 2)?;
        replace(
            &mut mosaic,
            &flatten(thumbnail, Rgb([0; 3])).to_rgb8(),
            x.into(),
            y.into(),
        );
    }
    jpeg::encode(&mosaic.into()).map_err(to_error)
}
