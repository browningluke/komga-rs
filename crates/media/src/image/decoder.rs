//! Decodes the first frame of all supported formats, with 8 bits per channel.
use super::analyzer::{Format, dimension};
use super::{Error, MAX_METADATA_SIZE, check_size, jpeg, jxl};
use image::{DynamicImage, ImageFormat, ImageReader, Limits, Rgb, RgbImage, RgbaImage};
use libheif_rs::{ColorSpace, HeifContext, LibHeif, RgbChroma};
use std::io::Cursor;

/// See [`jpeg::decode`] for `min_edge`.
pub fn decode(data: &[u8], min_edge: Option<u32>) -> Result<DynamicImage, Error> {
    let format = Format::detect(data)?;
    let (width, height) = dimension(data)?;
    check_size(width.into(), height.into())?;
    // up to 4 channels of 16 bits, twice, and what is next to the pixels
    let mut limits = Limits::no_limits();
    limits.max_alloc = Some(u64::from(width) * u64::from(height) * 16 + MAX_METADATA_SIZE);
    match format {
        Format::Jpeg => jpeg::decode(data, min_edge),
        Format::Jxl => jxl::decode(data),
        Format::Heif => decode_heif(data),
        Format::Other(ImageFormat::Gif) => decode_gif(data),
        Format::Other(ImageFormat::WebP) => match webp::Decoder::new(data).decode() {
            Some(webp) => copy_webp(&webp),
            // animations are not supported by the simple decoder of libwebp
            None => decode_other(data, ImageFormat::WebP, limits),
        },
        Format::Other(format) => decode_other(data, format, limits),
    }
}

fn copy_webp(webp: &webp::WebPImage) -> Result<DynamicImage, Error> {
    let (width, height, pixels) = (webp.width(), webp.height(), webp.to_vec());
    let image = if webp.is_alpha() {
        RgbaImage::from_raw(width, height, pixels).map(DynamicImage::from)
    } else {
        RgbImage::from_raw(width, height, pixels).map(DynamicImage::from)
    };
    image.ok_or_else(|| "unexpected size".into())
}

fn decode_other(data: &[u8], format: ImageFormat, limits: Limits) -> Result<DynamicImage, Error> {
    let mut reader = ImageReader::with_format(Cursor::new(data), format);
    reader.limits(limits);
    let image = reader.decode()?;
    Ok(match image {
        // Java ignores the fourth channel of BMP
        DynamicImage::ImageRgba8(_) if format == ImageFormat::Bmp => image.to_rgb8().into(),
        DynamicImage::ImageLuma8(_)
        | DynamicImage::ImageLumaA8(_)
        | DynamicImage::ImageRgb8(_)
        | DynamicImage::ImageRgba8(_) => image,
        _ if image.color().has_alpha() => image.to_rgba8().into(),
        _ if image.color().has_color() => image.to_rgb8().into(),
        _ => image.to_luma8().into(),
    })
}

fn decode_heif(data: &[u8]) -> Result<DynamicImage, Error> {
    let context = HeifContext::read_from_bytes(data)?;
    let handle = context.primary_image_handle()?;
    let channels = if handle.has_alpha_channel() { 4 } else { 3 };
    let chroma = if channels == 4 { RgbChroma::Rgba } else { RgbChroma::Rgb };
    let image = LibHeif::new_checked()?.decode(&handle, ColorSpace::Rgb(chroma), None)?;
    let planes = image.planes();
    let plane = planes.interleaved.ok_or("no pixels")?;
    let row_len = plane.width as usize * channels;
    let mut pixels = Vec::with_capacity(row_len * plane.height as usize);
    for row in plane.data.chunks(plane.stride).take(plane.height as usize) {
        pixels.extend_from_slice(row.get(..row_len).ok_or("unexpected size")?);
    }
    let image = if channels == 4 {
        RgbaImage::from_raw(plane.width, plane.height, pixels).map(DynamicImage::from)
    } else {
        RgbImage::from_raw(plane.width, plane.height, pixels).map(DynamicImage::from)
    };
    image.ok_or_else(|| "unexpected size".into())
}

/// Only the area covered by the first frame, like Java.
fn decode_gif(data: &[u8]) -> Result<DynamicImage, Error> {
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    options.set_memory_limit(gif::MemoryLimit::Unlimited);
    let mut decoder = options.read_info(data)?;
    let frame = decoder.read_next_frame()?.ok_or("no frame")?;
    let (width, height) = (frame.width.into(), frame.height.into());
    let image = RgbaImage::from_raw(width, height, frame.buffer.to_vec()).ok_or("unexpected size")?;
    if image.pixels().all(|p| p[3] == 255) {
        return Ok(DynamicImage::from(image).to_rgb8().into());
    }
    Ok(image.into())
}

/// Removes the alpha channel by drawing on a background.
pub fn flatten(image: DynamicImage, background: Rgb<u8>) -> DynamicImage {
    if !image.color().has_alpha() {
        return image;
    }
    let rgba = image.into_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let blend = |front: u8, back: u8| {
            let sum = u32::from(front) * u32::from(a) + u32::from(back) * (255 - u32::from(a));
            ((sum + 127) / 255) as u8
        };
        Rgb([
            blend(r, background[0]),
            blend(g, background[1]),
            blend(b, background[2]),
        ])
    })
    .into()
}
