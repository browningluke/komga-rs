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
const MAX_PIXELS: u64 = 200_000_000;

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

#[cfg(test)]
mod tests;
