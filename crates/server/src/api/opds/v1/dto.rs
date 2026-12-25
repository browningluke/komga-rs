//! Ports the package `interfaces.api.opds.v1.dto`, with the XML written by Jackson.
use crate::api::dto::opds_link_rel;
use chrono::NaiveDateTime;
use std::fmt::Write;

const ATOM: &str = "http://www.w3.org/2005/Atom";
const OPDS_PSE: &str = "http://vaemendis.net/opds-pse/ns";
const OPENSEARCH: &str = "http://a9.com/-/spec/opensearch/1.1/";

const NAVIGATION: &str = "application/atom+xml;profile=opds-catalog;kind=navigation";
const ACQUISITION: &str = "application/atom+xml;profile=opds-catalog;kind=acquisition";

/// All dates are already formatted.
pub struct OpdsFeed {
    pub id: String,
    pub title: String,
    pub updated: String,
    pub links: Vec<OpdsLink>,
    pub entries: Vec<OpdsEntry>,
}

pub struct OpdsEntry {
    pub title: String,
    pub updated: String,
    pub id: String,
    pub content: String,
    pub authors: Vec<String>,
    pub links: Vec<OpdsLink>,
}

pub struct OpdsLink {
    pub media_type: String,
    pub rel: &'static str,
    pub href: String,
    pub page_streaming: Option<PageStreaming>,
}

/// For clients which read a book page by page, see <https://github.com/anansi-project/opds-pse>.
pub struct PageStreaming {
    pub count: i32,
    pub last_read: Option<i32>,
    pub last_read_date: Option<NaiveDateTime>,
}

impl OpdsLink {
    fn new(media_type: &str, rel: &'static str, href: String) -> Self {
        OpdsLink {
            media_type: media_type.to_owned(),
            rel,
            href,
            page_streaming: None,
        }
    }

    pub fn navigation(rel: &'static str, href: String) -> Self {
        Self::new(NAVIGATION, rel, href)
    }

    pub fn image(media_type: &str, href: String) -> Self {
        Self::new(media_type, "http://opds-spec.org/image", href)
    }

    pub fn image_thumbnail(media_type: &str, href: String) -> Self {
        Self::new(media_type, "http://opds-spec.org/image/thumbnail", href)
    }

    pub fn file_acquisition(media_type: &str, href: String) -> Self {
        let media_type = match media_type {
            "" => "application/octet-stream",
            media_type => media_type,
        };
        Self::new(media_type, opds_link_rel::ACQUISITION, href)
    }

    pub fn search(href: String) -> Self {
        Self::new("application/opensearchdescription+xml", opds_link_rel::SEARCH, href)
    }

    pub fn alternate(media_type: &str, href: String) -> Self {
        Self::new(media_type, "alternate", href)
    }

    pub fn page_streaming(media_type: &str, href: String, pages: PageStreaming) -> Self {
        OpdsLink {
            page_streaming: Some(pages),
            ..Self::new(media_type, "http://vaemendis.net/opds-pse/stream", href)
        }
    }

    fn write(&self, xml: &mut String) {
        xml.push_str("<link");
        if let Some(pages) = &self.page_streaming {
            // the original writes the properties of the subclass first
            attribute(xml, "href", &self.href);
            attribute(xml, "xmlns:pse", OPDS_PSE);
            attribute(xml, "pse:count", &pages.count.to_string());
            if let Some(page) = pages.last_read {
                attribute(xml, "pse:lastRead", &page.to_string());
            }
            if let Some(date) = pages.last_read_date {
                attribute(xml, "pse:lastReadDate", &date.format("%Y-%m-%dT%H:%M:%SZ").to_string());
            }
        }
        attribute(xml, "type", &self.media_type);
        attribute(xml, "rel", self.rel);
        if self.page_streaming.is_none() {
            attribute(xml, "href", &self.href);
        }
        xml.push_str("/>");
    }
}

impl OpdsEntry {
    pub fn navigation(title: &str, updated: String, id: &str, content: &str, link: OpdsLink) -> Self {
        OpdsEntry {
            title: title.to_owned(),
            updated,
            id: id.to_owned(),
            content: content.to_owned(),
            authors: vec![],
            links: vec![link],
        }
    }

    fn write(&self, xml: &mut String) {
        xml.push_str("<entry>");
        element(xml, "title", &self.title);
        element(xml, "updated", &self.updated);
        element(xml, "id", &self.id);
        element(xml, "content", &self.content.replace('\n', "<br/>"));
        for author in &self.authors {
            xml.push_str("<author>");
            element(xml, "name", author);
            xml.push_str("</author>");
        }
        self.links.iter().for_each(|link| link.write(xml));
        xml.push_str("</entry>");
    }
}

impl OpdsFeed {
    pub fn to_xml(&self) -> String {
        let mut xml = String::from("<feed");
        attribute(&mut xml, "xmlns", ATOM);
        xml.push('>');
        element(&mut xml, "id", &self.id);
        element(&mut xml, "title", &self.title);
        element(&mut xml, "updated", &self.updated);
        xml.push_str("<author>");
        element(&mut xml, "name", "Komga");
        element(&mut xml, "uri", "https://github.com/gotson/komga");
        xml.push_str("</author>");
        self.links.iter().for_each(|link| link.write(&mut xml));
        self.entries.iter().for_each(|entry| entry.write(&mut xml));
        xml.push_str("</feed>");
        xml
    }
}

/// Tells clients how to search.
pub fn open_search_description(template: &str) -> String {
    let mut xml = String::from("<OpenSearchDescription");
    attribute(&mut xml, "xmlns", OPENSEARCH);
    xml.push('>');
    element(&mut xml, "ShortName", "Search");
    element(&mut xml, "Description", "Search for series");
    element(&mut xml, "InputEncoding", "UTF-8");
    element(&mut xml, "OutputEncoding", "UTF-8");
    xml.push_str("<Url");
    attribute(&mut xml, "template", template);
    attribute(&mut xml, "type", ACQUISITION);
    xml.push_str("/></OpenSearchDescription>");
    xml
}

fn element(xml: &mut String, name: &str, text: &str) {
    _ = write!(xml, "<{name}>");
    let mut previous = ']';
    for c in text.chars() {
        match c {
            '&' => xml.push_str("&amp;"),
            '<' => xml.push_str("&lt;"),
            // only where it could be the end of a CDATA section, or at the start
            '>' if previous == ']' => xml.push_str("&gt;"),
            '\t' | '\n' => xml.push(c),
            '\r' | '\u{7f}'..='\u{9f}' | '\u{fffe}' | '\u{ffff}' => _ = write!(xml, "&#x{:x};", c as u32),
            // not allowed in XML, the original fails
            '\0'..='\u{1f}' => {}
            c => xml.push(c),
        }
        previous = c;
    }
    _ = write!(xml, "</{name}>");
}

/// Values are URLs, media types, and numbers.
fn attribute(xml: &mut String, name: &str, value: &str) {
    let value = value.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;");
    _ = write!(xml, " {name}=\"{value}\"");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_escaped_like_in_the_original() {
        for (text, expected) in [
            ("a > b ]]> c \"q\" 'x' <y> &", "a > b ]]&gt; c \"q\" 'x' &lt;y> &amp;"),
            (">x", "&gt;x"),
            ("x]>y", "x]&gt;y"),
            ("]]]>x>", "]]]&gt;x>"),
            ("a>>b", "a>>b"),
            (
                "\r\n\t|\u{7f}|\u{85}|\u{2028}|😀|é",
                "&#xd;\n\t|&#x7f;|&#x85;|\u{2028}|😀|é",
            ),
            ("x\u{fffe}y", "x&#xfffe;y"),
            ("x\u{1}\u{b}y", "xy"),
        ] {
            let mut xml = String::new();
            element(&mut xml, "t", text);
            assert_eq!(xml, format!("<t>{expected}</t>"));
        }
    }

    /// The expected XML comes from the original server.
    #[test]
    fn page_streaming_links() {
        let link = |last_read, last_read_date| {
            let pages = PageStreaming {
                count: 4,
                last_read,
                last_read_date,
            };
            let mut xml = String::new();
            OpdsLink::page_streaming("image/jpeg", "http://komga/{pageNumber}?a&b".into(), pages).write(&mut xml);
            xml
        };
        let start = "<link href=\"http://komga/{pageNumber}?a&amp;b\" xmlns:pse=\"http://vaemendis.net/opds-pse/ns\" \
                     pse:count=\"4\"";
        let end = " type=\"image/jpeg\" rel=\"http://vaemendis.net/opds-pse/stream\"/>";
        assert_eq!(link(None, None), format!("{start}{end}"));
        let date = "2026-12-25T15:21:13.456".parse().ok();
        let last_read = " pse:lastRead=\"2\" pse:lastReadDate=\"2026-12-25T15:21:13Z\"";
        assert_eq!(link(Some(2), date), format!("{start}{last_read}{end}"));
    }

    #[test]
    fn new_lines_of_the_content() {
        let link = OpdsLink::navigation("subsection", "http://komga/x".into());
        let mut xml = String::new();
        OpdsEntry::navigation("t", "now".into(), "1", "cbz - 1 KiB\n\nl1", link).write(&mut xml);
        assert_eq!(
            xml,
            "<entry><title>t</title><updated>now</updated><id>1</id><content>cbz - 1 KiB&lt;br/>&lt;br/>l1</content>\
             <link type=\"application/atom+xml;profile=opds-catalog;kind=navigation\" rel=\"subsection\" \
             href=\"http://komga/x\"/></entry>"
        );
    }
}
