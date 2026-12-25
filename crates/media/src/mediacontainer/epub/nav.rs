//! Tables of contents. Ports `Nav.kt`, `Ncx.kt`, and `processOpfGuide`.
use super::path::{normalize_href, parent, url_decode};
use super::{EpubPackage, ManifestItem, entry_bytes};
use crate::markup::{Document, Element, Syntax};
use komga_core::Result;
use komga_core::model::EpubTocEntry;

/// Sections of an EPUB 2 table of contents.
#[derive(Clone, Copy, Debug)]
pub enum Epub2Nav {
    Toc,
    PageList,
}

impl Epub2Nav {
    fn levels(self) -> (&'static str, &'static str) {
        match self {
            Epub2Nav::Toc => ("navMap", "navPoint"),
            Epub2Nav::PageList => ("pageList", "pageTarget"),
        }
    }
}

/// Sections of an EPUB 3 navigation document.
#[derive(Clone, Copy, Debug)]
pub enum Epub3Nav {
    Toc,
    Landmarks,
    PageList,
}

impl Epub3Nav {
    fn value(self) -> &'static str {
        match self {
            Epub3Nav::Toc => "toc",
            Epub3Nav::Landmarks => "landmarks",
            Epub3Nav::PageList => "page-list",
        }
    }
}

pub struct ResourceContent {
    /// In the archive.
    pub path: String,
    pub content: String,
}

impl EpubPackage {
    pub fn get_nav_resource(&self) -> Result<Option<ResourceContent>> {
        self.resource(self.manifest.values().find(|i| i.has_property("nav")))
    }

    pub fn get_ncx_resource(&self) -> Result<Option<ResourceContent>> {
        let items = || self.manifest.values();
        let by_type = items().find(|i| i.media_type == "application/x-dtbncx+xml");
        self.resource(by_type.or_else(|| items().find(|i| ["toc", "ncx", "ncxtoc"].contains(&i.id.as_str()))))
    }

    fn resource(&self, item: Option<&ManifestItem>) -> Result<Option<ResourceContent>> {
        let Some(item) = item else { return Ok(None) };
        let path = normalize_href(self.opf_dir.as_deref(), &item.href);
        let bytes = entry_bytes(&self.zip, &path)?;
        Ok(bytes.map(|b| ResourceContent {
            path,
            content: String::from_utf8_lossy(&b).into_owned(),
        }))
    }
}

pub fn process_nav(document: &ResourceContent, section: Epub3Nav) -> Result<Vec<EpubTocEntry>> {
    let dir = parent(&document.path);
    let doc = Document::parse(&document.content, Syntax::Xml);
    let is_section = |e: &Element| {
        e.attributes()
            .any(|(name, value)| name.ends_with("type") && value == section.value())
    };
    let nav = doc.elements().filter(|e| e.is("nav")).find(is_section);
    nav.map_or(Ok(vec![]), |nav| nav_entries(nav, dir.as_deref()))
}

fn nav_entries(element: Element, dir: Option<&str>) -> Result<Vec<EpubTocEntry>> {
    let items = element
        .children()
        .filter(|e| e.is("ol"))
        .flat_map(Element::children)
        .filter(|e| e.is("li"));
    items.filter_map(|li| nav_entry(li, dir).transpose()).collect()
}

fn nav_entry(li: Element, dir: Option<&str>) -> Result<Option<EpubTocEntry>> {
    let is_link = |e: &Element| e.is("a") && e.is_child_of(li);
    let title = li.descendants().find(|e| is_link(e) || e.is("span")).map(Element::text);
    let href = li
        .children()
        .find(|e| e.is("a"))
        .map(|a| target(dir, a.attr("href")))
        .transpose()?;
    let children = nav_entries(li, dir)?;
    Ok(title.map(|title| EpubTocEntry { title, href, children }))
}

pub fn process_ncx(document: &ResourceContent, section: Epub2Nav) -> Result<Vec<EpubTocEntry>> {
    let dir = parent(&document.path);
    let doc = Document::parse(&document.content, Syntax::Xml);
    let (parent, name) = section.levels();
    let points = doc
        .elements()
        .filter(|e| e.is(name) && e.parent().is_some_and(|p| p.is(parent)));
    points
        .filter_map(|e| ncx_entry(e, name, dir.as_deref()).transpose())
        .collect()
}

fn ncx_entry(point: Element, name: &str, dir: Option<&str>) -> Result<Option<EpubTocEntry>> {
    let is_title = |e: &Element| e.is("text") && e.parent().is_some_and(|p| p.is("navLabel"));
    let title = point.descendants().find(is_title).map(Element::text);
    let content = point.descendants().find(|e| e.is("content"));
    let href = content.map(|e| target(dir, e.attr("src"))).transpose()?;
    let children = point.children().filter(|e| e.is(name));
    let children = children
        .filter_map(|e| ncx_entry(e, name, dir).transpose())
        .collect::<Result<_>>()?;
    Ok(title.map(|title| EpubTocEntry { title, href, children }))
}

/// Entries of the guide, which EPUB 2 has instead of landmarks.
pub fn process_opf_guide(opf: &Document, opf_dir: Option<&str>) -> Result<Vec<EpubTocEntry>> {
    let Some(guide) = opf.elements().find(|e| e.is_local("guide")) else {
        return Ok(vec![]);
    };
    let references = guide.descendants().filter(|e| e.is_local("reference"));
    references
        .map(|e| {
            let href = Some(e.attr("href")).filter(|h| !h.trim().is_empty());
            let href = href.map(|h| target(opf_dir, h)).transpose()?;
            Ok(EpubTocEntry {
                title: e.attr("title").to_owned(),
                href,
                children: vec![],
            })
        })
        .collect()
}

fn target(dir: Option<&str>, href: &str) -> Result<String> {
    Ok(normalize_href(dir, &url_decode(href)?))
}
