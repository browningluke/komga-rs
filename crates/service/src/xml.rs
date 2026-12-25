//! Reads XML files into objects like Jackson's `XmlMapper` with Woodstox: documents must be well-formed, attributes
//! are the same as child elements, and unknown names are ignored.
use encoding_rs::{Encoding, UTF_8, UTF_16BE, UTF_16LE};
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::ResolveResult;
use quick_xml::{NsReader, XmlVersion};
use regex::bytes::Regex;
use std::borrow::Cow;
use std::sync::LazyLock;

type Result<T> = std::result::Result<T, String>;

const MAX_DEPTH: usize = 1000;
/// Metadata files are small, even with a description of each page. These limits only protect the memory: an element with
/// 4 characters needs more than 100 bytes.
pub const MAX_SIZE: usize = 10 << 20;
const MAX_ELEMENTS: usize = 500_000;
/// Of one element. Each one is compared with all the others.
const MAX_ATTRIBUTES: usize = 1000;

const SCHEMA_INSTANCE: &str = "http://www.w3.org/2001/XMLSchema-instance";

/// Names have no namespace.
#[derive(Debug, Default)]
pub struct Element {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<Element>,
    /// Texts between child elements. The last one is the value of an element which has both.
    text: String,
    is_nil: bool,
    /// There is text which is not blank before a child element.
    has_text_before_child: bool,
    has_text_after_children: bool,
}

/// What a property is made from.
#[derive(Clone, Copy)]
pub enum Node<'a> {
    Attribute(&'a str),
    Element(&'a Element),
}

impl Node<'_> {
    /// None for `xsi:nil`.
    fn text(&self) -> Option<&str> {
        match self {
            Node::Attribute(value) => Some(value),
            Node::Element(element) if element.is_nil => None,
            Node::Element(element) => Some(&element.text),
        }
    }
}

/// A value which can be a property of an object.
pub trait FromXml: Sized {
    fn from_xml(node: Node) -> Result<Option<Self>>;
}

impl FromXml for String {
    fn from_xml(node: Node) -> Result<Option<Self>> {
        Ok(node.text().map(str::to_owned))
    }
}

impl FromXml for i32 {
    fn from_xml(node: Node) -> Result<Option<Self>> {
        let text = komga_core::text::java_trim(node.text().unwrap_or_default());
        if text.is_empty() || text == "null" {
            return Ok(None);
        }
        let number = komga_core::text::to_int_or_null(text);
        number.map(Some).ok_or_else(|| format!("not a valid integer: {text}"))
    }
}

/// Objects in a wrapper element. Names of the inner elements don't matter.
impl<T: FromXml + Default> FromXml for Vec<T> {
    fn from_xml(node: Node) -> Result<Option<Self>> {
        let element = match node {
            Node::Element(element) => element,
            Node::Attribute(value) if value.trim().is_empty() => return Ok(Some(vec![])),
            Node::Attribute(_) => return Err("not a list".to_owned()),
        };
        let is_text = element.children.is_empty() && !element.text.trim().is_empty();
        if is_text || element.has_text_after_children {
            return Err("unexpected text in a list".to_owned());
        }
        // a text before an element counts as an empty object
        let mut values: Vec<T> = element.has_text_before_child.then(T::default).into_iter().collect();
        for child in &element.children {
            values.push(T::from_xml(Node::Element(child))?.unwrap_or_default());
        }
        Ok(Some(values))
    }
}

/// Declares an object with the name of each property. If a property is repeated, the last one wins.
macro_rules! xml_object {
    ($(#[$m:meta])* $name:ident { $($field:ident: $type:ty = $property:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Clone, Debug, Default, PartialEq)]
        pub struct $name { $(pub $field: Option<$type>),+ }

        impl $name {
            pub fn parse(xml: &[u8]) -> std::result::Result<Option<Self>, String> {
                $crate::xml::parse(xml)?.into_object(Self::from_element)
            }

            fn from_element(element: &$crate::xml::Element) -> std::result::Result<Self, String> {
                let mut object = Self::default();
                for (name, node) in element.properties() {
                    match name {
                        $($property => {
                            let value = $crate::xml::FromXml::from_xml(node);
                            object.$field = value.map_err(|e| format!("{}: {e}", $property))?;
                        })+
                        _ => {}
                    }
                }
                Ok(object)
            }
        }
    };
}
pub(crate) use xml_object;

impl Element {
    pub fn properties(&self) -> impl Iterator<Item = (&str, Node<'_>)> {
        let attributes = self.attributes.iter().map(|(n, v)| (n.as_str(), Node::Attribute(v)));
        attributes.chain(self.children.iter().map(|e| (e.name.as_str(), Node::Element(e))))
    }

    /// None for `xsi:nil`.
    pub fn into_object<T>(self, f: impl FnOnce(&Element) -> Result<T>) -> Result<Option<T>> {
        if self.is_nil { Ok(None) } else { f(&self).map(Some) }
    }

    /// For objects inside of lists, which can't be a text.
    pub fn is_plain_text(&self) -> bool {
        self.attributes.is_empty() && self.children.is_empty() && !self.text.trim().is_empty()
    }
}

/// Reads until the end of the root element. What follows is not checked.
pub fn parse(data: &[u8]) -> Result<Element> {
    if data.len() > MAX_SIZE {
        return Err("document is too big".to_owned());
    }
    let text = decode(data)?;
    let mut reader = NsReader::from_str(&text);
    reader.config_mut().check_comments = true;
    let mut version = XmlVersion::Implicit1_0;
    let mut open: Vec<Element> = vec![];
    let mut pending = String::new();
    let mut is_first = true;
    let mut count = 0;
    loop {
        let event = reader.read_event().map_err(|e| e.to_string())?;
        let is_empty = matches!(event, Event::Empty(_));
        match event {
            Event::Decl(declaration) if is_first => {
                if declaration.version().is_ok_and(|v| v == "1.1") {
                    version = XmlVersion::Explicit1_1;
                }
            }
            Event::Decl(_) => return Err("the XML declaration must be at the start".to_owned()),
            Event::PI(pi) => {
                let target = pi.target();
                check_name(target)?;
                check_chars(&pi)?;
                if target.eq_ignore_ascii_case("xml")
                    || !(pi.content().is_empty() || pi.content().starts_with(is_space))
                {
                    return Err(format!("invalid processing instruction: {target}"));
                }
            }
            Event::Start(tag) | Event::Empty(tag) => {
                if open.len() >= MAX_DEPTH {
                    return Err("too many nested elements".to_owned());
                }
                count += 1;
                if count > MAX_ELEMENTS {
                    return Err("too many elements".to_owned());
                }
                if let Some(parent) = open.last_mut() {
                    parent.has_text_before_child |= !pending.trim().is_empty();
                    parent.set_text(&mut pending, false);
                }
                open.push(start_element(&reader, &tag, version)?);
                if is_empty && let Some(root) = close(&mut open, &mut pending) {
                    return Ok(root);
                }
            }
            Event::End(_) => {
                if let Some(root) = close(&mut open, &mut pending) {
                    return Ok(root);
                }
            }
            Event::Text(text) => {
                if open.is_empty() && !text.trim_matches(is_space).is_empty() {
                    return Err("text outside of the root element".to_owned());
                }
                if text.contains("]]>") {
                    return Err("]]> is not allowed in text".to_owned());
                }
                check_chars(&text)?;
                pending.push_str(&text.xml_content(version));
            }
            Event::CData(text) if !open.is_empty() => {
                check_chars(&text)?;
                pending.push_str(&text.xml_content(version));
            }
            Event::GeneralRef(entity) if !open.is_empty() => {
                pending.push(resolve_entity(&entity, version)?);
            }
            Event::CData(_) | Event::GeneralRef(_) => return Err("text outside of the root element".to_owned()),
            Event::Eof => return Err("unexpected end of the document".to_owned()),
            Event::Comment(text) => check_chars(&text)?,
            Event::DocType(_) => {}
        }
        is_first = false;
    }
}

impl Element {
    /// Blank text around child elements doesn't count.
    fn set_text(&mut self, pending: &mut String, is_leaf: bool) {
        let text = std::mem::take(pending);
        if is_leaf || !text.trim().is_empty() {
            self.text = text;
        }
    }
}

/// Returns the root when it is closed.
fn close(open: &mut Vec<Element>, pending: &mut String) -> Option<Element> {
    let mut element = open.pop()?;
    let is_leaf = element.children.is_empty();
    element.has_text_after_children = !is_leaf && !pending.trim().is_empty();
    element.set_text(pending, is_leaf);
    match open.last_mut() {
        Some(parent) => parent.children.push(element),
        None => return Some(element),
    }
    None
}

fn start_element(reader: &NsReader<&[u8]>, tag: &BytesStart, version: XmlVersion) -> Result<Element> {
    check_name(tag.name().as_ref())?;
    if let ResolveResult::Unknown(prefix) = reader.resolver().resolve_element(tag.name()).0 {
        return Err(format!("undeclared prefix: {prefix}"));
    }
    let mut element = Element {
        name: tag.local_name().as_ref().to_owned(),
        ..Default::default()
    };
    let raw = tag.attributes_raw();
    let mut end = 0;
    for (count, attribute) in tag.attributes().enumerate() {
        if count >= MAX_ATTRIBUTES {
            return Err("too many attributes".to_owned());
        }
        let attribute = attribute.map_err(|e| e.to_string())?;
        let name = attribute.key.as_ref();
        check_name(name)?;
        // attributes must be separated by spaces
        let start = raw[end..].find(name).map_or(end, |i| end + i);
        if !raw[..start].ends_with(is_space) {
            return Err("missing space before an attribute".to_owned());
        }
        end = raw[start + name.len()..]
            .find(attribute.value.as_ref())
            .map_or(raw.len(), |i| start + name.len() + i + attribute.value.len());
        if attribute.value.contains('<') {
            return Err("< is not allowed in an attribute".to_owned());
        }
        check_chars(&attribute.value)?;
        let value = attribute.normalized_value(version).map_err(|e| e.to_string())?;
        if attribute.key.as_namespace_binding().is_some() {
            continue;
        }
        let (namespace, local_name) = reader.resolver().resolve_attribute(attribute.key);
        match namespace {
            ResolveResult::Unknown(prefix) => return Err(format!("undeclared prefix: {prefix}")),
            ResolveResult::Bound(n) if n.as_ref() == SCHEMA_INSTANCE && local_name.as_ref() == "nil" => {
                element.is_nil = value.trim() == "true";
            }
            _ => element
                .attributes
                .push((local_name.as_ref().to_owned(), value.into_owned())),
        }
    }
    Ok(element)
}

fn resolve_entity(entity: &quick_xml::events::BytesRef, version: XmlVersion) -> Result<char> {
    let character = entity.resolve_char_ref().map_err(|e| e.to_string())?;
    if let Some(c) = character {
        let is_allowed = is_valid_char(c) || (version == XmlVersion::Explicit1_1 && ('\u{1}'..' ').contains(&c));
        return if is_allowed {
            Ok(c)
        } else {
            Err(format!("invalid character: {:x}", u32::from(c)))
        };
    }
    match entity.as_ref() {
        "lt" => Ok('<'),
        "gt" => Ok('>'),
        "amp" => Ok('&'),
        "apos" => Ok('\''),
        "quot" => Ok('"'),
        name => Err(format!("undeclared entity: {name}")),
    }
}

fn check_name(name: &str) -> Result<()> {
    let is_start = |c: char| c == '_' || c.is_alphabetic();
    let is_part = |c: char| is_start(c) || c.is_numeric() || matches!(c, '-' | '.' | '\u{b7}' | '\u{300}'..='\u{36f}');
    let parts: Vec<&str> = name.split(':').collect();
    if parts.len() <= 2 && parts.iter().all(|p| p.starts_with(is_start) && p.chars().all(is_part)) {
        Ok(())
    } else {
        Err(format!("invalid name: {name}"))
    }
}

fn check_chars(text: &str) -> Result<()> {
    match text.chars().find(|c| !is_valid_char(*c)) {
        Some(c) => Err(format!("invalid character: {:x}", u32::from(c))),
        None => Ok(()),
    }
}

fn is_valid_char(c: char) -> bool {
    (c >= ' ' || is_space(c)) && !matches!(c, '\u{fffe}' | '\u{ffff}')
}

fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\n' | '\r')
}

/// Uses the byte order mark, or else the declared encoding.
fn decode(data: &[u8]) -> Result<Cow<'_, str>> {
    let utf16 = match data {
        [0xff, 0xfe, ..] | [b'<', 0, ..] => Some(UTF_16LE),
        [0xfe, 0xff, ..] | [0, b'<', ..] => Some(UTF_16BE),
        _ => None,
    };
    if let Some(encoding) = utf16 {
        return Ok(encoding.decode(data).0);
    }
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    let encoding = declared_encoding(data)?;
    if encoding == "iso-8859-1" {
        return Ok(data.iter().map(|b| char::from(*b)).collect::<String>().into());
    }
    let is_ascii = encoding == "us-ascii";
    let encoding = Encoding::for_label(encoding.as_bytes()).ok_or_else(|| format!("unknown encoding: {encoding}"))?;
    if is_ascii || encoding == UTF_8 {
        // Stops at the first error, which is only one if it is before the end of the root element.
        let valid = data.utf8_chunks().next().map_or("", |chunk| chunk.valid());
        let end = if is_ascii {
            valid.find(|c: char| !c.is_ascii())
        } else {
            None
        };
        return Ok(valid[..end.unwrap_or(valid.len())].into());
    }
    if encoding == UTF_16LE || encoding == UTF_16BE {
        return Err("the document is not in UTF-16".to_owned());
    }
    Ok(encoding.decode_without_bom_handling(data).0)
}

static DECLARATION: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r#"(?x-u)^<\?xml \s+ version \s*=\s* (?:"1\.[01]"|'1\.[01]')
        (?: \s+ encoding \s*=\s* (?:"(?P<double>[a-zA-Z][\w.:-]*)"|'(?P<single>[a-zA-Z][\w.:-]*)') )?
        (?: \s+ standalone \s*=\s* (?:"(?:yes|no)"|'(?:yes|no)') )? \s* \?>"#,
    )
    .ok()
});

/// Fails if there is a declaration which is not valid.
fn declared_encoding(data: &[u8]) -> Result<String> {
    let has_declaration = data
        .strip_prefix(b"<?xml")
        .and_then(|d| d.first())
        .is_some_and(u8::is_ascii_whitespace);
    if !has_declaration {
        return Ok("utf-8".to_owned());
    }
    let captures = DECLARATION
        .as_ref()
        .and_then(|r| r.captures(data))
        .ok_or("invalid XML declaration")?;
    let encoding = captures.name("double").or(captures.name("single"));
    let encoding = encoding.map(|e| String::from_utf8_lossy(e.as_bytes()).to_ascii_lowercase());
    Ok(encoding.unwrap_or_else(|| "utf-8".to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    xml_object! { Root { text: String = "Text", number: i32 = "Number", list: Vec<Item> = "List" } }
    xml_object! { Item { a: String = "a" } }

    impl FromXml for Item {
        fn from_xml(node: Node) -> Result<Option<Self>> {
            match node {
                Node::Element(e) if e.is_plain_text() => Err("text".to_owned()),
                Node::Element(e) => Item::from_element(e).map(Some),
                Node::Attribute(_) => Ok(None),
            }
        }
    }

    fn text(xml: &str) -> Option<String> {
        Root::parse(xml.as_bytes()).unwrap().and_then(|r| r.text)
    }

    /// All results of these tests were taken from the original.
    #[test]
    fn texts() {
        for (xml, expected) in [
            ("<r><Text>a &lt;&#65;&#x42;</Text></r>", Some("a <AB")),
            ("<r><Text> a\r\nb\rc </Text></r>", Some(" a\nb\nc ")),
            (
                "<r><Text>a<![CDATA[ & ]]>b<!-- c -->d<?e f?></Text></r>",
                Some("a & bd"),
            ),
            ("<r><Text/></r>", Some("")),
            ("<r><Text>a</Text><Text>b</Text></r>", Some("b")),
            ("<r Text='a\n b&#10;c'/>", Some("a  b\nc")),
            ("<r><Text x='1'>a</Text></r>", Some("a")),
            ("<r><Text>a<b>x</b>c</Text></r>", Some("c")),
            ("<r><Text>a<b>x</b> </Text></r>", Some("a")),
            ("<r><Text><b>x</b></Text></r>", Some("")),
            ("<n:r xmlns:n='u'><n:Text>a</n:Text></n:r> garbage", Some("a")),
            ("<r><text>a</text></r>", None),
            ("<r>a</r>", None),
            (
                "<r xmlns:i='http://www.w3.org/2001/XMLSchema-instance'><Text i:nil='true'>a</Text></r>",
                None,
            ),
            (
                "<r xmlns:i='http://www.w3.org/2001/XMLSchema-instance' i:nil='true'/>",
                None,
            ),
            (
                "<?xml version='1.0' encoding='UTF-8' standalone='yes'?><!DOCTYPE r><r Text='a'/>",
                Some("a"),
            ),
            ("<?xml version='1.1'?><r><Text>&#1;</Text></r>", Some("\u{1}")),
        ] {
            assert_eq!(text(xml).as_deref(), expected, "{xml}");
        }
        assert_eq!(Item::parse(b"<i/>").unwrap().unwrap().a, None);
    }

    #[test]
    fn numbers() {
        let number =
            |text: &str| Root::parse(format!("<r><Number>{text}</Number></r>").as_bytes()).map(|r| r.unwrap().number);
        for (text, expected) in [
            ("12", Some(12)),
            ("\n+12 ", Some(12)),
            ("-1", Some(-1)),
            ("１２", Some(12)),
            (" ", None),
            ("null", None),
        ] {
            assert_eq!(number(text), Ok(expected), "{text}");
        }
        for text in ["a", "12.0", "1,000", "2147483648", "\u{a0}12"] {
            assert!(number(text).is_err(), "{text}");
        }
    }

    #[test]
    fn lists() {
        let list = |list: &str| {
            let root = Root::parse(format!("<r>{list}</r>").as_bytes())?;
            Ok::<_, String>(
                root.unwrap()
                    .list
                    .map(|l| l.into_iter().map(|i| i.a.unwrap_or_default()).collect::<Vec<_>>()),
            )
        };
        for (xml, expected) in [
            ("<List/>", &[][..]),
            ("<List x='1'> </List>", &[]),
            ("<List><i a='1'/> <j><a>2</a></j></List>", &["1", "2"]),
            ("<List a='x'><i a='1'/></List>", &["1"]),
            ("<List><i/></List>", &[""]),
            ("<List>x<i a='1'/></List>", &["", "1"]),
            ("<List><i a='1'/></List><List><i a='2'/></List>", &["2"]),
        ] {
            assert_eq!(list(xml).unwrap().unwrap(), expected, "{xml}");
        }
        for xml in [
            "<List>x</List>",
            "<List a='1'>x</List>",
            "<List><i a='1'/>x</List>",
            "<List><i>x</i></List>",
        ] {
            assert!(list(xml).is_err(), "{xml}");
        }
    }

    #[test]
    fn invalid_documents() {
        for xml in [
            "",
            "  ",
            "a<r/>",
            "<r>",
            "<r></s>",
            "<r><a></r>",
            "<r>&nbsp;</r>",
            "<r>a & b</r>",
            "<r>&#0;</r>",
            "<r>&#1;</r>",
            "<r>\u{1}</r>",
            "<r>]]></r>",
            "<r a=1/>",
            "<r a/>",
            "<r a='1' a='2'/>",
            "<r a='1'b='2'/>",
            "<r a='<'/>",
            "<r n:a='1'/>",
            "<n:r/>",
            "<a:b:c/>",
            "< r/>",
            "<1r/>",
            "<r><!-- a -- b --></r>",
            " <?xml version='1.0'?><r/>",
            "<?xml version='1.2'?><r/>",
            "<?xml encoding='utf-8'?><r/>",
            "<?xml version='1.0' encodin='utf-8'?><r/>",
            "<?xml version='1.0' encoding='foo'?><r/>",
            "<?xml version='1.0' encoding='utf-16'?><r/>",
            "<?xmlversion='1.0'?><r/>",
            "<!DOCTYPE r [<!ENTITY a 'b'>]><r>&a;</r>",
        ] {
            assert!(Root::parse(xml.as_bytes()).is_err(), "{xml}");
        }
        assert!(Root::parse(format!("{}{}", "<a>".repeat(1500), "</a>".repeat(1500)).as_bytes()).is_err());
    }

    #[test]
    fn huge_documents_are_errors() {
        let error = |xml: String| Root::parse(xml.as_bytes()).unwrap_err();
        assert_eq!(
            error(format!("<r>{}</r>", "<a/>".repeat(MAX_ELEMENTS))),
            "too many elements"
        );
        assert_eq!(error("<a>".repeat(MAX_DEPTH + 1)), "too many nested elements");
        assert_eq!(error(format!("<r>{}</r>", " ".repeat(MAX_SIZE))), "document is too big");
        let attributes: String = (0..500_000).map(|i| format!(" a{i}=''")).collect();
        assert_eq!(error(format!("<r{attributes}/>")), "too many attributes");
        let laughs = r#"<!DOCTYPE r [<!ENTITY a "ha"><!ENTITY b "&a;&a;&a;">]><r Text="x"><Text>&b;</Text></r>"#;
        assert!(Root::parse(laughs.as_bytes()).is_err());
    }

    #[test]
    fn encodings() {
        let parse = |data: &[u8]| Root::parse(data).map(|r| r.unwrap().text.unwrap());
        let utf16: Vec<u8> = "\u{feff}<r Text='é'/>"
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect();
        for data in [
            &b"\xef\xbb\xbf<r Text='\xc3\xa9'/>"[..],
            b"<?xml version='1.0' encoding='ISO-8859-1'?><r Text='\xe9'/>",
            b"<?xml version=\"1.0\" encoding=\"windows-1252\"?><r Text='\xe9'/>",
            b"<r Text='\xc3\xa9'/>\xff",
            &utf16,
        ] {
            assert_eq!(parse(data).as_deref(), Ok("é"));
        }
        assert!(parse(b"<r Text='\xe9'/>").is_err());
        assert!(parse(b"<?xml version='1.0' encoding='us-ascii'?><r Text='\xc3\xa9'/>").is_err());
    }
}
