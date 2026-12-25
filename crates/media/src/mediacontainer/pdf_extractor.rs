//! Ports `PdfExtractor.kt`, with PDFium instead of PDFBox.
use crate::image::{self, ImageType, MAX_PIXELS};
use komga_core::model::{Dimension, MediaContainerEntry, MediaType, TypedBytes};
use komga_core::{Error, Result};
use pdfium_render::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

/// Pixels of the shortest edge of rendered pages.
const RESOLUTION: f32 = 3200.0;

const DEFAULT_LIBRARY: &str = "/usr/local/lib/libpdfium.so";

static LIBRARY: OnceLock<PathBuf> = OnceLock::new();

/// PDFium is not thread safe. Holding the lock for a whole operation also means that at most one page is in memory.
static PDFIUM: Mutex<Option<Pdfium>> = Mutex::new(None);

/// Changes where the library is loaded from. Has no effect after the first use.
pub fn set_library_path(path: PathBuf) {
    let _ = LIBRARY.set(path);
}

pub fn get_pages(path: &Path, analyze_dimensions: bool) -> Result<Vec<MediaContainerEntry>> {
    with_document(path, |_, document| {
        let pages = document.pages();
        (0..pages.len())
            .map(|index| {
                let dimension = if analyze_dimensions {
                    let (width, height) = page_size(&pages.get(index)?)?;
                    Some(Dimension {
                        width: round(width),
                        height: round(height),
                    })
                } else {
                    None
                };
                Ok(MediaContainerEntry {
                    name: (index + 1).to_string(),
                    media_type: None,
                    comment: None,
                    dimension,
                    file_size: None,
                })
            })
            .collect()
    })
}

/// Renders a page as JPEG. Numbers start at 1.
pub fn get_page_content_as_image(path: &Path, page_number: i32) -> Result<TypedBytes> {
    // others can use the library while this is encoded
    let (width, height, pixels) = render_page(path, page_number)?;
    Ok(TypedBytes {
        bytes: image::encode_rgb_as_jpeg(width, height, pixels)?,
        media_type: ImageType::Jpeg.media_type().to_owned(),
    })
}

/// Width, height, and RGB pixels of a page. Numbers start at 1.
pub fn render_page(path: &Path, page_number: i32) -> Result<(u32, u32, Vec<u8>)> {
    with_document(path, |_, document| {
        let page = document.pages().get(page_index(page_number)?)?;
        let (width, height) = page_size(&page)?;
        let scale = RESOLUTION / width.min(height);
        let edge = |points: f32| (points * scale).floor().max(1.0) as u32;
        let (mut width, mut height) = (edge(width), edge(height));
        if u64::from(width) * u64::from(height) > MAX_PIXELS {
            return Err(Failure(format!("page {page_number} is too big: {width} x {height}")));
        }
        if is_rotated(&page)? {
            std::mem::swap(&mut width, &mut height);
        }

        // rows are aligned to 4 bytes
        let row_len = width as usize * 3;
        let stride = row_len.next_multiple_of(4);
        let mut pixels = vec![0; stride * height as usize];
        let (pixel_width, pixel_height) = (width as Pixels, height as Pixels);
        let mut bitmap = PdfBitmap::from_bytes(pixel_width, pixel_height, PdfBitmapFormat::BGR, &mut pixels)?;
        let config = PdfRenderConfig::new()
            .set_fixed_size(pixel_width, pixel_height)
            .set_reverse_byte_order(true);
        page.render_into_bitmap_with_config(&mut bitmap, &config)?;
        drop(bitmap);
        if stride != row_len {
            for row in 1..height as usize {
                pixels.copy_within(row * stride..row * stride + row_len, row * row_len);
            }
            pixels.truncate(row_len * height as usize);
        }
        Ok((width, height, pixels))
    })
}

/// Makes a document with only this page.
pub fn get_page_content_as_pdf(path: &Path, page_number: i32) -> Result<TypedBytes> {
    let bytes = with_document(path, |pdfium, document| {
        let index = page_index(page_number)?;
        document.pages().get(index)?;
        let mut single = pdfium.create_new_pdf()?;
        single.pages_mut().copy_page_from_document(document, index, 0)?;
        Ok(single.save_to_bytes()?)
    })?;
    Ok(TypedBytes {
        bytes,
        media_type: MediaType::Pdf.as_str().to_owned(),
    })
}

/// Size of the rendered image, from the size of the page.
pub fn scale_dimension(dimension: Dimension) -> Dimension {
    let (width, height) = (dimension.width as f32, dimension.height as f32);
    let scale = RESOLUTION / width.min(height);
    Dimension {
        width: round(width * scale),
        height: round(height * scale),
    }
}

fn with_document<T>(path: &Path, f: impl FnOnce(&Pdfium, &PdfDocument) -> Result<T, Failure>) -> Result<T> {
    // reports missing files and permissions like the other formats
    std::fs::File::open(path)?;
    let mut pdfium = PDFIUM.lock().unwrap_or_else(PoisonError::into_inner);
    if pdfium.is_none() {
        let library = LIBRARY.get_or_init(|| DEFAULT_LIBRARY.into());
        let bindings = Pdfium::bind_to_library(library)
            .map_err(|e| Error::Configuration(format!("Could not load {}: {e}", library.display())))?;
        *pdfium = Some(Pdfium::new(bindings));
    }
    let Some(pdfium) = pdfium.as_ref() else {
        return Err(Error::Internal("PDFium is not loaded".to_owned()));
    };
    let result = pdfium
        .load_pdf_from_file(path, None)
        .map_err(Failure::from)
        .and_then(|d| f(pdfium, &d));
    result.map_err(|Failure(message)| Error::Internal(format!("Could not read PDF {}: {message}", path.display())))
}

struct Failure(String);

impl From<PdfiumError> for Failure {
    fn from(e: PdfiumError) -> Self {
        Failure(format!("{e:?}"))
    }
}

fn page_index(page_number: i32) -> Result<PdfPageIndex, Failure> {
    let index = page_number
        .checked_sub(1)
        .filter(|i| *i >= 0)
        .and_then(|i| PdfPageIndex::try_from(i).ok());
    index.ok_or_else(|| Failure(format!("page {page_number} does not exist")))
}

/// Size of the crop box in points, before the page is rotated.
fn page_size(page: &PdfPage) -> Result<(f32, f32), Failure> {
    let (width, height) = (page.width().value, page.height().value);
    if !(width > 0.0 && height > 0.0) {
        return Err(Failure("page is empty".to_owned()));
    }
    Ok(if is_rotated(page)? {
        (height, width)
    } else {
        (width, height)
    })
}

fn is_rotated(page: &PdfPage) -> Result<bool, Failure> {
    Ok(matches!(
        page.rotation()?,
        PdfPageRenderRotation::Degrees90 | PdfPageRenderRotation::Degrees270
    ))
}

/// Halves are rounded up, like in Java.
fn round(value: f32) -> i32 {
    (value + 0.5).floor() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pdf/komga.pdf")
    }

    #[test]
    fn given_pdf_file_when_getting_pages_then_pages_are_returned() {
        let pages = get_pages(&fixture(), true).unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].name, "1");
        assert_eq!(
            pages[0].dimension,
            Some(Dimension {
                width: 512,
                height: 512
            })
        );
        assert_eq!(get_pages(&fixture(), false).unwrap()[0].dimension, None);
    }

    #[test]
    fn renders_and_extracts_a_page() {
        let image = get_page_content_as_image(&fixture(), 1).unwrap();
        assert_eq!(image.media_type, "image/jpeg");
        let expected = Some(Dimension {
            width: 3200,
            height: 3200,
        });
        assert_eq!(image::analyzer::get_dimension(&image.bytes), expected);

        let pdf = get_page_content_as_pdf(&fixture(), 1).unwrap();
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(&file, &pdf.bytes).unwrap();
        assert_eq!(get_pages(file.path(), true).unwrap()[0].dimension.unwrap().width, 512);
    }

    #[test]
    fn pages_out_of_bounds_and_broken_files_are_errors() {
        for number in [0, -1, 2, i32::MIN, 70_000] {
            assert!(get_page_content_as_image(&fixture(), number).is_err());
            assert!(get_page_content_as_pdf(&fixture(), number).is_err());
        }
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(&file, "%PDF-1.4\ngarbage").unwrap();
        assert!(get_pages(file.path(), true).is_err());
        assert!(matches!(get_pages(Path::new("/missing.pdf"), true), Err(Error::Io(_))));
    }

    #[test]
    fn scaled_dimensions() {
        let scaled = |width, height| {
            let d = scale_dimension(Dimension { width, height });
            (d.width, d.height)
        };
        assert_eq!(scaled(101, 150), (3200, 4752));
        assert_eq!(scaled(201, 301), (3200, 4792));
        assert_eq!(scaled(612, 792), (3200, 4141));
        assert_eq!(scaled(300, 200), (4800, 3200));
    }
}
