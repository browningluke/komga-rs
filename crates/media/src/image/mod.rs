//! Ports `infrastructure/image`.
pub mod analyzer;
mod color;
pub mod converter;
mod decoder;
mod jpeg;
mod jxl;
pub mod mosaic;

/// Ports `ImageType.kt`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageType {
    Png,
    Jpeg,
}

impl ImageType {
    pub fn media_type(self) -> &'static str {
        match self {
            ImageType::Png => "image/png",
            ImageType::Jpeg => "image/jpeg",
        }
    }
}

/// Bigger images are refused. Enough for a scan of 14000 x 14000 pixels, which needs 600 MB.
pub(crate) const MAX_PIXELS: u64 = 200_000_000;

pub(crate) fn encode_rgb_as_jpeg(width: u32, height: u32, pixels: Vec<u8>) -> komga_core::Result<Vec<u8>> {
    let image = ::image::RgbImage::from_raw(width, height, pixels);
    let image = image.ok_or_else(|| komga_core::Error::Internal("unexpected size".to_owned()))?;
    jpeg::encode(&image.into()).map_err(converter::to_error)
}

/// Width, height, and pixels as `0xRRGGBB`, without transparency.
pub fn decode_to_rgb(data: &[u8]) -> komga_core::Result<(usize, usize, Vec<u32>)> {
    let image = decoder::decode(data, None).map_err(converter::to_error)?.into_rgb8();
    let pixels = image.pixels().map(|p| u32::from_be_bytes([0, p[0], p[1], p[2]]));
    Ok((image.width() as usize, image.height() as usize, pixels.collect()))
}

type Error = Box<dyn std::error::Error + Send + Sync>;

fn check_size(width: u64, height: u64) -> Result<(), Error> {
    if width == 0 || height == 0 {
        return Err("image is empty".into());
    }
    if width.saturating_mul(height) > MAX_PIXELS {
        return Err(format!("image is too big: {width} x {height}").into());
    }
    Ok(())
}
