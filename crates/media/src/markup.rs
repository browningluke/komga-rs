//! A small tree for XML and HTML which accepts any input, because many books are not well-formed.
//! Names of elements and attributes are compared without case. Entities of HTML are known in XML too.
use encoding_rs::{Encoding, UTF_8};
use komga_core::text::equals_ignore_case;
use std::borrow::Cow;

/// Deeper elements are added to the last allowed level.
const MAX_DEPTH: usize = 512;
/// Elements, attributes, and texts. Each needs about 100 bytes, but can be a single character in the document. What
/// follows is ignored.
const MAX_ITEMS: usize = 2_000_000;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Syntax {
    Xml,
    /// Only suitable to look for elements: their nesting is not corrected like a browser would.
    Html,
}

/// Elements are in document order.
#[derive(Debug, Default)]
pub struct Document {
    nodes: Vec<Node>,
}

#[derive(Debug, Default)]
struct Node {
    name: String,
    attributes: Vec<(String, String)>,
    parent: Option<usize>,
    /// Index after the last descendant.
    end: usize,
    content: Vec<Content>,
    start_tag_end: usize,
}

#[derive(Debug)]
enum Content {
    Element(usize),
    Text(String),
    CData(String),
}

#[derive(Clone, Copy, Debug)]
pub struct Element<'a> {
    document: &'a Document,
    index: usize,
}

impl Document {
    /// Uses the byte order mark or the declared encoding, or else UTF-8.
    pub fn parse_bytes(data: &[u8], syntax: Syntax) -> Self {
        Self::parse(&decode(data), syntax)
    }

    pub fn parse(text: &str, syntax: Syntax) -> Self {
        let mut parser = Parser {
            text,
            position: 0,
            syntax,
            document: Document::default(),
            open: vec![],
            items: 0,
        };
        parser.run();
        parser.document
    }

    pub fn elements(&self) -> impl Iterator<Item = Element<'_>> {
        (0..self.nodes.len()).map(|index| Element { document: self, index })
    }

    /// Elements named `name`, directly inside of one named `parent`. Namespace prefixes are ignored.
    pub fn select_children(&self, parent: &str, name: &str) -> impl Iterator<Item = Element<'_>> {
        self.elements()
            .filter(move |e| e.is_local(name) && e.parent().is_some_and(|p| p.is_local(parent)))
    }
}

impl<'a> Element<'a> {
    fn node(self) -> &'a Node {
        &self.document.nodes[self.index]
    }

    /// Compares the whole name, with the prefix.
    pub fn is(self, name: &str) -> bool {
        self.node().name.eq_ignore_ascii_case(name)
    }

    /// Compares the name without the prefix.
    pub fn is_local(self, name: &str) -> bool {
        let own = &self.node().name;
        own.rsplit_once(':')
            .map_or(own.as_str(), |(_, local)| local)
            .eq_ignore_ascii_case(name)
    }

    pub fn attributes(self) -> impl Iterator<Item = (&'a str, &'a str)> {
        self.node()
            .attributes
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
    }

    pub fn attribute(self, name: &str) -> Option<&'a str> {
        self.attributes()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    }

    /// Empty if the attribute doesn't exist.
    pub fn attr(self, name: &str) -> &'a str {
        self.attribute(name).unwrap_or_default()
    }

    /// Same as `[name=value]` in the selectors of jsoup.
    pub fn attr_is(self, name: &str, value: &str) -> bool {
        self.attribute(name).is_some_and(|v| equals_ignore_case(v, value))
    }

    pub fn has_class(self, name: &str) -> bool {
        self.attr("class")
            .split_ascii_whitespace()
            .any(|c| c.eq_ignore_ascii_case(name))
    }

    pub fn parent(self) -> Option<Element<'a>> {
        self.node().parent.map(|index| Element { index, ..self })
    }

    pub fn is_child_of(self, other: Element) -> bool {
        self.node().parent == Some(other.index)
    }

    pub fn children(self) -> impl Iterator<Item = Element<'a>> {
        self.node().content.iter().filter_map(move |c| match c {
            Content::Element(index) => Some(Element { index: *index, ..self }),
            _ => None,
        })
    }

    pub fn descendants(self) -> impl Iterator<Item = Element<'a>> {
        (self.index + 1..self.node().end).map(move |index| Element { index, ..self })
    }

    /// Position after the start tag, in UTF-16 code units.
    pub fn start_tag_end(self) -> usize {
        self.node().start_tag_end
    }

    /// Text of the element and its descendants, with collapsed whitespace.
    pub fn text(self) -> String {
        let mut out = String::new();
        self.append_text(&mut out);
        out.trim_matches(is_space).to_owned()
    }

    fn append_escaped_text(self, out: &mut String) {
        for content in &self.node().content {
            match content {
                Content::Element(index) => Element { index: *index, ..self }.append_escaped_text(out),
                Content::Text(text) | Content::CData(text) => {
                    for c in text.chars() {
                        match c {
                            '&' => out.push_str("&amp;"),
                            '<' => out.push_str("&lt;"),
                            '>' => out.push_str("&gt;"),
                            '\u{a0}' => out.push_str("&nbsp;"),
                            c if !is_space(c) => out.push(c),
                            _ if out.is_empty() || out.ends_with(' ') => {}
                            _ => out.push(' '),
                        }
                    }
                }
            }
        }
    }

    fn append_text(self, out: &mut String) {
        for content in &self.node().content {
            match content {
                Content::CData(text) => out.push_str(text),
                Content::Text(text) => {
                    // zero width space and soft hyphen are invisible
                    for c in text.chars().filter(|c| !matches!(c, '\u{200b}' | '\u{ad}')) {
                        match is_space(c) || c == '\u{a0}' {
                            true if out.ends_with(' ') || out.is_empty() => {}
                            true => out.push(' '),
                            false => out.push(c),
                        }
                    }
                }
                Content::Element(index) => {
                    let child = Element { index: *index, ..self };
                    if child.is("br") && !out.is_empty() && !out.ends_with(' ') {
                        out.push(' ');
                    }
                    child.append_text(out);
                }
            }
        }
    }
}

/// Removes all tags. The result is still HTML, where special characters are escaped.
/// Same as `Jsoup.clean(html, Safelist.none())`.
pub fn clean(html: &str) -> String {
    // the name can't be closed by accident
    let document = Document::parse(&format!("<clean->{html}"), Syntax::Html);
    let mut out = String::new();
    if let Some(root) = document.elements().next() {
        root.append_escaped_text(&mut out);
    }
    out.truncate(out.trim_end_matches(' ').len());
    out
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\x0c' | '\r')
}

fn decode(data: &[u8]) -> Cow<'_, str> {
    if Encoding::for_bom(data).is_some() {
        return UTF_8.decode(data).0;
    }
    let start = String::from_utf8_lossy(&data[..data.len().min(1024)]).to_ascii_lowercase();
    let declared = ["encoding=", "charset="].iter().find_map(|key| {
        let value = start.split_once(key)?.1.trim_start_matches(['"', '\'', ' ']);
        let end = value
            .find(|c: char| !c.is_ascii_alphanumeric() && !"-_:.".contains(c))
            .unwrap_or(value.len());
        Encoding::for_label(&value.as_bytes()[..end])
    });
    // what is readable as ASCII can't be UTF-16, whatever it says
    let encoding = declared.filter(|e| e.is_ascii_compatible()).unwrap_or(UTF_8);
    encoding.decode_without_bom_handling(data).0
}

struct Parser<'a> {
    text: &'a str,
    position: usize,
    syntax: Syntax,
    document: Document,
    /// Elements which are not closed yet.
    open: Vec<usize>,
    items: usize,
}

impl<'a> Parser<'a> {
    fn run(&mut self) {
        let mut utf16 = Utf16Position::default();
        while let Some(start) = self.text[self.position..].find('<').map(|i| self.position + i) {
            if self.items >= MAX_ITEMS {
                tracing::warn!("Document has too many elements, ignoring the rest");
                self.position = self.text.len();
                break;
            }
            let rest = &self.text[start..];
            let next = rest.as_bytes().get(1).copied().unwrap_or(0);
            let is_close = next == b'/' && rest.as_bytes().get(2).is_some_and(u8::is_ascii_alphabetic);
            if !(next.is_ascii_alphabetic() || is_close || matches!(next, b'!' | b'?')) {
                // not a tag
                self.add_text(start + 1);
                continue;
            }
            self.add_text(start);
            if let Some(comment) = rest.strip_prefix("<!--") {
                self.skip(comment, "-->");
            } else if let Some(data) = rest.strip_prefix("<![CDATA[").filter(|_| self.syntax == Syntax::Xml) {
                let text = data.split("]]>").next().unwrap_or_default();
                self.add(Content::CData(text.to_owned()));
                self.skip(data, "]]>");
            } else if matches!(next, b'!' | b'?') {
                self.skip(rest, ">");
            } else if is_close {
                let name = &rest[2..];
                self.close(&name[..name.find(ends_name).unwrap_or(name.len())]);
                self.skip(rest, ">");
            } else {
                self.open_tag(&mut utf16);
            }
        }
        self.add_text(self.text.len());
        while let Some(index) = self.open.pop() {
            self.document.nodes[index].end = self.document.nodes.len();
        }
    }

    /// Continues after `end`, or at the end of the document. `rest` is a suffix of the document.
    fn skip(&mut self, rest: &str, end: &str) {
        let offset = self.text.len() - rest.len();
        self.position = rest.find(end).map_or(self.text.len(), |i| offset + i + end.len());
    }

    fn add_text(&mut self, end: usize) {
        if self.position < end {
            let text = html_escape::decode_html_entities(&self.text[self.position..end]).into_owned();
            self.add(Content::Text(text));
            self.position = end;
        }
    }

    /// Text outside of the root element is dropped.
    fn add(&mut self, content: Content) {
        self.items += 1;
        if let Some(parent) = self.open.last() {
            self.document.nodes[*parent].content.push(content);
        }
    }

    fn close(&mut self, name: &str) {
        let is_same = |index: &usize| self.document.nodes[*index].name.eq_ignore_ascii_case(name);
        if let Some(depth) = self.open.iter().rposition(is_same) {
            for index in self.open.drain(depth..) {
                self.document.nodes[index].end = self.document.nodes.len();
            }
        }
    }

    fn open_tag(&mut self, utf16: &mut Utf16Position) {
        let text = self.text;
        let bytes = text.as_bytes();
        let find = |from: usize, end: fn(char) -> bool| text[from..].find(end).map_or(text.len(), |i| from + i);
        let mut at = find(self.position + 1, ends_name);
        let name = &text[self.position + 1..at];
        let mut attributes = vec![];
        let mut is_empty = false;
        loop {
            at = find(at, |c| !is_space(c));
            match bytes.get(at) {
                // tags which are cut are ignored
                None => {
                    self.position = text.len();
                    return;
                }
                Some(b'>') => {
                    at += 1;
                    break;
                }
                Some(b'/') => {
                    at += 1;
                    is_empty = bytes.get(at) == Some(&b'>');
                    continue;
                }
                _ => {}
            }
            // a name can start with an equal sign
            let first_len = text[at..].chars().next().map_or(1, char::len_utf8);
            let name_end = find(at + first_len, |c| ends_name(c) || c == '=');
            let name = &text[at..name_end];
            at = find(name_end, |c| !is_space(c));
            let mut value = "";
            if bytes.get(at) == Some(&b'=') {
                at = find(at + 1, |c| !is_space(c));
                if let Some(quote @ (b'"' | b'\'')) = bytes.get(at) {
                    let end = find(at + 1, if *quote == b'"' { |c| c == '"' } else { |c| c == '\'' });
                    value = &text[at + 1..end];
                    at = (end + 1).min(text.len());
                } else {
                    let end = find(at, |c| is_space(c) || c == '>');
                    value = &text[at..end];
                    at = end;
                }
            }
            if self.items < MAX_ITEMS {
                self.items += 1;
                attributes.push((name.to_owned(), html_escape::decode_html_entities(value).into_owned()));
            }
        }

        self.position = at;
        let index = self.document.nodes.len();
        self.add(Content::Element(index));
        self.document.nodes.push(Node {
            name: name.to_owned(),
            attributes,
            parent: self.open.last().copied(),
            end: index + 1,
            content: vec![],
            start_tag_end: utf16.advance(text, at),
        });
        let is_raw = [
            "script", "style", "title", "textarea", "xmp", "iframe", "noembed", "noframes",
        ];
        if self.syntax == Syntax::Html && is_raw.iter().any(|raw| raw.eq_ignore_ascii_case(name)) {
            // no tags inside of these
            self.position = find_end_tag(text, at, name);
        } else if !is_empty && self.open.len() < MAX_DEPTH {
            self.open.push(index);
        }
    }
}

fn ends_name(c: char) -> bool {
    is_space(c) || matches!(c, '/' | '>')
}

fn find_end_tag(text: &str, from: usize, name: &str) -> usize {
    let is_end = |at: &usize| {
        text.as_bytes()[at + 2..]
            .get(..name.len())
            .is_some_and(|n| n.eq_ignore_ascii_case(name.as_bytes()))
    };
    text[from..]
        .match_indices("</")
        .map(|(i, _)| from + i)
        .find(is_end)
        .unwrap_or(text.len())
}

/// Converts positions, which have to increase.
#[derive(Default)]
struct Utf16Position {
    utf8: usize,
    utf16: usize,
}

impl Utf16Position {
    fn advance(&mut self, text: &str, position: usize) -> usize {
        self.utf16 += text[self.utf8..position].encode_utf16().count();
        self.utf8 = position;
        self.utf16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(xml: &str) -> String {
        Document::parse(xml, Syntax::Xml).elements().next().unwrap().text()
    }

    #[test]
    fn text_is_normalized() {
        assert_eq!(text("<a>x<p>y</p>z</a>"), "xyz");
        assert_eq!(text("<a>x<br/>y</a>"), "x y");
        assert_eq!(text("<a> x \n\t y&nbsp;&nbsp;z\u{200b}\u{ad}w </a>"), "x y zw");
        assert_eq!(text("<a>x<![CDATA[ a  b ]]>y</a>"), "x a  b y");
        assert_eq!(text("<a>&lt;&copy; &#65;&#x42; &bogus;</a>"), "<\u{a9} AB &bogus;");
        assert_eq!(text("<a>1 < 2 <3 </b> 4</a>"), "1 < 2 <3 4");
        assert_eq!(text("<a>x <!-- c --> y<?pi z?></a>"), "x y");
    }

    /// Results taken from jsoup.
    #[test]
    fn cleaned_html() {
        for (html, expected) in [
            ("<p>a</p><p>b</p>", "ab"),
            ("<p>a</p>\n\n<p>b</p>", "a b"),
            ("a<br/>b<br/> c", "ab c"),
            (" a  b ", "a b"),
            ("a & b &amp; c", "a &amp; b &amp; c"),
            ("&lt;b&gt;x", "&lt;b&gt;x"),
            ("1<2", "1&lt;2"),
            ("<p>a&nbsp;</p>", "a&nbsp;"),
            ("<script>x</script>y<style>z</style>", "y"),
            ("a<!-- c -->b", "ab"),
            ("</p></div>a", "a"),
            ("&#8217;x&hellip; \"q\"", "\u{2019}x\u{2026} \"q\""),
            ("", ""),
        ] {
            assert_eq!(clean(html), expected, "{html}");
        }
    }

    #[test]
    fn attributes() {
        let document = Document::parse("<t a='1' A=2 b c=\"x&amp;y\" d=a/b/ e = 'q' />", Syntax::Xml);
        let element = document.elements().next().unwrap();
        let attributes: Vec<_> = element.attributes().collect();
        assert_eq!(
            attributes,
            [
                ("a", "1"),
                ("A", "2"),
                ("b", ""),
                ("c", "x&y"),
                ("d", "a/b/"),
                ("e", "q")
            ]
        );
        assert_eq!(element.attribute("D"), Some("a/b/"));
        assert_eq!(element.attribute("z"), None);
    }

    #[test]
    fn broken_nesting() {
        let document = Document::parse("<r><a><b></a><c/></x><d>", Syntax::Xml);
        let names: Vec<_> = document
            .elements()
            .map(|e| (e.node().name.as_str(), e.children().count()))
            .collect();
        assert_eq!(names, [("r", 3), ("a", 1), ("b", 0), ("c", 0), ("d", 0)]);
        assert_eq!(document.elements().next().unwrap().descendants().count(), 4);
        for cut in [
            "<",
            "</",
            "<a",
            "<a b",
            "<a b=",
            "<a b='",
            "<!--",
            "<![CDATA[",
            "<a>&",
            "</a",
            "<a =>",
        ] {
            Document::parse(cut, Syntax::Xml);
            Document::parse(cut, Syntax::Html);
        }
    }

    #[test]
    fn deep_nesting_does_not_overflow() {
        let document = Document::parse(&"<a>".repeat(200_000), Syntax::Xml);
        assert_eq!(document.elements().next().unwrap().text(), "");
    }

    #[test]
    fn html_scripts_have_no_tags() {
        let document = Document::parse("<p>\u{1f600}<script>if (a <b) '</p>'</SCRIPT><i>", Syntax::Html);
        let elements: Vec<_> = document
            .elements()
            .map(|e| (e.node().name.as_str(), e.start_tag_end()))
            .collect();
        assert_eq!(elements, [("p", 3), ("script", 13), ("i", 41)]);
    }

    #[test]
    fn encodings() {
        let name = |data: &[u8]| {
            Document::parse_bytes(data, Syntax::Xml)
                .elements()
                .next()
                .unwrap()
                .text()
        };
        assert_eq!(
            name(b"<?xml version='1.0' encoding='iso-8859-1'?><a>\xe9</a>"),
            "\u{e9}"
        );
        assert_eq!(
            name("<?xml version='1.0' encoding='utf-16'?><a>\u{e9}</a>".as_bytes()),
            "\u{e9}"
        );
        assert_eq!(name(b"\xef\xbb\xbf<a>\xc3\xa9</a>"), "\u{e9}");
        assert_eq!(name(b"\xff\xfe<\0a\0>\0\xe9\0<\0/\0a\0>\0"), "\u{e9}");
    }
}
