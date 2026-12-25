//! JPEG with libjpeg-turbo. Its output is identical to the library included in Java, with the same settings.
use super::{Error, check_size, color};
use image::{DynamicImage, GrayImage, RgbImage};
use turbojpeg::{Colorspace, Compressor, Decompressor, Image, PixelFormat, Subsamp};

/// Default of Java.
const QUALITY: i32 = 75;

/// What the headers say.
#[derive(Default)]
pub struct JpegInfo {
    pub width: u32,
    pub height: u32,
    /// From EXIF, 1 to 8.
    pub orientation: u8,
    icc_profile: Vec<u8>,
    has_adobe_marker: bool,
}

impl JpegInfo {
    pub fn parse(data: &[u8]) -> Result<Self, Error> {
        let mut info = JpegInfo {
            orientation: 1,
            ..Default::default()
        };
        let mut icc_chunks = vec![];
        let mut rest = data.get(2..).ok_or("not a JPEG")?;
        loop {
            // skip to the next marker, tolerating garbage
            let start = rest
                .windows(2)
                .position(|w| w[0] == 0xff && !matches!(w[1], 0 | 0xff))
                .ok_or("no size found")?;
            let marker = rest[start + 1];
            rest = &rest[start + 2..];
            if matches!(marker, 0x01 | 0xd0..=0xd8) {
                continue;
            }
            if matches!(marker, 0xd9 | 0xda) {
                break;
            }
            let (len, _) = rest.split_first_chunk::<2>().ok_or("truncated")?;
            let len = usize::from(u16::from_be_bytes(*len));
            let segment = rest.get(2..len.max(2)).ok_or("truncated");
            match (marker, segment) {
                // all kinds of frames; the other values in this range are tables
                (0xc0..=0xcf, Ok([_, h1, h2, w1, w2, ..])) if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                    info.height = u16::from_be_bytes([*h1, *h2]).into();
                    info.width = u16::from_be_bytes([*w1, *w2]).into();
                }
                (0xe1, Ok(segment)) => {
                    if let Some(orientation) = segment.strip_prefix(b"Exif\0\0").and_then(exif_orientation) {
                        info.orientation = orientation;
                    }
                }
                (0xe2, Ok(segment)) => {
                    if let Some([index, _, chunk @ ..]) = segment.strip_prefix(b"ICC_PROFILE\0") {
                        icc_chunks.push((*index, chunk));
                    }
                }
                (0xee, Ok(segment)) => info.has_adobe_marker |= segment.starts_with(b"Adobe"),
                (_, Ok(_)) => {}
                (_, Err(_)) if info.width > 0 => break,
                (_, Err(e)) => return Err(e.into()),
            }
            rest = &rest[len.max(2)..];
        }
        if info.width == 0 || info.height == 0 {
            return Err("no size found".into());
        }
        icc_chunks.sort_by_key(|(index, _)| *index);
        info.icc_profile = icc_chunks.into_iter().flat_map(|(_, chunk)| chunk.to_vec()).collect();
        Ok(info)
    }
}

/// Finds tag 0x0112 of the first directory.
fn exif_orientation(tiff: &[u8]) -> Option<u8> {
    let is_little_endian = tiff.starts_with(b"II");
    let u16_at = |at: usize| {
        let bytes = *tiff.get(at..)?.first_chunk::<2>()?;
        Some(if is_little_endian {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let offset = *tiff.get(4..)?.first_chunk::<4>()?;
    let offset = if is_little_endian {
        u32::from_le_bytes(offset)
    } else {
        u32::from_be_bytes(offset)
    } as usize;
    let count = usize::from(u16_at(offset)?);
    let entry = (0..count)
        .map(|i| offset + 2 + i * 12)
        .find(|at| u16_at(*at) == Some(0x0112))?;
    u16_at(entry + 8)?.try_into().ok().filter(|o| (1..=8).contains(o))
}

/// `min_edge` allows a smaller result, as long as its longest edge is not below. This is a lot faster and lighter.
/// Truncated images are accepted.
pub fn decode(data: &[u8], min_edge: Option<u32>) -> Result<DynamicImage, Error> {
    let info = JpegInfo::parse(data)?;
    let mut decompressor = Decompressor::new()?;
    decompressor.set_accept_warnings(true);
    // damaged progressive files can have thousands of scans which each take as long as the whole image
    decompressor.set_scan_limit(500)?;
    let mut header = decompressor.read_header(data)?;
    check_size(header.width as u64, header.height as u64)?;
    if let Some(min_edge) = min_edge {
        let longest = header.width.max(header.height);
        let factors = Decompressor::supported_scaling_factors();
        let factor = factors
            .into_iter()
            .filter(|f| f.num() == 1 && f.scale(longest) >= min_edge as usize)
            .max_by_key(|f| f.denom());
        if let Some(factor) = factor {
            decompressor.set_scaling_factor(factor)?;
            header = header.scaled(factor);
        }
    }

    let format = match header.colorspace {
        Colorspace::Gray => PixelFormat::GRAY,
        Colorspace::CMYK | Colorspace::YCCK => PixelFormat::CMYK,
        _ => PixelFormat::RGB,
    };
    let (width, height) = (header.width, header.height);
    let pitch = width * format.size();
    let mut pixels = vec![0; pitch * height];
    decompressor.decompress(
        data,
        Image {
            pixels: &mut pixels[..],
            width,
            pitch,
            height,
            format,
        },
    )?;

    let (width, height) = (width as u32, height as u32);
    let image = match format {
        PixelFormat::GRAY => GrayImage::from_raw(width, height, pixels).map(DynamicImage::from),
        PixelFormat::CMYK => {
            // Adobe stores them inverted
            if !info.has_adobe_marker {
                pixels.iter_mut().for_each(|v| *v = !*v);
            }
            let rgb = color::inverted_cmyk_to_rgb(pixels, &info.icc_profile);
            RgbImage::from_raw(width, height, rgb).map(DynamicImage::from)
        }
        _ => {
            color::to_srgb(&mut pixels, 3, &info.icc_profile);
            RgbImage::from_raw(width, height, pixels).map(DynamicImage::from)
        }
    };
    image.ok_or_else(|| "unexpected size".into())
}

/// Same bytes as Java for the same pixels: page hashes depend on it.
pub fn encode(image: &DynamicImage) -> Result<Vec<u8>, Error> {
    let converted;
    let (pixels, format) = match image {
        DynamicImage::ImageLuma8(gray) => (gray.as_raw(), PixelFormat::GRAY),
        DynamicImage::ImageRgb8(rgb) => (rgb.as_raw(), PixelFormat::RGB),
        _ => {
            converted = image.to_rgb8();
            (converted.as_raw(), PixelFormat::RGB)
        }
    };
    let (width, height) = (image.width() as usize, image.height() as usize);
    let mut compressor = Compressor::new()?;
    compressor.set_quality(QUALITY)?;
    compressor.set_subsamp(if format == PixelFormat::GRAY {
        Subsamp::Gray
    } else {
        Subsamp::Sub2x2
    })?;
    let pitch = width * format.size();
    let mut jpeg = compressor.compress_to_vec(Image {
        pixels: &pixels[..],
        width,
        pitch,
        height,
        format,
    })?;
    // Java declares JFIF 1.02, libjpeg 1.01
    if jpeg.get(6..13) == Some(b"JFIF\0\x01\x01") {
        jpeg[12] = 2;
    }
    Ok(jpeg)
}
