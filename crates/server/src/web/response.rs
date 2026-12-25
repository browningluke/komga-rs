//! Files, conditional requests, and the headers which are the same everywhere. Ports `Utils.kt`.
use super::error::ApiError;
use super::negotiation::MediaRange;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use chrono::{DateTime, Utc};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use std::fmt::Write;
use std::io::SeekFrom;
use std::path::Path;
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

pub const CACHE_PRIVATE: HeaderValue = HeaderValue::from_static("max-age=0, must-revalidate, private");

/// For the controllers which send the character set.
pub const JSON_UTF8: [(header::HeaderName, HeaderValue); 1] = [(
    header::CONTENT_TYPE,
    HeaderValue::from_static("application/json;charset=utf-8"),
)];

/// Same as `ContentDisposition.builder(kind).filename(name, UTF_8)`. `kind` is `inline` or `attachment`.
pub fn content_disposition(kind: &str, name: &str) -> HeaderValue {
    /// `attr-char` of RFC 5987
    const EXTENDED: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'!')
        .remove(b'#')
        .remove(b'$')
        .remove(b'&')
        .remove(b'+')
        .remove(b'-')
        .remove(b'.')
        .remove(b'^')
        .remove(b'_')
        .remove(b'`')
        .remove(b'|')
        .remove(b'~');
    let mut quoted = String::new();
    for byte in name.bytes() {
        match byte {
            b' ' => quoted.push('_'),
            b'"' | b'=' | b'?' | b'_' => _ = write!(quoted, "={byte:02X}"),
            b'!'..=b'~' => quoted.push(byte as char),
            _ => _ = write!(quoted, "={byte:02X}"),
        }
    }
    let extended = utf8_percent_encode(name, EXTENDED);
    let value = format!("{kind}; filename=\"=?UTF-8?Q?{quoted}?=\"; filename*=UTF-8''{extended}");
    // the value only has visible ASCII characters
    HeaderValue::try_from(value).unwrap_or_else(|_| HeaderValue::from_static("attachment"))
}

/// Same as `ContentDisposition.attachment().filename(name)`, without a character set.
///
/// Tomcat writes headers in ISO-8859-1, and leaves out the ones with other characters: then this is `None`.
pub fn attachment(name: &str) -> Option<HeaderValue> {
    let quoted = name.replace('\\', "\\\\").replace('"', "\\\"");
    let value = format!("attachment; filename=\"{quoted}\"");
    let latin1: Vec<u8> = value.chars().map(|c| u8::try_from(c).ok()).collect::<Option<_>>()?;
    HeaderValue::from_bytes(&latin1).ok()
}

/// Ports `getMediaTypeOrDefault`.
pub fn media_type_or_default(media_type: Option<&str>) -> HeaderValue {
    let parsed = media_type.and_then(|text| {
        let range = MediaRange::parse(text)?;
        let mut value = format!("{}/{}", range.kind, range.subtype);
        // written without the space, like Spring
        for parameter in text.split(';').skip(1).map(str::trim).filter(|p| !p.is_empty()) {
            _ = write!(value, ";{parameter}");
        }
        HeaderValue::try_from(value).ok()
    });
    parsed.unwrap_or_else(|| HeaderValue::from_static("application/octet-stream"))
}

/// The media type of a file from its extension, for the types which are served.
pub fn media_type_of_file(name: &str) -> Option<&'static str> {
    Some(match name.rsplit_once('.')?.1.to_lowercase().as_str() {
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        "html" | "htm" => "text/html",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "eot" => "application/vnd.ms-fontobject",
        "txt" => "text/plain",
        _ => return None,
    })
}

pub fn http_date(date: DateTime<Utc>) -> HeaderValue {
    let text = date.format("%a, %d %b %Y %H:%M:%S GMT").to_string();
    HeaderValue::try_from(text).unwrap_or(HeaderValue::from_static("0"))
}

fn date_header(headers: &HeaderMap, name: header::HeaderName) -> Option<DateTime<Utc>> {
    let text = headers.get(name)?.to_str().ok()?;
    DateTime::parse_from_rfc2822(text.trim()).ok().map(|d| d.to_utc())
}

/// Same as `ServletWebRequest.checkNotModified(lastModified)`: when it's true, the handler returns [`not_modified`].
pub fn check_not_modified(method: &Method, headers: &HeaderMap, last_modified: DateTime<Utc>) -> bool {
    let seconds = last_modified.timestamp();
    if !matches!(*method, Method::GET | Method::HEAD) {
        return false;
    }
    if let Some(date) = date_header(headers, header::IF_UNMODIFIED_SINCE) {
        // a quirk of Spring, a precondition should fail with another status
        return date.timestamp() < seconds;
    }
    if headers.contains_key(header::IF_NONE_MATCH) {
        // the filter checks it against the ETag of the response
        return false;
    }
    date_header(headers, header::IF_MODIFIED_SINCE).is_some_and(|date| date.timestamp() >= seconds)
}

/// Ports `setNotModified` for an answer without body.
pub fn not_modified(last_modified: DateTime<Utc>) -> Response {
    (StatusCode::NOT_MODIFIED, not_modified_headers(last_modified)).into_response()
}

/// Ports `setNotModified`, to add to an answer with a body.
pub fn not_modified_headers(last_modified: DateTime<Utc>) -> [(header::HeaderName, HeaderValue); 2] {
    [
        (header::CACHE_CONTROL, CACHE_PRIVATE),
        (header::LAST_MODIFIED, http_date(last_modified)),
    ]
}

/// Streams a file as a download, like `StreamingResponseBody` in the original: ranges are not supported.
pub async fn download(path: &Path, name: &str, media_type: Option<&str>) -> Result<Response, ApiError> {
    let file = File::open(path).await.map_err(komga_core::Error::from)?;
    let length = file.metadata().await.map_err(komga_core::Error::from)?.len();
    let headers = [
        (header::CONTENT_DISPOSITION, content_disposition("attachment", name)),
        (header::CONTENT_TYPE, media_type_or_default(media_type)),
        (header::CONTENT_LENGTH, length.into()),
    ];
    Ok((headers, stream(file, length)).into_response())
}

fn stream(file: File, length: u64) -> Body {
    // the size of the body must not change if the file does
    Body::from_stream(ReaderStream::with_capacity(file.take(length), 64 << 10))
}

pub enum Resource {
    Bytes(Bytes),
    File(File, u64),
}

/// The body of a Spring `Resource`, with support for ranges. `headers` are those of the response.
///
/// A request for several ranges gets the whole content. So does one for a range which doesn't exist, with status 416.
pub async fn resource(request: &HeaderMap, mut headers: HeaderMap, resource: Resource) -> Response {
    let length = match &resource {
        Resource::Bytes(bytes) => bytes.len() as u64,
        Resource::File(_, length) => *length,
    };
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    let range = request.get(header::RANGE).map(|r| r.to_str().unwrap_or_default());
    let whole = (0, length);
    let (status, (start, size), content_range) = match range.map(|r| parse_range(r, length)) {
        None | Some(Ok(None)) => (StatusCode::OK, whole, None),
        Some(Ok(Some((start, size)))) => {
            let content_range = format!("bytes {start}-{}/{length}", start + size - 1);
            (StatusCode::PARTIAL_CONTENT, (start, size), Some(content_range))
        }
        Some(Err(())) => (
            StatusCode::RANGE_NOT_SATISFIABLE,
            whole,
            Some(format!("bytes */{length}")),
        ),
    };
    headers.insert(header::CONTENT_LENGTH, size.into());
    let content_range = content_range.and_then(|value| HeaderValue::try_from(value).ok());
    headers.extend(content_range.map(|value| (header::CONTENT_RANGE, value)));
    let body = match resource {
        Resource::Bytes(bytes) => Body::from(bytes.slice(start as usize..(start + size) as usize)),
        Resource::File(mut file, _) => {
            if let Err(e) = file.seek(SeekFrom::Start(start)).await {
                return ApiError::internal(e).into_response();
            }
            stream(file, size)
        }
    };
    (status, headers, body).into_response()
}

/// The start and the size, or `None` for the whole content.
fn parse_range(text: &str, length: u64) -> Result<Option<(u64, u64)>, ()> {
    let mut ranges = vec![];
    for range in text
        .strip_prefix("bytes=")
        .ok_or(())?
        .split(',')
        .map(str::trim)
        .filter(|r| !r.is_empty())
    {
        let (first, last) = range.split_once('-').ok_or(())?;
        let number = |text: &str| text.parse::<u64>().map_err(|_| ());
        let (start, end) = match (first, last) {
            ("", suffix) => (length.saturating_sub(number(suffix)?), length),
            (first, "") => (number(first)?, length),
            (first, last) => {
                let (first, last) = (number(first)?, number(last)?);
                if last < first {
                    return Err(());
                }
                (first, last.saturating_add(1).min(length))
            }
        };
        if start >= length {
            return Err(());
        }
        ranges.push((start, end - start));
    }
    Ok(match ranges[..] {
        [range] => Some(range),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_disposition_is_the_same_as_spring() {
        for (name, quoted, extended) in [
            ("foo.cbz", "foo.cbz", "foo.cbz"),
            ("Éclair 01.cbz", "=C3=89clair_01.cbz", "%C3%89clair%2001.cbz"),
            ("a\"b\\c.cbz", "a=22b\\c.cbz", "a%22b%5Cc.cbz"),
            ("a_b=c?d.cbz", "a=5Fb=3Dc=3Fd.cbz", "a_b%3Dc%3Fd.cbz"),
            (
                "日本語 (1) [x]{y}.cbz",
                "=E6=97=A5=E6=9C=AC=E8=AA=9E_(1)_[x]{y}.cbz",
                "%E6%97%A5%E6%9C%AC%E8%AA%9E%20%281%29%20%5Bx%5D%7By%7D.cbz",
            ),
            (
                "a%b'c*d!e#f$g&h+i,j;k:l@m~n`o^p|q.cbz",
                "a%b'c*d!e#f$g&h+i,j;k:l@m~n`o^p|q.cbz",
                "a%25b%27c%2Ad!e#f$g&h+i%2Cj%3Bk%3Al%40m~n`o^p|q.cbz",
            ),
            ("tab\tnl\nx", "tab=09nl=0Ax", "tab%09nl%0Ax"),
            ("😀.cbz", "=F0=9F=98=80.cbz", "%F0%9F%98%80.cbz"),
            ("", "", ""),
        ] {
            let expected = format!("attachment; filename=\"=?UTF-8?Q?{quoted}?=\"; filename*=UTF-8''{extended}");
            assert_eq!(content_disposition("attachment", name), expected);
        }
    }

    #[test]
    fn attachments() {
        assert_eq!(attachment("a b.css").unwrap(), "attachment; filename=\"a b.css\"");
        assert_eq!(attachment(r#"a"\b"#).unwrap(), r#"attachment; filename="a\"\\b""#);
        assert_eq!(attachment("é").unwrap().as_bytes(), b"attachment; filename=\"\xe9\"");
        assert_eq!(attachment("日"), None);
    }

    #[test]
    fn media_types() {
        let value = |text: &str| media_type_or_default(Some(text));
        assert_eq!(
            value("application/x-rar-compressed; version=4"),
            "application/x-rar-compressed;version=4"
        );
        assert_eq!(value("image/png"), "image/png");
        for invalid in ["", "foo", "a\nb/c"] {
            assert_eq!(value(invalid), "application/octet-stream");
        }
        assert_eq!(media_type_or_default(None), "application/octet-stream");
    }

    #[test]
    fn ranges() {
        for (text, expected) in [
            ("bytes=0-9", Ok(Some((0, 10)))),
            ("bytes=90-", Ok(Some((90, 10)))),
            ("bytes=-5", Ok(Some((95, 5)))),
            ("bytes=-500", Ok(Some((0, 100)))),
            ("bytes=90-500", Ok(Some((90, 10)))),
            ("bytes=0-1,", Ok(Some((0, 2)))),
            ("bytes=", Ok(None)),
            ("bytes=0-1, 3-4", Ok(None)),
            ("bytes=-0", Err(())),
            ("bytes=100-", Err(())),
            ("bytes=9-0", Err(())),
            ("bytes=a-b", Err(())),
            ("bytes=-", Err(())),
            ("BYTES=0-1", Err(())),
        ] {
            assert_eq!(parse_range(text, 100), expected, "{text}");
        }
        assert_eq!(parse_range("bytes=0-", 0), Err(()));
    }

    #[test]
    fn conditional_requests() {
        let last_modified = DateTime::from_timestamp(1_798_194_292, 999_000_000).unwrap();
        let date = http_date(last_modified);
        assert_eq!(date, "Fri, 25 Dec 2026 10:24:52 GMT");
        let older = HeaderValue::from_static("Fri, 25 Dec 2020 10:24:52 GMT");
        let garbage = HeaderValue::from_static("garbage");
        let tag = HeaderValue::from_static("\"x\"");
        for (headers, expected) in [
            (vec![], false),
            (vec![(header::IF_MODIFIED_SINCE, &date)], true),
            (vec![(header::IF_MODIFIED_SINCE, &older)], false),
            (vec![(header::IF_MODIFIED_SINCE, &garbage)], false),
            (vec![(header::IF_UNMODIFIED_SINCE, &older)], true),
            (vec![(header::IF_UNMODIFIED_SINCE, &date)], false),
            (
                vec![(header::IF_MODIFIED_SINCE, &date), (header::IF_NONE_MATCH, &tag)],
                false,
            ),
        ] {
            let map = headers.iter().map(|(k, v)| (k.clone(), (*v).clone())).collect();
            assert_eq!(
                check_not_modified(&Method::GET, &map, last_modified),
                expected,
                "{headers:?}"
            );
            assert!(!check_not_modified(&Method::POST, &map, last_modified));
        }
    }
}
