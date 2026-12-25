//! Ports `Epub.kt`, `Opf.kt`, `Nav.kt`, `Ncx.kt`, and the small types next to them.
mod extractor;
mod nav;
mod path;

pub use extractor::*;
pub use nav::{Epub2Nav, Epub3Nav, ResourceContent, process_nav, process_ncx, process_opf_guide};
pub use path::{normalize_href, url_decode};

use crate::markup::{Document, Syntax};
use crate::zip_file::{MAX_DOCUMENT_SIZE, ZipFile};
use indexmap::IndexMap;
use komga_core::{Error, Result};
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestItem {
    pub id: String,
    /// Not decoded.
    pub href: String,
    pub media_type: String,
    properties: String,
}

impl ManifestItem {
    pub fn has_property(&self, name: &str) -> bool {
        self.properties.split(' ').any(|p| p == name)
    }
}

pub struct EpubPackage {
    pub zip: ZipFile,
    pub opf_doc: Document,
    /// Directory of the package file, None for the root of the archive.
    pub opf_dir: Option<String>,
    /// By identifier, in the order of the document.
    pub manifest: IndexMap<String, ManifestItem>,
}

impl EpubPackage {
    pub fn open(path: &Path) -> Result<Self> {
        let zip = ZipFile::open(path)?;
        let opf_file = get_package_path(&zip)?;
        let opf = entry_bytes(&zip, &opf_file)?.ok_or_else(|| unsupported("Could not open OPF resource"))?;
        let opf_doc = Document::parse_bytes(&opf, Syntax::Xml);
        let manifest = get_manifest(&opf_doc);
        Ok(EpubPackage {
            zip,
            opf_doc,
            opf_dir: path::parent(&opf_file),
            manifest,
        })
    }
}

pub fn get_manifest(opf: &Document) -> IndexMap<String, ManifestItem> {
    opf.select_children("manifest", "item")
        .map(|e| {
            let attr = |name| e.attr(name).to_owned();
            let item = ManifestItem {
                id: attr("id"),
                href: attr("href"),
                media_type: attr("media-type"),
                properties: attr("properties"),
            };
            (item.id.clone(), item)
        })
        .collect()
}

/// Path of the package file in the archive.
fn get_package_path(zip: &ZipFile) -> Result<String> {
    let container = entry_bytes(zip, "META-INF/container.xml")?;
    let container = container.map(|c| Document::parse_bytes(&c, Syntax::Xml));
    let path = container.as_ref().and_then(|c| c.elements().find(|e| e.is("rootfile")));
    let path = path.map(|e| e.attr("full-path").to_owned());
    path.ok_or_else(|| unsupported("META-INF/container.xml does not contain rootfile tag"))
}

/// Content of the package file, or None if there is none.
pub fn get_package_file_content(path: &Path) -> Result<Option<String>> {
    let zip = ZipFile::open(path)?;
    let content = get_package_path(&zip).and_then(|opf| entry_bytes(&zip, &opf));
    Ok(content.ok().flatten().map(|c| String::from_utf8_lossy(&c).into_owned()))
}

/// Content of an XML or HTML file.
fn entry_bytes(zip: &ZipFile, name: &str) -> Result<Option<Vec<u8>>> {
    let entry = zip.entry(name);
    Ok(entry.map(|entry| zip.read(entry, MAX_DOCUMENT_SIZE)).transpose()?)
}

fn unsupported(message: &str) -> Error {
    Error::MediaUnsupported {
        message: message.to_owned(),
        code: String::new(),
    }
}
