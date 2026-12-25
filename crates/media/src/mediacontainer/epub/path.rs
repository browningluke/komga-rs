//! Paths inside of archives, with the rules of Java on Unix.
use komga_core::{Error, Result};
use percent_encoding::percent_decode_str;

/// Directory of a file, None if it has no slash.
pub fn parent(path: &str) -> Option<String> {
    let path = clean(path);
    match path.rsplit_once('/') {
        Some(("", "")) | None => None,
        Some(("", _)) => Some("/".to_owned()),
        Some((parent, _)) => Some(parent.to_owned()),
    }
}

/// Path of `href` from the root of the archive. `dir` is where the document containing it is.
pub fn normalize_href(dir: Option<&str>, href: &str) -> String {
    let (base, anchor) = href.rsplit_once('#').unwrap_or((href, ""));
    let path = match dir {
        Some(dir) => normalize(&resolve(dir, base)),
        None => clean(base),
    };
    if anchor.trim().is_empty() {
        path
    } else {
        format!("{path}#{anchor}")
    }
}

/// An absolute `path` replaces `dir`.
pub fn resolve(dir: &str, path: &str) -> String {
    if path.starts_with('/') || dir.is_empty() {
        clean(path)
    } else {
        clean(&format!("{dir}/{path}"))
    }
}

/// Removes `.` and `..` when possible.
pub fn normalize(path: &str) -> String {
    let is_absolute = path.starts_with('/');
    let mut parts: Vec<&str> = vec![];
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|p| *p != "..") => {
                parts.pop();
            }
            ".." if is_absolute => {}
            part => parts.push(part),
        }
    }
    format!("{}{}", if is_absolute { "/" } else { "" }, parts.join("/"))
}

/// Removes repeated and trailing slashes.
fn clean(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    format!("{}{}", if path.starts_with('/') { "/" } else { "" }, parts.join("/"))
}

/// Decodes `%20` and `+`. Fails if there is a percent sign which is not followed by two digits.
pub fn url_decode(text: &str) -> Result<String> {
    let bytes = text.as_bytes();
    let is_valid = |at: usize| {
        bytes
            .get(at + 1..at + 3)
            .is_some_and(|d| d.iter().all(u8::is_ascii_hexdigit))
    };
    if !text.match_indices('%').all(|(at, _)| is_valid(at)) {
        return Err(Error::Internal(format!("Invalid escape sequence in: {text}")));
    }
    Ok(percent_decode_str(&text.replace('+', " "))
        .decode_utf8_lossy()
        .into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hrefs() {
        assert_eq!(normalize_href(Some("OEBPS"), "../a/./b.html#x"), "a/b.html#x");
        assert_eq!(normalize_href(Some("a/b"), "../../../c"), "../c");
        assert_eq!(normalize_href(Some("a"), "/c//d/"), "/c/d");
        assert_eq!(normalize_href(None, "./x/../d#"), "./x/../d");
        assert_eq!(normalize_href(Some("a"), "b#c#d"), "a/b#c#d");
        assert_eq!(normalize_href(Some("a"), "#d"), "a#d");
    }

    #[test]
    fn parents() {
        assert_eq!(parent("a/b/c").as_deref(), Some("a/b"));
        assert_eq!(parent("a"), None);
        assert_eq!(parent("/a").as_deref(), Some("/"));
    }

    #[test]
    fn decoding() {
        assert_eq!(url_decode("a%20b+c%C3%A9").unwrap(), "a b c\u{e9}");
        assert!(url_decode("100%").is_err());
        assert!(url_decode("%zz").is_err());
    }
}
