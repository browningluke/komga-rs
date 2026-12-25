//! JPEG XL with the system's libjxl. The existing crate has a licence which is not compatible with this project.
#![allow(unsafe_code)]
use super::{Error, check_size, color};
use image::{DynamicImage, RgbaImage};
use std::ffi::{c_int, c_void};
use std::ptr::{NonNull, null};

const SUCCESS: c_int = 0;
const NEED_IMAGE_OUT_BUFFER: c_int = 5;
const BASIC_INFO: c_int = 0x40;
const COLOR_ENCODING: c_int = 0x100;
const FULL_IMAGE: c_int = 0x1000;
const COLOR_PROFILE_TARGET_DATA: c_int = 1;

#[repr(C)]
struct PixelFormat {
    num_channels: u32,
    data_type: c_int,
    endianness: c_int,
    align: usize,
}

/// 8 bits per channel with alpha.
const RGBA: PixelFormat = PixelFormat {
    num_channels: 4,
    data_type: 2,
    endianness: 0,
    align: 0,
};

/// `JxlBasicInfo`, of which only the size is used.
#[repr(C, align(8))]
struct BasicInfo {
    have_container: c_int,
    width: u32,
    height: u32,
    rest: [u32; 64],
}

#[link(name = "jxl")]
unsafe extern "C" {
    fn JxlDecoderCreate(memory_manager: *const c_void) -> *mut c_void;
    fn JxlDecoderDestroy(decoder: *mut c_void);
    fn JxlDecoderSubscribeEvents(decoder: *mut c_void, events: c_int) -> c_int;
    fn JxlDecoderSetInput(decoder: *mut c_void, data: *const u8, size: usize) -> c_int;
    fn JxlDecoderCloseInput(decoder: *mut c_void);
    fn JxlDecoderProcessInput(decoder: *mut c_void) -> c_int;
    fn JxlDecoderGetBasicInfo(decoder: *const c_void, info: *mut BasicInfo) -> c_int;
    fn JxlDecoderGetICCProfileSize(decoder: *const c_void, target: c_int, size: *mut usize) -> c_int;
    fn JxlDecoderGetColorAsICCProfile(decoder: *const c_void, target: c_int, profile: *mut u8, size: usize) -> c_int;
    fn JxlDecoderImageOutBufferSize(decoder: *const c_void, format: *const PixelFormat, size: *mut usize) -> c_int;
    fn JxlDecoderSetImageOutBuffer(
        decoder: *mut c_void,
        format: *const PixelFormat,
        buffer: *mut c_void,
        size: usize,
    ) -> c_int;
}

/// Owns the decoder, and borrows the input it reads from.
struct Decoder<'a>(NonNull<c_void>, std::marker::PhantomData<&'a [u8]>);

impl Drop for Decoder<'_> {
    fn drop(&mut self) {
        // SAFETY: created by JxlDecoderCreate, and destroyed only here
        unsafe { JxlDecoderDestroy(self.0.as_ptr()) }
    }
}

impl<'a> Decoder<'a> {
    fn new(data: &'a [u8], events: c_int) -> Result<Self, Error> {
        // SAFETY: null selects the default memory manager. `data` outlives the decoder.
        unsafe {
            let decoder = Decoder(
                NonNull::new(JxlDecoderCreate(null())).ok_or("out of memory")?,
                Default::default(),
            );
            check(JxlDecoderSubscribeEvents(decoder.0.as_ptr(), events))?;
            check(JxlDecoderSetInput(decoder.0.as_ptr(), data.as_ptr(), data.len()))?;
            JxlDecoderCloseInput(decoder.0.as_ptr());
            Ok(decoder)
        }
    }

    /// Continues until the next event, which has to be this one.
    fn expect(&mut self, event: c_int) -> Result<(), Error> {
        // SAFETY: the decoder is valid, and so are the buffers it was given
        let status = unsafe { JxlDecoderProcessInput(self.0.as_ptr()) };
        if status == event {
            Ok(())
        } else {
            Err(format!("JPEG XL decoder stopped with status {status}").into())
        }
    }

    fn size(&mut self) -> Result<(u32, u32), Error> {
        self.expect(BASIC_INFO)?;
        let mut info = BasicInfo {
            have_container: 0,
            width: 0,
            height: 0,
            rest: [0; 64],
        };
        // SAFETY: the structure is at least as big as the one of libjxl, which has 204 bytes
        check(unsafe { JxlDecoderGetBasicInfo(self.0.as_ptr(), &mut info) })?;
        Ok((info.width, info.height))
    }

    fn icc_profile(&mut self) -> Vec<u8> {
        let mut size = 0;
        // SAFETY: the buffer has the requested size
        unsafe {
            if JxlDecoderGetICCProfileSize(self.0.as_ptr(), COLOR_PROFILE_TARGET_DATA, &mut size) != SUCCESS {
                return vec![];
            }
            let mut profile = vec![0; size];
            let status =
                JxlDecoderGetColorAsICCProfile(self.0.as_ptr(), COLOR_PROFILE_TARGET_DATA, profile.as_mut_ptr(), size);
            if status == SUCCESS { profile } else { vec![] }
        }
    }
}

fn check(status: c_int) -> Result<(), Error> {
    if status == SUCCESS {
        Ok(())
    } else {
        Err(format!("JPEG XL error {status}").into())
    }
}

pub fn dimension(data: &[u8]) -> Result<(u32, u32), Error> {
    Decoder::new(data, BASIC_INFO)?.size()
}

/// Decodes the first frame.
pub fn decode(data: &[u8]) -> Result<DynamicImage, Error> {
    let mut decoder = Decoder::new(data, BASIC_INFO | COLOR_ENCODING | FULL_IMAGE)?;
    let (width, height) = decoder.size()?;
    check_size(width.into(), height.into())?;
    decoder.expect(COLOR_ENCODING)?;
    let profile = decoder.icc_profile();
    decoder.expect(NEED_IMAGE_OUT_BUFFER)?;
    let mut size = 0;
    // SAFETY: the buffer has the requested size, and lives until decoding is finished
    let mut pixels = unsafe {
        check(JxlDecoderImageOutBufferSize(decoder.0.as_ptr(), &RGBA, &mut size))?;
        let mut pixels = vec![0u8; size];
        check(JxlDecoderSetImageOutBuffer(
            decoder.0.as_ptr(),
            &RGBA,
            pixels.as_mut_ptr().cast(),
            size,
        ))?;
        pixels
    };
    decoder.expect(FULL_IMAGE)?;
    drop(decoder);
    color::to_srgb(&mut pixels, 4, &profile);
    // rotated images have their sides swapped, unlike the header
    let image = RgbaImage::from_raw(width, height, pixels);
    Ok(image.ok_or("unexpected size")?.into())
}
