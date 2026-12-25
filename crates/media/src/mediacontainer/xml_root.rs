//! Finds the root element of an XML document, as strictly as a real XML parser.
use quick_xml::events::Event;
use quick_xml::name::ResolveResult;
use quick_xml::{NsReader, XmlVersion};
use std::borrow::Cow;

/// Namespace and local name. None if the document is not well-formed up to the root element.
pub fn root_element(data: &[u8]) -> Option<(String, String)> {
    let text = decode(data);
    let mut reader = NsReader::from_str(&text);
    let mut is_first = true;
    loop {
        match reader.read_resolved_event().ok()? {
            (_, Event::Decl(decl)) if is_first && decl.version().is_ok() => {}
            (_, Event::Decl(_) | Event::CData(_) | Event::GeneralRef(_) | Event::End(_) | Event::Eof) => return None,
            (_, Event::Text(text)) if !text.trim_ascii().is_empty() => return None,
            (namespace, Event::Start(e) | Event::Empty(e)) => {
                let namespace = match namespace {
                    ResolveResult::Bound(namespace) => namespace.as_ref().to_owned(),
                    ResolveResult::Unbound => String::new(),
                    ResolveResult::Unknown(_) => return None,
                };
                for attribute in e.attributes() {
                    let attribute = attribute.ok()?;
                    let unknown = matches!(
                        reader.resolver().resolve_attribute(attribute.key).0,
                        ResolveResult::Unknown(_)
                    );
                    if unknown || attribute.normalized_value(XmlVersion::Implicit1_0).is_err() {
                        return None;
                    }
                }
                return Some((namespace, e.local_name().as_ref().to_owned()));
            }
            _ => {}
        }
        is_first = false;
    }
}

fn decode(data: &[u8]) -> Cow<'_, str> {
    let utf16 = |data: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = data.as_chunks().0.iter().map(|c| unit(*c)).collect();
        Cow::Owned(String::from_utf16_lossy(&units))
    };
    match data {
        [0xef, 0xbb, 0xbf, rest @ ..] => valid_utf8(rest),
        [0xff, 0xfe, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [b'<', 0, ..] => utf16(data, u16::from_le_bytes),
        [0, b'<', ..] => utf16(data, u16::from_be_bytes),
        _ => {
            let declaration = data.split(|b| *b == b'>').next().unwrap_or_default();
            let declaration = String::from_utf8_lossy(&declaration[..declaration.len().min(200)]).to_ascii_lowercase();
            if declaration.contains("encoding") && !declaration.contains("utf-8") {
                // the names we look for are the same in all other encodings
                Cow::Owned(data.iter().map(|b| char::from(*b)).collect())
            } else {
                valid_utf8(data)
            }
        }
    }
}

/// Invalid bytes after the root element don't matter.
fn valid_utf8(data: &[u8]) -> Cow<'_, str> {
    Cow::Borrowed(data.utf8_chunks().next().map_or("", |chunk| chunk.valid()))
}
