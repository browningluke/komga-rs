//! What the client asked for, as seen from outside of a reverse proxy. Ports the parts of `ForwardedHeaderFilter` and
//! `ServletUriComponentsBuilder` which are used, and `KoboMissingPortFilter.kt`.
use super::error::ApiError;
use super::negotiation::InvalidHeader;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, header};
use std::sync::Arc;

/// An extractor. It is cheap to clone.
#[derive(Clone, Debug)]
pub struct RequestInfo(Arc<Values>);

#[derive(Clone, Debug, PartialEq)]
pub struct Values {
    pub scheme: String,
    pub host: String,
    /// `None` for the default port of the scheme.
    pub port: Option<u16>,
    /// What clients have to add before all paths: empty, or like `/komga`.
    pub context_path: String,
    /// Still encoded, without the context path. Controllers are mapped on this one.
    pub path: String,
    /// Still encoded, with the context path.
    pub request_uri: String,
    /// Usually an IP address, but this comes from the client when there is a proxy.
    pub remote_address: String,
    /// The one seen by the last proxy. Clients can't choose it, unless they reach the server without the proxy.
    pub nearest_address: String,
}

impl std::ops::Deref for RequestInfo {
    type Target = Values;

    fn deref(&self) -> &Values {
        &self.0
    }
}

impl From<Values> for RequestInfo {
    fn from(values: Values) -> Self {
        RequestInfo(Arc::new(values))
    }
}

impl<S: Sync> FromRequestParts<S> for RequestInfo {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, ApiError> {
        let info = parts.extensions.get::<RequestInfo>().cloned();
        info.ok_or_else(|| ApiError::internal("the filters are missing"))
    }
}

const FORWARDED_HEADERS: &[&str] = &[
    "Forwarded",
    "X-Forwarded-Host",
    "X-Forwarded-Port",
    "X-Forwarded-Proto",
    "X-Forwarded-Prefix",
    "X-Forwarded-Ssl",
    "X-Forwarded-For",
];

pub fn has_forwarded_headers(headers: &HeaderMap) -> bool {
    FORWARDED_HEADERS.iter().any(|name| headers.contains_key(*name))
}

impl Values {
    /// Without the forwarded headers.
    pub fn new(headers: &HeaderMap, secure: bool, context_path: &str, path: &str, remote_address: String) -> Self {
        let host = headers
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .unwrap_or_default();
        let mut values = Values {
            scheme: if secure { "https" } else { "http" }.into(),
            host: "localhost".into(),
            port: None,
            context_path: context_path.into(),
            path: path.into(),
            request_uri: format!("{context_path}{path}"),
            nearest_address: remote_address.clone(),
            remote_address,
        };
        if !host.is_empty() {
            // an invalid port is ignored
            let _ = values.set_host(host);
        }
        values.remove_default_port();
        values
    }

    /// Replaces the values with the ones of the reverse proxy. The error is for an invalid port.
    pub fn apply_forwarded_headers(&mut self, headers: &HeaderMap) -> Result<(), InvalidHeader> {
        let get = |name: &str| {
            headers
                .get(name)
                .and_then(|h| h.to_str().ok())
                .filter(|h| !h.trim().is_empty())
        };
        let first = |name: &str| get(name).and_then(|h| h.split(',').map(str::trim).find(|h| !h.is_empty()));
        let is_ssl = get("X-Forwarded-Ssl").is_some_and(|h| h.eq_ignore_ascii_case("on"));
        let forwarded = get("Forwarded");

        let scheme = match forwarded {
            Some(forwarded) => directive(forwarded, "proto"),
            None => first("X-Forwarded-Proto"),
        };
        if let Some(scheme) = scheme.or(is_ssl.then_some("https")) {
            self.scheme = scheme.to_string();
            self.port = None;
        }
        let host = match forwarded {
            Some(forwarded) => directive(forwarded, "host"),
            None => first("X-Forwarded-Host"),
        };
        if let Some(host) = host {
            self.port = None;
            self.set_host(host)?;
        }
        if let (None, Some(port)) = (forwarded, first("X-Forwarded-Port")) {
            self.port = Some(port.parse().map_err(|_| InvalidHeader)?);
        }
        self.remove_default_port();

        let address = match forwarded {
            Some(forwarded) => directive(forwarded, "for").map(|a| split_port(a).0),
            None => first("X-Forwarded-For"),
        };
        if let Some(address) = address {
            self.remote_address = address.to_string();
        }
        // proxies add to the end, after what the client sent. Most of them don't know `Forwarded` and let it through
        let last = |name: &str| {
            // not `to_str`: a client could make it fail
            let value = String::from_utf8_lossy(headers.get_all(name).iter().next_back()?.as_bytes());
            let last = value.rsplit(',').map(str::trim).find(|v| !v.is_empty());
            last.map(String::from)
        };
        let nearest = last("X-Forwarded-For").or_else(|| directive(&last("Forwarded")?, "for").map(String::from));
        if let Some(address) = nearest {
            self.nearest_address = address;
        }

        let prefixes: Vec<&str> = headers
            .get_all("X-Forwarded-Prefix")
            .iter()
            .filter_map(|h| h.to_str().ok())
            .flat_map(|h| h.split(','))
            .map(|p| p.trim().trim_end_matches('/'))
            .filter(|p| !p.is_empty())
            .collect();
        if headers.contains_key("X-Forwarded-Prefix") && prefixes.iter().all(|p| p.starts_with('/')) {
            self.context_path = prefixes.concat();
            self.request_uri = format!("{}{}", self.context_path, self.path);
        }
        Ok(())
    }

    fn set_host(&mut self, host: &str) -> Result<(), InvalidHeader> {
        let (host, port) = split_port(host);
        self.host = host.to_string();
        if let Some(port) = port {
            self.port = Some(port.parse().map_err(|_| InvalidHeader)?);
        }
        Ok(())
    }

    pub fn remove_default_port(&mut self) {
        if matches!(
            (self.scheme.as_str(), self.port),
            ("http", Some(80)) | ("https", Some(443))
        ) {
            self.port = None;
        }
    }

    pub fn is_secure(&self) -> bool {
        self.scheme == "https"
    }

    /// `https://example.org:8443`
    pub fn origin(&self) -> String {
        match self.port {
            Some(port) => format!("{}://{}:{port}", self.scheme, self.host),
            None => format!("{}://{}", self.scheme, self.host),
        }
    }

    /// Same as `ServletUriComponentsBuilder.fromCurrentContextPath()`: links are made of this and a path.
    pub fn base_url(&self) -> String {
        format!("{}{}", self.origin(), self.context_path)
    }
}

/// `host`, `host:port`, `[::1]`, or `[::1]:port`
fn split_port(host: &str) -> (&str, Option<&str>) {
    match host.rsplit_once(':') {
        Some((name, port)) if !port.contains(']') => (name, Some(port)),
        _ => (host, None),
    }
}

/// The first value in a header like `for=1.2.3.4;proto=https, for=...`.
fn directive<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    header.split([';', ',']).find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        let value = value.trim().trim_matches('"').trim();
        (key.trim().eq_ignore_ascii_case(name) && !value.is_empty()).then_some(value)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn forwarded(headers: &[(&'static str, &str)]) -> Result<Values, InvalidHeader> {
        let headers: HeaderMap = [("host", "komga:25600")]
            .iter()
            .chain(headers)
            .map(|(k, v)| {
                (
                    header::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                    header::HeaderValue::from_bytes(v.as_bytes()).unwrap(),
                )
            })
            .collect();
        let mut values = Values::new(&headers, false, "", "/x", "10.0.0.1".into());
        // the last one wins in tests which replace the host
        if let Some(host) = headers.get_all("host").iter().next_back() {
            values.port = None;
            values.set_host(host.to_str().unwrap()).unwrap();
            values.remove_default_port();
        }
        values.apply_forwarded_headers(&headers)?;
        Ok(values)
    }

    #[test]
    fn same_urls_as_the_original() {
        for (headers, expected) in [
            (&[][..], "http://komga:25600"),
            (&[("x-forwarded-proto", "https")], "https://komga"),
            (
                &[("x-forwarded-proto", "https"), ("x-forwarded-host", "foo.com")],
                "https://foo.com",
            ),
            (
                &[("x-forwarded-proto", "https"), ("x-forwarded-host", "foo.com:8443")],
                "https://foo.com:8443",
            ),
            (
                &[
                    ("x-forwarded-proto", "https,http"),
                    ("x-forwarded-host", "foo.com, bar.com"),
                    ("x-forwarded-port", "444,555"),
                ],
                "https://foo.com:444",
            ),
            (&[("x-forwarded-port", "444")], "http://komga:444"),
            (&[("x-forwarded-host", "foo.com")], "http://foo.com"),
            (&[("x-forwarded-host", "[::1]:99")], "http://[::1]:99"),
            (&[("x-forwarded-ssl", "on")], "https://komga"),
            (
                &[("forwarded", "proto=https;host=foo.com:444;for=1.2.3.4")],
                "https://foo.com:444",
            ),
            (
                &[("forwarded", "proto=https;host=\"foo.com\", proto=http;host=bar.com")],
                "https://foo.com",
            ),
            (
                &[("forwarded", "host=foo.com"), ("x-forwarded-proto", "https")],
                "http://foo.com",
            ),
            (&[("host", "foo.com:80")], "http://foo.com"),
            (&[("host", "foo.com:443")], "http://foo.com:443"),
            (
                &[("host", "foo.com:443"), ("x-forwarded-proto", "https")],
                "https://foo.com",
            ),
            (
                &[("host", "foo.com:80"), ("x-forwarded-proto", "https")],
                "https://foo.com",
            ),
        ] {
            assert_eq!(forwarded(headers).unwrap().origin(), expected, "{headers:?}");
        }
        assert!(forwarded(&[("x-forwarded-port", "zz")]).is_err());
    }

    #[test]
    fn same_prefixes_as_the_original() {
        for (prefix, expected) in [("/a", "/a/x"), ("/a/", "/a/x"), ("/a,/b", "/a/b/x"), ("/", "/x")] {
            assert_eq!(
                forwarded(&[("x-forwarded-prefix", prefix)]).unwrap().request_uri,
                expected
            );
        }
    }

    #[test]
    fn same_addresses_as_the_original() {
        for (name, value, expected) in [
            ("x-forwarded-for", "1.2.3.4", "1.2.3.4"),
            ("x-forwarded-for", "1.2.3.4, 5.6.7.8", "1.2.3.4"),
            ("x-forwarded-for", "1.2.3.4:99", "1.2.3.4:99"),
            ("forwarded", "for=\"[2001:db8::1]:44\"", "[2001:db8::1]"),
            ("forwarded", "for=9.9.9.9;proto=http", "9.9.9.9"),
            ("forwarded", "proto=http", "10.0.0.1"),
        ] {
            assert_eq!(forwarded(&[(name, value)]).unwrap().remote_address, expected);
        }
    }

    #[test]
    fn clients_can_not_choose_the_nearest_address() {
        let spoofed = ("forwarded", "for=6.6.6.6");
        for (headers, expected) in [
            (&[][..], "10.0.0.1"),
            (&[("x-forwarded-for", "6.6.6.6, 1.2.3.4")], "1.2.3.4"),
            (
                &[("x-forwarded-for", "6.6.6.6"), ("x-forwarded-for", "1.2.3.4")],
                "1.2.3.4",
            ),
            (&[spoofed, ("x-forwarded-for", "1.2.3.4")], "1.2.3.4"),
            (&[("forwarded", "for=6.6.6.6, for=1.2.3.4;proto=http")], "1.2.3.4"),
            (&[spoofed, ("x-forwarded-for", "é, 1.2.3.4")], "1.2.3.4"),
        ] {
            assert_eq!(forwarded(headers).unwrap().nearest_address, expected, "{headers:?}");
        }
    }
}
