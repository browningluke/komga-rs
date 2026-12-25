//! The `Accept` and `Content-Type` headers.
use super::error::ApiError;
use axum::Router;
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};

pub const JSON: &[&str] = &["application/json"];
pub const OCTET_STREAM: &[&str] = &["application/octet-stream"];
pub const JPEG: &[&str] = &["image/jpeg"];

/// In lowercase, without parameters other than the quality.
#[derive(Clone, Debug, PartialEq)]
pub struct MediaRange {
    pub kind: String,
    pub subtype: String,
    pub quality: f32,
    pub has_parameters: bool,
    /// As they were sent, without the quality: `;charset=utf-8`.
    pub parameters: String,
}

impl MediaRange {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split(';').map(str::trim);
        let name = parts.next()?.to_lowercase();
        let (kind, subtype) = if name == "*" { ("*", "*") } else { name.split_once('/')? };
        let is_token = |s: &str| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_graphic() && !b"()<>@,;:\\\"/[]?=".contains(&b))
        };
        if !is_token(kind) || !is_token(subtype) || (kind == "*" && subtype != "*") {
            return None;
        }
        let (mut quality, mut has_parameters, mut parameters) = (1.0, false, String::new());
        for parameter in parts {
            has_parameters = true;
            if let Some((name, value)) = parameter.split_once('=')
                && name.trim().eq_ignore_ascii_case("q")
            {
                quality = value.trim().parse().ok().filter(|q| (0.0..=1.0).contains(q))?;
            } else if !parameter.is_empty() {
                parameters.push(';');
                parameters.push_str(parameter);
            }
        }
        Some(MediaRange {
            kind: kind.to_string(),
            subtype: subtype.to_string(),
            quality,
            has_parameters,
            parameters,
        })
    }

    /// Same as `MediaType.isCompatibleWith`: wildcards count on both sides, and the quality doesn't.
    pub fn is_compatible_with(&self, media_type: &str) -> bool {
        let Some(other) = MediaRange::parse(media_type) else {
            return false;
        };
        if self.kind == "*" || other.kind == "*" {
            return true;
        }
        let matches = |a: &str, b: &str| {
            a == b
                || a == "*"
                || a.strip_prefix("*+")
                    .is_some_and(|suffix| b.ends_with(&format!("+{suffix}")))
        };
        self.kind == other.kind && (matches(&self.subtype, &other.subtype) || matches(&other.subtype, &self.subtype))
    }

    /// `*/*`, with or without a quality.
    pub fn is_all(&self) -> bool {
        self.kind == "*"
    }

    fn wildcards(&self) -> u8 {
        (self.kind == "*") as u8 + self.subtype.starts_with('*') as u8
    }
}

/// A header which could not be parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidHeader;

/// The media types a client accepts, the preferred ones first. Empty if anything is accepted.
/// The error is for an invalid header.
pub fn accept(headers: &HeaderMap) -> Result<Vec<MediaRange>, InvalidHeader> {
    let mut ranges = vec![];
    for value in headers.get_all(header::ACCEPT) {
        for part in value
            .to_str()
            .map_err(|_| InvalidHeader)?
            .split(',')
            .filter(|p| !p.trim().is_empty())
        {
            ranges.push(MediaRange::parse(part).ok_or(InvalidHeader)?);
        }
    }
    ranges.sort_by(|a, b| {
        let quality = b.quality.total_cmp(&a.quality);
        quality.then(a.wildcards().cmp(&b.wildcards()))
    });
    Ok(ranges)
}

/// The one of `types` which the client prefers. `None` if it accepts none of them.
pub fn negotiate(headers: &HeaderMap, types: &[&'static str]) -> Option<&'static str> {
    let ranges = accept(headers).ok()?;
    if ranges.is_empty() {
        return types.first().copied();
    }
    ranges
        .iter()
        .find_map(|range| types.iter().find(|t| range.is_compatible_with(t)))
        .copied()
}

/// Same as `produces` in `@RequestMapping`: refuses clients which accept none of the media types.
/// It applies to all routes of the router, so group them by media type and merge the groups.
pub fn produces<S: Clone + Send + Sync + 'static>(types: &'static [&'static str], routes: Router<S>) -> Router<S> {
    routes.route_layer(middleware::from_fn(move |request: Request, next: Next| async move {
        match negotiate(request.headers(), types) {
            Some(_) => next.run(request).await,
            None => not_acceptable(types),
        }
    }))
}

/// Same as [`produces`], for routes which leave the choice of the `Content-Type` to the client. It is sent back with its
/// parameters, like `application/atom+xml;profile=opds-catalog`.
pub fn produces_negotiated<S: Clone + Send + Sync + 'static>(
    types: &'static [&'static str],
    routes: Router<S>,
) -> Router<S> {
    let routes = routes.route_layer(middleware::from_fn(move |request: Request, next: Next| async move {
        let content_type = negotiated_content_type(request.headers(), types);
        let mut response = next.run(request).await;
        if let Some(value) = content_type.filter(|_| response.status().is_success()) {
            response.headers_mut().insert(header::CONTENT_TYPE, value);
        }
        response
    }));
    produces(types, routes)
}

fn negotiated_content_type(headers: &HeaderMap, types: &[&'static str]) -> Option<HeaderValue> {
    let negotiated = negotiate(headers, types)?;
    let ranges = accept(headers).ok()?;
    let range = ranges.iter().find(|range| range.is_compatible_with(negotiated));
    let parameters = range.map_or("", |range| match range.wildcards() {
        0 => range.parameters.as_str(),
        _ => "",
    });
    // bodies are always in UTF-8
    let parameters = match parameters.to_ascii_lowercase().split_once("charset=") {
        Some((_, charset)) if !charset.trim_start_matches('"').starts_with("utf-8") => "",
        _ => parameters,
    };
    HeaderValue::try_from(format!("{negotiated}{parameters}")).ok()
}

fn not_acceptable(types: &[&str]) -> Response {
    let types = types.join(", ");
    ApiError::new(
        StatusCode::NOT_ACCEPTABLE,
        format!("Acceptable representations: [{types}]."),
    )
    .with_header(header::ACCEPT, types)
    .before_handler()
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(accept: &str) -> HeaderMap {
        [(header::ACCEPT, accept.parse().unwrap())].into_iter().collect()
    }

    #[test]
    fn sorts_like_spring() {
        let sorted = |text: &str| {
            accept(&headers(text)).map(|ranges| {
                let names: Vec<_> = ranges.iter().map(|r| format!("{}/{}", r.kind, r.subtype)).collect();
                names.join(" ")
            })
        };
        assert_eq!(sorted("text/html,*/*;q=0.8").unwrap(), "text/html */*");
        assert_eq!(
            sorted("text/html;q=0.1,application/json").unwrap(),
            "application/json text/html"
        );
        assert_eq!(sorted("image/*;q=0.5, image/webp").unwrap(), "image/webp image/*");
        assert_eq!(sorted("*").unwrap(), "*/*");
        assert_eq!(sorted("").unwrap(), "");
        for invalid in ["foo", "a/b;q=2", "*/json"] {
            assert!(sorted(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn negotiates() {
        assert_eq!(negotiate(&HeaderMap::new(), JSON), Some("application/json"));
        assert_eq!(negotiate(&headers("application/*"), JSON), Some("application/json"));
        assert_eq!(
            negotiate(&headers("application/json;q=0"), JSON),
            Some("application/json")
        );
        assert_eq!(negotiate(&headers("text/html"), JSON), None);
        assert_eq!(negotiate(&headers("foo"), JSON), None);
        let types = &["application/webpub+json", "application/divina+json"];
        assert_eq!(
            negotiate(&headers("application/divina+json, */*;q=0.1"), types),
            Some(types[1])
        );
    }

    #[test]
    fn parameters_of_the_client_are_sent_back() {
        const TYPES: &[&str] = &["application/atom+xml", "application/xml", "text/xml"];
        for (accept, expected) in [
            ("text/xml", "text/xml"),
            ("application/xml;q=0.9", "application/xml"),
            ("*/*, application/xml", "application/xml"),
            ("application/*;x=y", "application/atom+xml"),
            ("text/*", "text/xml"),
            (
                "application/atom+xml;profile=opds-catalog; kind=navigation;q=0.8, */*;q=0.1",
                "application/atom+xml;profile=opds-catalog;kind=navigation",
            ),
            ("application/xml;charset=UTF-8", "application/xml;charset=UTF-8"),
            ("application/xml;charset=utf-16", "application/xml"),
        ] {
            assert_eq!(
                negotiated_content_type(&headers(accept), TYPES).unwrap(),
                expected,
                "{accept}"
            );
        }
        assert_eq!(negotiated_content_type(&headers("text/html"), TYPES), None);
    }
}
