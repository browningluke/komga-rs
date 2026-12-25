//! Media type detection with the database of Apache Tika, which is an unmodified copy.
//! The database lists byte patterns with a priority, and the root elements of known XML formats.
use super::xml_root::root_element;
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use regex::bytes::{Regex, RegexBuilder};
use std::collections::HashMap;
use std::sync::{LazyLock, OnceLock};

static DATABASE: &str = include_str!("../../assets/tika-mimetypes.xml");

const OCTET_STREAM: &str = "application/octet-stream";
const TEXT_PLAIN: &str = "text/plain";
const TEXT_HTML: &str = "text/html";
const APPLICATION_XML: &str = "application/xml";

/// How far a regular expression can look from its starting point.
const REGEX_WINDOW: usize = 8 * 1024;

pub struct MimeTypes {
    /// Highest priority first.
    magics: Vec<Magic>,
    /// Namespace, local name, type; sorted by type.
    root_elements: Vec<(String, String, &'static str)>,
    extensions: HashMap<&'static str, String>,
    aliases: HashMap<String, &'static str>,
}

struct Magic {
    media_type: &'static str,
    priority: i32,
    clause: Clause,
}

/// Matches when its test does, and at least one of its children if it has any.
struct Clause {
    test: Test,
    children: Vec<Clause>,
}

enum Test {
    Bytes(Range, Pattern),
    Regex(Range, String, OnceLock<Option<Regex>>),
    /// This many children must match.
    AtLeast(usize),
}

/// First and last offsets where a match can start, both included.
#[derive(Clone, Copy)]
struct Range(usize, usize);

struct Pattern {
    bytes: Vec<u8>,
    mask: Vec<u8>,
    ignore_case: bool,
}

impl MimeTypes {
    pub fn get() -> &'static Self {
        static INSTANCE: LazyLock<MimeTypes> = LazyLock::new(|| MimeTypes::parse(DATABASE).unwrap_or_default());
        &INSTANCE
    }

    pub fn detect(&self, data: &[u8]) -> &'static str {
        if data.is_empty() {
            return OCTET_STREAM;
        }
        let Some(magic) = self.magics.iter().find(|m| m.clause.matches(data)) else {
            return if looks_like_text(data) {
                TEXT_PLAIN
            } else {
                OCTET_STREAM
            };
        };
        let found = magic.media_type;
        if found != APPLICATION_XML && found != TEXT_HTML {
            return found;
        }
        match root_element(data) {
            Some((namespace, name)) => {
                let known = self
                    .root_elements
                    .iter()
                    .find(|(ns, n, _)| *ns == namespace && *n == name);
                known.map_or(found, |(_, _, media_type)| media_type)
            }
            // broken XML can still be HTML
            None if found == APPLICATION_XML => {
                let is_html = self
                    .magics
                    .iter()
                    .any(|m| m.media_type == TEXT_HTML && m.clause.matches(data));
                if is_html { TEXT_HTML } else { TEXT_PLAIN }
            }
            None => found,
        }
    }

    pub fn extension(&self, name: &str) -> Option<&str> {
        let name = self.aliases.get(name).copied().unwrap_or(name);
        self.extensions.get(name).map(String::as_str)
    }

    fn parse(xml: &'static str) -> Option<Self> {
        let mut types = MimeTypes::default();
        let mut reader = Reader::from_str(xml);
        let mut current = "";
        let mut priority = 50;
        // clauses being read, the first level collects the ones directly inside of <magic>
        let mut open: Vec<Vec<Clause>> = vec![];
        let mut tests: Vec<Test> = vec![];
        loop {
            let event = reader.read_event().ok()?;
            let is_empty = matches!(event, Event::Empty(_));
            match event {
                Event::Start(e) | Event::Empty(e) => match e.name().as_ref() {
                    "mime-type" => current = Box::leak(normalize_name(&attribute(&e, "type")?)?.into_boxed_str()),
                    "alias" => {
                        types.aliases.insert(normalize_name(&attribute(&e, "type")?)?, current);
                    }
                    "glob" => {
                        let pattern = attribute(&e, "pattern")?;
                        if attribute(&e, "isregex").as_deref() != Some("true")
                            && let Some(extension) = pattern.strip_prefix('*')
                            && !extension.contains(['*', '?', '['])
                        {
                            types.extensions.entry(current).or_insert_with(|| extension.to_owned());
                        }
                    }
                    "root-XML" => types.root_elements.push((
                        attribute(&e, "namespaceURI").unwrap_or_default(),
                        attribute(&e, "localName").unwrap_or_default(),
                        current,
                    )),
                    "magic" => {
                        priority = attribute(&e, "priority").and_then(|p| p.parse().ok()).unwrap_or(50);
                        open = vec![vec![]];
                    }
                    "match" => {
                        let test = Test::parse(&e)?;
                        if is_empty {
                            open.last_mut()?.push(Clause { test, children: vec![] });
                        } else {
                            tests.push(test);
                            open.push(vec![]);
                        }
                    }
                    _ => {}
                },
                Event::End(e) => match e.name().as_ref() {
                    "match" => {
                        let clause = Clause {
                            children: open.pop()?,
                            test: tests.pop()?,
                        };
                        open.last_mut()?.push(clause);
                    }
                    "magic" => {
                        let clauses = open.pop()?;
                        let magic = |clause| Magic {
                            media_type: current,
                            priority,
                            clause,
                        };
                        types.magics.extend(clauses.into_iter().map(magic));
                    }
                    _ => {}
                },
                Event::Eof => break,
                _ => {}
            }
        }
        // longer patterns win when priorities are equal, then the type which sorts last
        types.magics.sort_by(|a, b| {
            let key = |m: &Magic| (m.priority, m.clause.len(), m.media_type);
            key(b).cmp(&key(a))
        });
        types.root_elements.sort_by_key(|(_, _, media_type)| *media_type);
        Some(types)
    }
}

impl Default for MimeTypes {
    fn default() -> Self {
        MimeTypes {
            magics: vec![],
            root_elements: vec![],
            extensions: HashMap::new(),
            aliases: HashMap::new(),
        }
    }
}

impl Clause {
    fn matches(&self, data: &[u8]) -> bool {
        let found = match &self.test {
            Test::AtLeast(n) => return self.children.iter().filter(|c| c.matches(data)).take(*n).count() == *n,
            Test::Bytes(range, pattern) => pattern.find(data, *range),
            Test::Regex(range, source, regex) => regex
                .get_or_init(|| compile(source))
                .as_ref()
                .is_some_and(|r| find_regex(r, data, *range)),
        };
        found && (self.children.is_empty() || self.children.iter().any(|c| c.matches(data)))
    }

    /// Longest pattern this can match, used for sorting.
    fn len(&self) -> usize {
        let own = match &self.test {
            Test::Bytes(_, pattern) => pattern.bytes.len(),
            Test::Regex(_, source, _) => source.len(),
            Test::AtLeast(_) => 0,
        };
        own + self.children.iter().map(Clause::len).max().unwrap_or(0)
    }
}

impl Test {
    fn parse(e: &BytesStart) -> Option<Self> {
        if let Some(min) = attribute(e, "minShouldMatch") {
            return Some(Test::AtLeast(min.parse().ok()?));
        }
        let kind = attribute(e, "type").unwrap_or_else(|| "string".to_owned());
        let offset = attribute(e, "offset").unwrap_or_else(|| "0".to_owned());
        let (begin, end) = offset.split_once(':').unwrap_or((&offset, &offset));
        let range = Range(begin.parse().ok()?, end.parse().ok()?);
        let value = decode_value(&attribute(e, "value")?, &kind)?;
        if kind == "regex" {
            return Some(Test::Regex(range, String::from_utf8(value).ok()?, OnceLock::new()));
        }
        let mut mask = attribute(e, "mask")
            .and_then(|m| decode_value(&m, &kind))
            .unwrap_or_default();
        let len = value.len().max(mask.len());
        mask.resize(len, 0xff);
        let mut bytes = value;
        bytes.resize(len, 0);
        bytes.iter_mut().zip(&mask).for_each(|(b, m)| *b &= m);
        Some(Test::Bytes(
            range,
            Pattern {
                bytes,
                mask,
                ignore_case: kind == "stringignorecase",
            },
        ))
    }
}

impl Pattern {
    fn find(&self, data: &[u8], Range(begin, end): Range) -> bool {
        let len = self.bytes.len();
        // Only the first position has to be inside of the data: Tika fills the rest with zeros.
        if data.len() < begin + len {
            return false;
        }
        (begin..=end.min(data.len())).any(|start| {
            self.bytes
                .iter()
                .zip(&self.mask)
                .enumerate()
                .all(|(i, (expected, mask))| {
                    let byte = data.get(start + i).copied().unwrap_or(0) & mask;
                    *expected
                        == if self.ignore_case {
                            byte.to_ascii_lowercase()
                        } else {
                            byte
                        }
                })
        })
    }
}

fn find_regex(regex: &Regex, data: &[u8], Range(begin, end): Range) -> bool {
    if data.len() < begin {
        return false;
    }
    let len = end - begin + REGEX_WINDOW;
    let padded;
    let window = match data.get(begin..begin + len) {
        Some(window) => window,
        None => {
            let mut copy = data[begin..].to_vec();
            copy.resize(len, 0);
            padded = copy;
            &padded
        }
    };
    (0..=end - begin).any(|i| regex.is_match(&window[i..i + REGEX_WINDOW]))
}

fn compile(source: &str) -> Option<Regex> {
    // Two patterns use features which don't exist here, but have a finite number of alternatives.
    let source = if source.contains("(?<=[\\x00][^\\x00]{0,10})") {
        // the 31 bytes must end with a zero followed by up to 10 other bytes
        let tails: Vec<_> = (0..=10)
            .map(|n| format!(".{{{}}}\\x00[^\\x00]{{{n}}}", 30 - n))
            .collect();
        source.replace(".{31}(?<=[\\x00][^\\x00]{0,10})", &format!("(?:{})", tails.join("|")))
    } else if let Some((flags, rest)) = source.split_once("([\\x05-\\x0F])") {
        let same = |c: u8| rest.replace("\\1", &format!("\\x{c:02X}"));
        let alternatives: Vec<_> = (0x05..=0x0f).map(|c| format!("\\x{c:02X}{}", same(c))).collect();
        format!("{flags}(?:{})", alternatives.join("|"))
    } else {
        source.to_owned()
    };
    RegexBuilder::new(&format!("\\A(?:{source})"))
        .unicode(false)
        .crlf(true)
        .build()
        .ok()
}

fn attribute(e: &BytesStart, name: &str) -> Option<String> {
    let attribute = e.try_get_attribute(name).ok()??;
    Some(attribute.normalized_value(XmlVersion::Implicit1_0).ok()?.into_owned())
}

fn decode_value(value: &str, kind: &str) -> Option<Vec<u8>> {
    let number = || match value.strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => u32::from_str_radix(value, 8).ok(),
    };
    Some(match kind {
        "big16" => (number()? as u16).to_be_bytes().to_vec(),
        "little16" | "host16" => (number()? as u16).to_le_bytes().to_vec(),
        "big32" => number()?.to_be_bytes().to_vec(),
        "little32" | "host32" => number()?.to_le_bytes().to_vec(),
        "stringignorecase" => decode_string(&value.to_lowercase())?,
        "unicodeLE" => decode_string(value)?.into_iter().flat_map(|b| [b, 0]).collect(),
        "unicodeBE" => decode_string(value)?.into_iter().flat_map(|b| [0, b]).collect(),
        _ => decode_string(value)?,
    })
}

/// Hexadecimal after `0x`, or characters with the escapes `\\`, `\r`, `\n`, `\xNN`, and octal `\NNN`.
fn decode_string(value: &str) -> Option<Vec<u8>> {
    if let Some(digits) = value.strip_prefix("0x") {
        // one pattern has an odd number of digits, the last one is ignored
        return hex::decode(&digits[..digits.len() / 2 * 2]).ok();
    }
    let mut out = vec![];
    let mut rest = value;
    while let Some(c) = rest.chars().next() {
        rest = &rest[c.len_utf8()..];
        if c != '\\' {
            out.push(c as u8);
            continue;
        }
        let (byte, len) = match rest.as_bytes().first()? {
            b'\\' => (b'\\', 1),
            b'r' => (b'\r', 1),
            b'n' => (b'\n', 1),
            b'x' => (u8::from_str_radix(rest.get(1..3)?, 16).ok()?, 3),
            _ => {
                let len = rest.bytes().take(3).take_while(u8::is_ascii_digit).count();
                (u32::from_str_radix(&format!("0{}", &rest[..len]), 8).ok()? as u8, len)
            }
        };
        out.push(byte);
        rest = &rest[len..];
    }
    Some(out)
}

/// `Text/HTML;Charset=a` becomes `text/html; charset=a`. None if this is not a media type.
pub fn normalize_name(name: &str) -> Option<String> {
    let (base, parameters) = name.split_once(';').unwrap_or((name, ""));
    let (kind, subtype) = base.split_once('/')?;
    let (kind, subtype) = (kind.trim(), subtype.trim());
    let is_name = |s: &str| {
        !s.is_empty()
            && s.bytes()
                .all(|b| b.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?=".contains(&b))
    };
    if !is_name(kind) || !is_name(subtype) {
        return None;
    }
    let mut parameters: Vec<_> = parameters
        .split(';')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().trim_matches(['"', '\''])))
        .collect();
    parameters.sort();
    let mut name = format!("{kind}/{subtype}").to_ascii_lowercase();
    for (key, value) in parameters {
        name.push_str(&format!("; {key}={value}"));
    }
    Some(name)
}

/// ASCII with few control characters, or something with the byte distribution of UTF-8.
fn looks_like_text(data: &[u8]) -> bool {
    let mut counts = [0usize; 256];
    data.iter().for_each(|b| counts[usize::from(*b)] += 1);
    let count = |range: std::ops::Range<usize>| counts[range].iter().sum::<usize>();

    let safe_control: usize = [0x09, 0x0a, 0x0c, 0x0d, 0x1b].iter().map(|b| counts[*b]).sum();
    let control = count(0..0x20) - safe_control;
    let ascii = count(0x20..0x80);
    if control * 100 < data.len() * 2 && (ascii + safe_control) * 100 > data.len() * 90 {
        return true;
    }

    let leading = [count(0xc0..0xe0), count(0xe0..0xf0), count(0xf0..0xf8)];
    let text = ascii + leading.iter().sum::<usize>();
    let continuation = count(0x80..0xc0);
    let expected = leading[0] + 2 * leading[1] + 3 * leading[2];
    // the last character can be cut
    text > 0
        && continuation <= expected
        && continuation + 3 >= expected
        && count(0xf8..0x100) == 0
        && control * 100 < text * 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_is_complete() {
        let types = MimeTypes::get();
        assert!(types.magics.len() > 500 && types.root_elements.len() > 50 && types.extensions.len() > 500);
        fn check(clause: &Clause) {
            if let Test::Regex(_, source, _) = &clause.test {
                assert!(compile(source).is_some(), "{source:?}");
            }
            clause.children.iter().for_each(check);
        }
        types.magics.iter().for_each(|m| check(&m.clause));
    }

    #[test]
    fn names() {
        assert_eq!(normalize_name("Text/HTML;Charset=a").unwrap(), "text/html; charset=a");
        assert_eq!(normalize_name("image/"), None);
        assert_eq!(normalize_name("nope"), None);
    }
}
