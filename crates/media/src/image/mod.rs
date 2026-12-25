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

/// Colour profiles and texts can be compressed inside of an image.
const MAX_METADATA_SIZE: u64 = 64 << 20;

pub(crate) fn encode_rgb_as_jpeg(width: u32, height: u32, pixels: Vec<u8>) -> komga_core::Result<Vec<u8>> {
    let image = ::image::RgbImage::from_raw(width, height, pixels);
    let image = image.ok_or_else(|| komga_core::Error::Internal("unexpected size".to_owned()))?;
    jpeg::encode(&image.into()).map_err(converter::to_error)
}

/// Width, height, and brightness of the pixels, computed like `RGBLuminanceSource` in ZXing. Transparency is ignored.
pub fn decode_to_luminance(data: &[u8]) -> komga_core::Result<(u32, u32, Vec<u8>)> {
    let image = decoder::decode(data, None).map_err(converter::to_error)?;
    let (width, height) = (image.width(), image.height());
    let pixels = if image.color().has_color() {
        rgb_to_luminance(&image.into_rgb8().into_raw())
    } else {
        // Java takes gray images for linear ones, and makes them brighter when they are converted
        let mut pixels = image.into_luma8().into_raw();
        let srgb: [u8; 256] = std::array::from_fn(|gray| {
            let gray = gray as f32 / 255.0;
            let value = if gray <= 0.0031308 {
                gray * 12.92
            } else {
                1.055 * gray.powf(1.0 / 2.4) - 0.055
            };
            (value * 255.0).round() as u8
        });
        pixels.iter_mut().for_each(|p| *p = srgb[usize::from(*p)]);
        pixels
    };
    Ok((width, height, pixels))
}

pub fn rgb_to_luminance(pixels: &[u8]) -> Vec<u8> {
    let luminance = |[r, g, b]: &[u8; 3]| ((u16::from(*r) + 2 * u16::from(*g) + u16::from(*b)) / 4) as u8;
    pixels.as_chunks().0.iter().map(luminance).collect()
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
