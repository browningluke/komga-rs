//! Ports `EpubExtractor.kt`.
use super::path::{normalize, normalize_href, parent, resolve, url_decode};
use super::{Epub2Nav, Epub3Nav, EpubPackage, entry_bytes, process_nav, process_ncx, process_opf_guide};
use crate::image::analyzer::get_dimension;
use crate::kepub_converter;
use crate::markup::{Document, Element, Syntax};
use crate::mediacontainer::content_detector::is_image;
use crate::zip_file::{ZipFile, get_zip_entry_bytes};
use komga_core::model::{BookPage, EpubTocEntry, MediaFile, MediaFileSubType, R2Location, R2Locator, TypedBytes};
use komga_core::{Error, Result};
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub fn is_epub(path: &Path) -> bool {
    get_zip_entry_bytes(path, "mimetype").is_ok_and(|m| String::from_utf8_lossy(&m).trim() == "application/epub+zip")
}

/// The cover declared in the manifest, with its declared type.
pub fn get_cover(path: &Path) -> Result<Option<TypedBytes>> {
    let epub = EpubPackage::open(path)?;
    let items = || epub.manifest.values();
    let epub2_cover = || {
        let mut metas = epub.opf_doc.select_children("metadata", "meta");
        let id = metas.find(|e| attribute_is(*e, "name", "cover"))?.attr("content");
        epub.manifest.get(id).filter(|_| !id.trim().is_empty())
    };
    let cover = items()
        .find(|i| i.has_property("cover-image"))
        .or_else(epub2_cover)
        .or_else(|| items().find(|i| i.id == "cover-image"));
    let Some(cover) = cover else { return Ok(None) };
    let bytes = entry_bytes(
        &epub.zip,
        &normalize_href(epub.opf_dir.as_deref(), &url_decode(&cover.href)?),
    )?;
    Ok(bytes.map(|bytes| TypedBytes {
        bytes,
        media_type: cover.media_type.clone(),
    }))
}

/// All files of the manifest, the ones of the spine first and in reading order. Missing files have no size.
pub fn get_resources(epub: &EpubPackage) -> Result<Vec<MediaFile>> {
    let spine: Vec<_> = spine(epub).filter_map(|id| epub.manifest.get(id)).collect();
    let in_spine: HashSet<_> = spine.iter().map(|i| &i.id).collect();
    let assets = epub.manifest.values().filter(|i| !in_spine.contains(&i.id));
    let mut sizes = HashMap::new();
    for entry in &epub.zip.entries {
        sizes.entry(entry.name.as_str()).or_insert(entry.size as i64);
    }
    let pages = spine.iter().map(|i| (*i, MediaFileSubType::EpubPage));
    pages
        .chain(assets.map(|i| (i, MediaFileSubType::EpubAsset)))
        .map(|(item, sub_type)| {
            let file_name = normalize_href(epub.opf_dir.as_deref(), &url_decode(&item.href)?);
            Ok(MediaFile {
                file_size: sizes.get(file_name.as_str()).copied(),
                file_name,
                media_type: Some(item.media_type.clone()),
                sub_type: Some(sub_type),
            })
        })
        .collect()
}

/// The images, if this is a comic with one image and at most `letter_count_threshold` letters per page. Else empty.
pub fn get_divina_pages(
    epub: &EpubPackage,
    analyze_dimensions: bool,
    letter_count_threshold: usize,
) -> Result<Vec<BookPage>> {
    let page_count = spine_entries(epub).count();
    let mut page_with_images_count = 0;
    let mut image_paths = vec![];
    for item in spine(epub).filter_map(|id| epub.manifest.get(id)) {
        let page_path = normalize_href(epub.opf_dir.as_deref(), &item.href);
        page_with_images_count += 1;
        if item.media_type.to_ascii_lowercase().starts_with("image") {
            image_paths.push(normalize(&page_path));
            continue;
        }
        let Some(page) = entry_bytes(&epub.zip, &page_path)? else {
            continue;
        };
        let doc = Document::parse_bytes(&page, Syntax::Xml);
        if body(&doc).is_some_and(|b| b.text().encode_utf16().count() > letter_count_threshold) {
            return Ok(vec![]);
        }
        let images = doc.elements().filter(|e| e.is("img")).map(|e| e.attr("src"));
        let svg_images = doc
            .elements()
            .filter(|e| e.is("image") && e.parent().is_some_and(|p| p.is("svg")))
            .filter_map(|e| e.attribute("xlink:href"));
        let dir = parent(&page_path).unwrap_or_default();
        // some tools repeat the same image on a page
        let mut unique = vec![];
        for path in images.chain(svg_images).map(|src| normalize(&resolve(&dir, src))) {
            if !unique.contains(&path) {
                unique.push(path);
            }
        }
        image_paths.extend(unique);
    }

    if page_with_images_count != page_count || image_paths.len() != page_count {
        tracing::info!(
            "Epub Divina detection failed: {} images for {page_count} pages",
            image_paths.len()
        );
        return Ok(vec![]);
    }

    let mut media_types = HashMap::new();
    for item in epub.manifest.values() {
        media_types
            .entry(normalize_href(epub.opf_dir.as_deref(), &item.href))
            .or_insert(&item.media_type);
    }
    let mut pages = Vec::with_capacity(page_count);
    for file_name in image_paths {
        let Some(media_type) = media_types.get(&file_name).filter(|t| is_image(t)) else {
            continue;
        };
        let entry = epub.zip.entry(&file_name);
        let entry = entry.ok_or_else(|| Error::EntryNotFound(format!("Entry does not exist: {file_name}")))?;
        pages.push(BookPage {
            media_type: (*media_type).clone(),
            dimension: if analyze_dimensions {
                get_dimension(&epub.zip.read(entry)?)
            } else {
                None
            },
            file_hash: String::new(),
            file_size: Some(entry.size as i64),
            file_name,
        });
    }
    if pages.len() != page_count {
        tracing::info!(
            "Epub Divina detection failed: {} divina pages for {page_count} pages",
            pages.len()
        );
        return Ok(vec![]);
    }
    Ok(pages)
}

pub fn is_kepub(epub: &EpubPackage, resources: &[MediaFile]) -> bool {
    for file in reading_order(resources) {
        match entry_bytes(&epub.zip, &file.file_name) {
            Ok(Some(page)) => {
                let doc = Document::parse_bytes(&page, Syntax::Html);
                if doc.elements().any(|e| e.has_class("koboSpan")) {
                    return true;
                }
            }
            Ok(None) => {}
            Err(e) => {
                tracing::warn!("Error while checking if EPUB is KEPUB: {e}");
                return false;
            }
        }
    }
    false
}

/// Approximate page count: one for every 1024 bytes of compressed data, like Readium.
pub fn compute_page_count(epub: &EpubPackage) -> i32 {
    spine_entries(epub)
        .map(|e| e.compressed_size.div_ceil(1024) as i32)
        .sum()
}

pub fn is_fixed_layout(epub: &EpubPackage) -> bool {
    let meta = |name, value| {
        let mut metas = epub.opf_doc.select_children("metadata", "meta");
        metas.find(|e| attribute_is(*e, name, value))
    };
    meta("property", "rendition:layout").is_some_and(|e| e.text() == "pre-paginated")
        || meta("name", "fixed-layout").is_some_and(|e| e.attr("content") == "true")
}

pub struct Positions {
    pub positions: Vec<R2Locator>,
    /// Size of the converted file, when the book was converted. Has to be saved as a book projection.
    pub kepub_size: Option<u64>,
}

/// `resources` must all have a size. `kepubify` is the path of the program, if conversion is available.
pub fn compute_positions(
    epub: &EpubPackage,
    book_path: &Path,
    resources: &[MediaFile],
    is_fixed_layout: bool,
    is_kepub: bool,
    kepubify: Option<&Path>,
) -> Result<Positions> {
    let mut kepub_size = None;
    let kobo_positions = if is_fixed_layout {
        HashMap::new()
    } else if is_kepub {
        kobo_span_positions(resources, &epub.zip)?
    } else if let Some(kepubify) = kepubify {
        let converted = positions_from_conversion(kepubify, book_path, resources, &mut kepub_size);
        converted.unwrap_or_else(|e| {
            tracing::warn!(
                "Could not convert to Kepub to compute positions: {}: {e}",
                book_path.display()
            );
            HashMap::new()
        })
    } else {
        HashMap::new()
    };

    let mut positions = vec![];
    for file in reading_order(resources) {
        // fixed layout has one position per page, others one for every 1024 bytes, like Readium
        let size = file.file_size.unwrap_or(0).max(0) as u64;
        let count = if is_fixed_layout { 1 } else { size.div_ceil(1024).max(1) };
        for i in 0..count {
            let progression = i as f32 / count as f32;
            let kobo_span = if i == 0 {
                Some("kobo.1.1".to_owned())
            } else {
                let spans = kobo_positions.get(file.file_name.as_str());
                let distance = |span: &&(String, f32)| (progression - span.1).abs();
                let nearest = spans.and_then(|s| s.iter().min_by(|a, b| distance(a).total_cmp(&distance(b))));
                nearest.map(|(id, _)| id.clone())
            };
            positions.push(R2Locator {
                href: file.file_name.clone(),
                media_type: file
                    .media_type
                    .clone()
                    .unwrap_or_else(|| "application/octet-stream".to_owned()),
                locations: Some(R2Location {
                    progression: Some(progression),
                    position: Some(positions.len() as i32 + 1),
                    ..Default::default()
                }),
                kobo_span,
                ..Default::default()
            });
        }
    }
    let total = positions.len() as f32;
    for location in positions.iter_mut().filter_map(|p| p.locations.as_mut()) {
        location.total_progression = location.position.map(|p| p as f32 / total);
    }
    Ok(Positions { positions, kepub_size })
}

fn positions_from_conversion(
    kepubify: &Path,
    book_path: &Path,
    resources: &[MediaFile],
    kepub_size: &mut Option<u64>,
) -> Result<HashMap<String, Vec<(String, f32)>>> {
    let dir = tempfile::tempdir()?;
    let kepub = kepub_converter::convert_epub_to_kepub(kepubify, book_path, dir.path())?;
    *kepub_size = Some(kepub.metadata()?.len());
    let zip = ZipFile::open(&kepub)?;
    if let Some(missing) = reading_order(resources).find(|f| zip.entry(&f.file_name).is_none()) {
        return Err(Error::EntryNotFound(format!(
            "Entry does not exist: {}",
            missing.file_name
        )));
    }
    kobo_span_positions(resources, &zip)
}

/// Identifiers of the spans of each page, with their position in the file between 0 and 1.
fn kobo_span_positions(resources: &[MediaFile], zip: &ZipFile) -> Result<HashMap<String, Vec<(String, f32)>>> {
    let mut positions = HashMap::new();
    for file in reading_order(resources) {
        let Some(page) = entry_bytes(zip, &file.file_name)? else {
            continue;
        };
        let doc = Document::parse(&String::from_utf8_lossy(&page), Syntax::Html);
        let size = file
            .file_size
            .ok_or_else(|| Error::Internal(format!("no size for {}", file.file_name)))?;
        let spans = doc.elements().filter(|e| e.is("span") && e.has_class("koboSpan"));
        let spans = spans.filter(|e| !e.attr("id").trim().is_empty());
        let spans = spans.map(|e| (e.attr("id").to_owned(), e.start_tag_end() as f32 / size as f32));
        positions.insert(file.file_name.clone(), spans.collect());
    }
    Ok(positions)
}

pub fn get_toc(epub: &EpubPackage) -> Result<Vec<EpubTocEntry>> {
    navigation(epub, Epub3Nav::Toc, Epub2Nav::Toc)
}

pub fn get_page_list(epub: &EpubPackage) -> Result<Vec<EpubTocEntry>> {
    navigation(epub, Epub3Nav::PageList, Epub2Nav::PageList)
}

pub fn get_landmarks(epub: &EpubPackage) -> Result<Vec<EpubTocEntry>> {
    let landmarks = epub3_navigation(epub, Epub3Nav::Landmarks)?;
    if landmarks.is_empty() {
        process_opf_guide(&epub.opf_doc, epub.opf_dir.as_deref())
    } else {
        Ok(landmarks)
    }
}

fn navigation(epub: &EpubPackage, epub3: Epub3Nav, epub2: Epub2Nav) -> Result<Vec<EpubTocEntry>> {
    let entries = epub3_navigation(epub, epub3)?;
    if !entries.is_empty() {
        return Ok(entries);
    }
    epub.get_ncx_resource()?
        .map_or(Ok(vec![]), |ncx| process_ncx(&ncx, epub2))
}

fn epub3_navigation(epub: &EpubPackage, section: Epub3Nav) -> Result<Vec<EpubTocEntry>> {
    epub.get_nav_resource()?
        .map_or(Ok(vec![]), |nav| process_nav(&nav, section))
}

/// Manifest identifiers in reading order.
fn spine(epub: &EpubPackage) -> impl Iterator<Item = &str> {
    epub.opf_doc
        .select_children("spine", "itemref")
        .map(|e| e.attr("idref"))
}

/// Archive entries which are in the spine. Links are not decoded, so that escaped names are missed like in Komga.
fn spine_entries(epub: &EpubPackage) -> impl Iterator<Item = &crate::zip_file::ZipEntry> {
    let items = spine(epub).filter_map(|id| epub.manifest.get(id));
    let names: HashSet<_> = items
        .map(|i| normalize_href(epub.opf_dir.as_deref(), &i.href))
        .collect();
    epub.zip.entries.iter().filter(move |e| names.contains(&e.name))
}

fn reading_order(resources: &[MediaFile]) -> impl Iterator<Item = &MediaFile> {
    resources
        .iter()
        .filter(|f| f.sub_type == Some(MediaFileSubType::EpubPage))
}

fn body(doc: &Document) -> Option<Element<'_>> {
    let html = doc.elements().find(|e| e.parent().is_none() && e.is("html"))?;
    html.children().find(|e| e.is("body") || e.is("frameset"))
}

fn attribute_is(element: Element, name: &str, value: &str) -> bool {
    element
        .attribute(name)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case(value))
}
