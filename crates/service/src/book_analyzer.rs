//! Ports `BookAnalyzer.kt`.
use crate::path::{extension, name};
use komga_core::model::{
    Book, BookPage, BookWithMedia, Dimension, Media, MediaExtension, MediaExtensionEpub, MediaFile, MediaProfile,
    MediaStatus, MediaType, Thumbnail, ThumbnailSize, ThumbnailType, TypedBytes,
};
use komga_core::{Error, Result};
use komga_media::hash::compute_hash;
use komga_media::image::ImageType;
use komga_media::image::analyzer::get_dimension;
use komga_media::image::converter::{hash_jpeg_without_metadata, resize_image};
use komga_media::mediacontainer::content_detector::{detect_media_type_file, is_image};
use komga_media::mediacontainer::divina::DivinaExtractor;
use komga_media::mediacontainer::epub::{self, EpubPackage};
use komga_media::mediacontainer::pdf_extractor;
use komga_media::zip_file::{MAX_PAGE_SIZE, get_zip_entry_bytes};
use std::io::ErrorKind;
use std::path::Path;

const THUMBNAIL_TYPE: ImageType = ImageType::Jpeg;
const PDF_IMAGE_TYPE: ImageType = ImageType::Jpeg;

#[derive(Clone, Copy, Debug)]
pub struct AnalyzeOptions<'a> {
    pub analyze_dimensions: bool,
    /// From the settings, see `epub_divina_letter_count_threshold`.
    pub epub_divina_letter_count_threshold: usize,
    /// The program, when conversion to KEPUB is available.
    pub kepubify: Option<&'a Path>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Analysis {
    pub media: Media,
    /// The book was converted, and this size has to be saved as a book projection.
    pub kepub_size: Option<u64>,
}

/// Never fails: errors are in the status and the comment of the media.
pub fn analyze(book: &Book, options: AnalyzeOptions) -> Analysis {
    let path = book.path();
    tracing::info!("Trying to analyze book: {}", path.display());
    let mut analysis = analyze_path(&path, options).unwrap_or_else(|e| {
        tracing::error!("Error while analyzing book {}: {e}", path.display());
        let code = match &e {
            Error::Io(e) if e.kind() == ErrorKind::PermissionDenied => "ERR_1000",
            Error::Io(e) if e.kind() == ErrorKind::NotFound => "ERR_1018",
            _ => "ERR_1005",
        };
        failed(MediaStatus::Error, code)
    });
    analysis.media.book_id = book.id.clone();
    analysis
}

fn analyze_path(path: &Path, options: AnalyzeOptions) -> Result<Analysis> {
    // also reports files which are missing or not readable
    let detected = detect_media_type_file(path)?;
    tracing::info!("Detected media type: {detected}");
    let Some(mut media_type) = MediaType::from_media_type(detected) else {
        return Ok(failed(MediaStatus::Unsupported, "ERR_1001").with_type(detected));
    };
    if extension(&name(path)).to_lowercase() == "epub" && media_type != MediaType::Epub {
        if !epub::is_epub(path) {
            tracing::warn!("Epub file is malformed, file is probably broken: {}", path.display());
            return Ok(failed(MediaStatus::Error, "ERR_1032").with_type(detected));
        }
        media_type = MediaType::Epub;
    }
    let analysis = match media_type.profile() {
        MediaProfile::Divina => analyze_divina(path, media_type, options.analyze_dimensions),
        MediaProfile::Pdf => analyze_pdf(path, options.analyze_dimensions)?,
        MediaProfile::Epub => analyze_epub(path, options)?,
    };
    Ok(analysis.with_type(media_type.as_str()))
}

impl Analysis {
    fn with_type(mut self, media_type: &str) -> Self {
        self.media.media_type = Some(media_type.to_owned());
        self
    }
}

impl From<Media> for Analysis {
    fn from(media: Media) -> Self {
        Analysis {
            media,
            kepub_size: None,
        }
    }
}

fn failed(status: MediaStatus, comment: &str) -> Analysis {
    Media {
        status,
        comment: Some(comment.to_owned()),
        ..Default::default()
    }
    .into()
}

fn analyze_divina(path: &Path, media_type: MediaType, analyze_dimensions: bool) -> Analysis {
    let Some(extractor) = DivinaExtractor::for_media_type(media_type) else {
        return failed(MediaStatus::Unsupported, "ERR_1001");
    };
    let entries = match extractor.get_entries(path, analyze_dimensions) {
        Ok(entries) => entries,
        Err(Error::MediaUnsupported { code, .. }) => return failed(MediaStatus::Unsupported, &code),
        Err(e) => {
            tracing::error!("Error while analyzing book {}: {e}", path.display());
            return failed(MediaStatus::Error, "ERR_1008");
        }
    };
    let (mut pages, mut files) = (vec![], vec![]);
    for entry in entries {
        match entry.media_type {
            Some(media_type) if is_image(&media_type) => pages.push(BookPage {
                file_name: entry.name,
                media_type,
                dimension: entry.dimension,
                file_hash: String::new(),
                file_size: entry.file_size,
            }),
            media_type => files.push(MediaFile {
                file_name: entry.name,
                media_type,
                sub_type: None,
                file_size: entry.file_size,
            }),
        }
    }
    if pages.is_empty() {
        tracing::warn!("Book {} does not contain any pages", path.display());
        return failed(MediaStatus::Error, "ERR_1006");
    }
    tracing::info!("Book has {} pages", pages.len());
    let unknown = files
        .iter()
        .filter(|f| f.media_type.as_deref().is_none_or(|t| t.trim().is_empty()));
    let comment = error_with_names("ERR_1007", unknown);
    Media {
        status: MediaStatus::Ready,
        page_count: pages.len() as i32,
        pages,
        files,
        comment,
        ..Default::default()
    }
    .into()
}

/// The error followed by the names of the files, None if there are no files.
fn error_with_names<'a>(code: &str, files: impl Iterator<Item = &'a MediaFile>) -> Option<String> {
    let names: Vec<_> = files.map(|f| f.file_name.as_str()).collect();
    (!names.is_empty()).then(|| format!("{code} [{}]", names.join(", ")))
}

fn analyze_epub(path: &Path, options: AnalyzeOptions) -> Result<Analysis> {
    let package = EpubPackage::open(path)?;
    let (resources, missing): (Vec<_>, Vec<_>) = epub::get_resources(&package)?
        .into_iter()
        .partition(|r| r.file_size.is_some());
    let is_kepub = epub::is_kepub(&package, &resources);

    let mut errors = vec![];
    let toc = or_error(epub::get_toc(&package), "ERR_1035", &mut errors);
    let landmarks = or_error(epub::get_landmarks(&package), "ERR_1036", &mut errors);
    let page_list = or_error(epub::get_page_list(&package), "ERR_1037", &mut errors);
    let threshold = options.epub_divina_letter_count_threshold;
    let pages = epub::get_divina_pages(&package, options.analyze_dimensions, threshold);
    let pages = or_error(pages, "ERR_1038", &mut errors);
    let is_fixed_layout = !pages.is_empty() || epub::is_fixed_layout(&package);
    let mut kepub_size = None;
    let positions = epub::compute_positions(&package, path, &resources, is_fixed_layout, is_kepub, options.kepubify);
    let positions = positions.map(|p| {
        kepub_size = p.kepub_size;
        p.positions
    });
    let positions = or_error(positions, "ERR_1039", &mut errors);
    errors.extend(error_with_names("ERR_1033", missing.iter()));

    let media = Media {
        status: MediaStatus::Ready,
        page_count: if pages.is_empty() {
            epub::compute_page_count(&package)
        } else {
            pages.len() as i32
        },
        epub_divina_compatible: !pages.is_empty(),
        epub_is_kepub: is_kepub,
        pages,
        files: resources,
        extension: Some(MediaExtension::Epub(Box::new(MediaExtensionEpub {
            toc,
            landmarks,
            page_list,
            is_fixed_layout,
            positions,
        }))),
        comment: (!errors.is_empty()).then(|| errors.join(" ")),
        ..Default::default()
    };
    Ok(Analysis { media, kepub_size })
}

fn or_error<T>(result: Result<Vec<T>>, code: &str, errors: &mut Vec<String>) -> Vec<T> {
    result.unwrap_or_else(|e| {
        tracing::error!("Error while analyzing EPUB, {code}: {e}");
        errors.push(code.to_owned());
        vec![]
    })
}

fn analyze_pdf(path: &Path, analyze_dimensions: bool) -> Result<Analysis> {
    let pages = pdf_extractor::get_pages(path, analyze_dimensions)?
        .into_iter()
        .map(|page| BookPage {
            file_name: page.name,
            media_type: String::new(),
            dimension: page.dimension,
            file_hash: String::new(),
            file_size: None,
        });
    let pages: Vec<_> = pages.collect();
    let media = Media {
        status: MediaStatus::Ready,
        page_count: pages.len() as i32,
        pages,
        ..Default::default()
    };
    Ok(media.into())
}

/// The result is not selected.
pub fn generate_thumbnail(book: &BookWithMedia, size: ThumbnailSize) -> Result<Thumbnail> {
    check_ready(book)?;
    let poster = get_poster(book)?.ok_or(Error::NoThumbnailFound)?;
    let bytes = resize_image(poster.bytes, THUMBNAIL_TYPE, size.max_edge())?;
    let dimension = get_dimension(&bytes).unwrap_or(Dimension { width: 0, height: 0 });
    let id = &book.book.id;
    let mut thumbnail = Thumbnail::new(id, ThumbnailType::Generated, THUMBNAIL_TYPE.media_type(), dimension);
    thumbnail.file_size = bytes.len() as i64;
    thumbnail.thumbnail = Some(bytes);
    Ok(thumbnail)
}

/// The image used for the thumbnail, in its original size.
pub fn get_poster(book: &BookWithMedia) -> Result<Option<TypedBytes>> {
    let path = book.book.path();
    let first_page = || {
        let page = book.media.pages.first();
        let page = page.ok_or_else(|| Error::Internal("Book has no pages".to_owned()))?;
        Ok::<_, Error>(TypedBytes {
            bytes: get_page_bytes(book, page)?,
            media_type: page.media_type.clone(),
        })
    };
    match book.media.profile() {
        Some(MediaProfile::Divina) => first_page().map(Some),
        Some(MediaProfile::Pdf) => pdf_extractor::get_page_content_as_image(&path, 1).map(Some),
        Some(MediaProfile::Epub) => match epub::get_cover(&path)? {
            None if book.media.epub_divina_compatible => first_page().map(Some),
            cover => Ok(cover),
        },
        None => Ok(None),
    }
}

/// Numbers start at 1. PDF pages are rendered.
pub fn get_page_content(book: &BookWithMedia, number: i32) -> Result<Vec<u8>> {
    check_ready(book)?;
    check_page_number(book, number)?;
    match book.media.profile() {
        Some(MediaProfile::Pdf) => Ok(pdf_extractor::get_page_content_as_image(&book.book.path(), number)?.bytes),
        Some(MediaProfile::Epub) if !book.media.epub_divina_compatible => {
            Err(unsupported("Epub profile does not support getting page content"))
        }
        Some(MediaProfile::Divina | MediaProfile::Epub) => {
            let page = usize::try_from(number - 1).ok().and_then(|i| book.media.pages.get(i));
            get_page_bytes(book, page.ok_or_else(|| page_out_of_bounds(number))?)
        }
        None => Err(Error::MediaNotReady),
    }
}

fn get_page_bytes(book: &BookWithMedia, page: &BookPage) -> Result<Vec<u8>> {
    get_file_content(book, &page.file_name, MAX_PAGE_SIZE)
}

/// The page as a document of its own. Only for PDF.
pub fn get_page_content_raw(book: &BookWithMedia, number: i32) -> Result<TypedBytes> {
    if book.media.profile() != Some(MediaProfile::Pdf) {
        return Err(unsupported("Extractor does not support raw extraction of pages"));
    }
    check_ready(book)?;
    check_page_number(book, number)?;
    pdf_extractor::get_page_content_as_pdf(&book.book.path(), number)
}

/// Fails if the content is above `max_size`, see the limits in [`komga_media::zip_file`].
pub fn get_file_content(book: &BookWithMedia, file_name: &str, max_size: u64) -> Result<Vec<u8>> {
    check_ready(book)?;
    let media_type = book.media.media_type.as_deref().and_then(MediaType::from_media_type);
    let path = book.book.path();
    match media_type {
        Some(MediaType::Epub) => get_zip_entry_bytes(&path, file_name, max_size),
        Some(media_type) => match DivinaExtractor::for_media_type(media_type) {
            Some(extractor) => extractor.get_entry_stream(&path, file_name, max_size),
            None => Err(unsupported("Extractor does not support extraction of files")),
        },
        None => Err(unsupported("Extractor does not support extraction of files")),
    }
}

/// Hashes the first and last pages which have no hash yet. `page_hashing` is how many at each end, from the settings.
pub fn hash_pages(book: &BookWithMedia, page_hashing: u32) -> Result<Media> {
    let mut media = book.media.clone();
    let page_count = i64::from(media.page_count);
    for (index, page) in (0i64..).zip(&mut media.pages) {
        let is_hashed = index < page_hashing.into() || index >= page_count - i64::from(page_hashing);
        if page.file_hash.trim().is_empty() && is_hashed {
            page.file_hash = hash_page(page, &get_page_content(book, index as i32 + 1)?)?;
        }
    }
    Ok(media)
}

/// JPEG images are hashed without their metadata.
pub fn hash_page(page: &BookPage, content: &[u8]) -> Result<String> {
    if page.media_type == ImageType::Jpeg.media_type() {
        hash_jpeg_without_metadata(content)
    } else {
        Ok(compute_hash(content))
    }
}

/// Pages of a PDF with the type and size they have once rendered.
pub fn get_pdf_pages_dynamic(media: &Media) -> Result<Vec<BookPage>> {
    if media.profile() != Some(MediaProfile::Pdf) {
        return Err(unsupported("Cannot get synthetic pages for non-PDF media"));
    }
    let pages = media.pages.iter().map(|page| BookPage {
        media_type: PDF_IMAGE_TYPE.media_type().to_owned(),
        dimension: page.dimension.map(pdf_extractor::scale_dimension),
        ..page.clone()
    });
    Ok(pages.collect())
}

fn check_ready(book: &BookWithMedia) -> Result<()> {
    if book.media.status == MediaStatus::Ready {
        return Ok(());
    }
    tracing::warn!("Book media is not ready: {}", book.book.url);
    Err(Error::MediaNotReady)
}

fn check_page_number(book: &BookWithMedia, number: i32) -> Result<()> {
    if (1..=book.media.page_count).contains(&number) {
        return Ok(());
    }
    let count = book.media.page_count;
    tracing::error!("Page number #{number} is out of bounds. Book has {count} pages");
    Err(page_out_of_bounds(number))
}

fn page_out_of_bounds(number: i32) -> Error {
    Error::IndexOutOfBounds(format!("Page {number} does not exist"))
}

fn unsupported(message: &str) -> Error {
    Error::MediaUnsupported {
        message: message.to_owned(),
        code: String::new(),
    }
}
