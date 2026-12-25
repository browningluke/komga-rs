//! Ports `ImageAnalyzer.kt`.
use super::{Error, MAX_METADATA_SIZE, jpeg, jxl};
use image::{ImageFormat, ImageReader, Limits};
use komga_core::model::Dimension;
use libheif_rs::HeifContext;
use std::io::Cursor;

/// Size of the image, or of its first frame, without decoding it. The start of the file is enough for most formats.
/// The EXIF orientation is ignored.
pub fn get_dimension(data: &[u8]) -> Option<Dimension> {
    match dimension(data) {
        Ok((width, height)) => Some(Dimension {
            width: width.try_into().ok()?,
            height: height.try_into().ok()?,
        }),
        Err(e) => {
            tracing::debug!("Could not get image dimensions: {e}");
            None
        }
    }
}

pub(super) fn dimension(data: &[u8]) -> Result<(u32, u32), Error> {
    match Format::detect(data)? {
        Format::Jpeg => {
            let info = jpeg::JpegInfo::parse(data)?;
            Ok((info.width, info.height))
        }
        Format::Jxl => jxl::dimension(data),
        Format::Heif => {
            let handle = HeifContext::read_from_bytes(data)?
                .primary_image_handle()
                .map(|h| (h.width(), h.height()));
            Ok(handle?)
        }
        // the size of the first frame, not of the whole canvas
        Format::Other(ImageFormat::Gif) => {
            let mut decoder = gif::DecodeOptions::new().read_info(data)?;
            let frame = decoder.next_frame_info()?.ok_or("no frame")?;
            Ok((frame.width.into(), frame.height.into()))
        }
        Format::Other(format) => {
            let mut reader = ImageReader::with_format(Cursor::new(data), format);
            let mut limits = Limits::no_limits();
            limits.max_alloc = Some(MAX_METADATA_SIZE);
            reader.limits(limits);
            Ok(reader.into_dimensions()?)
        }
    }
}

pub(super) enum Format {
    Jpeg,
    Jxl,
    Heif,
    Other(ImageFormat),
}

impl Format {
    pub(super) fn detect(data: &[u8]) -> Result<Self, Error> {
        if data.starts_with(&[0xff, 0xd8]) {
            return Ok(Format::Jpeg);
        }
        if data.starts_with(&[0xff, 0x0a]) || data.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n") {
            return Ok(Format::Jxl);
        }
        if data.get(4..8) == Some(b"ftyp") {
            return Ok(Format::Heif);
        }
        Ok(Format::Other(image::guess_format(data)?))
    }
}
