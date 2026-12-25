//! Reads and writes cookies, with the same attributes as `DefaultCookieSerializer` and Spring Security.
use super::request::Values;
use axum::http::{HeaderMap, HeaderValue, header};
use base64::Engine;
use base64::alphabet::STANDARD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use base64::prelude::BASE64_STANDARD;
use chrono::{DateTime, TimeDelta, Utc};
use komga_core::config::SessionCookie;
use std::time::Duration;

/// Like Java: the padding is optional.
pub fn decode_base64(text: &str) -> Option<String> {
    const ENGINE: GeneralPurpose = GeneralPurpose::new(
        &STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    String::from_utf8(ENGINE.decode(text).ok()?).ok()
}

/// All the values of a cookie. Browsers send several ones when their paths are different.
pub fn values<'a>(headers: &'a HeaderMap, name: &str) -> Vec<&'a str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .flat_map(|h| h.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .filter(|(key, _)| *key == name)
        .map(|(_, value)| value)
        .collect()
}

/// The ids in the session cookies, which are in base64.
pub fn session_ids(headers: &HeaderMap, config: &SessionCookie) -> Vec<String> {
    values(headers, &config.name)
        .into_iter()
        .filter_map(decode_base64)
        .collect()
}

/// `None` as id removes the cookie.
pub fn session(config: &SessionCookie, info: &Values, id: Option<&str>) -> HeaderValue {
    let value = id.map(|id| BASE64_STANDARD.encode(id)).unwrap_or_default();
    let mut cookie = format!("{}={value}", config.name);
    if id.is_none() {
        cookie += "; Max-Age=0; Expires=Thu, 1 Jan 1970 00:00:00 GMT";
    } else if let Some(max_age) = config.max_age {
        // days don't have a leading zero here
        cookie += &expiration(max_age, "%a, %-d %b %Y %H:%M:%S GMT");
    }
    if let Some(domain) = &config.domain {
        cookie += &format!("; Domain={domain}");
    }
    cookie += &format!("; Path={}", config.path.as_deref().unwrap_or(path(info)));
    if config.secure.unwrap_or(info.is_secure()) {
        cookie += "; Secure";
    }
    if config.http_only.unwrap_or(true) {
        cookie += "; HttpOnly";
    }
    match config.same_site.as_deref() {
        None | Some("lax") => cookie += "; SameSite=Lax",
        Some("strict") => cookie += "; SameSite=Strict",
        Some("none") => cookie += "; SameSite=None",
        Some(_) => {}
    }
    to_header(cookie)
}

/// Same as `AbstractRememberMeServices.setCookie`, with `SameSite`: this cookie is enough to log in.
pub fn remember_me(name: &str, info: &Values, value: &str, max_age: Duration) -> HeaderValue {
    let expiration = expiration(max_age, "%a, %d %b %Y %H:%M:%S GMT");
    to_header(format!(
        "{name}={value}{expiration}{}; HttpOnly; SameSite=Lax",
        scope(info)
    ))
}

/// Same as `CookieClearingLogoutHandler` and `AbstractRememberMeServices.cancelCookie`.
pub fn cleared(name: &str, info: &Values) -> HeaderValue {
    let expiration = "; Max-Age=0; Expires=Thu, 01 Jan 1970 00:00:10 GMT";
    to_header(format!("{name}={expiration}{}", scope(info)))
}

fn expiration(max_age: Duration, format: &str) -> String {
    let date = TimeDelta::from_std(max_age)
        .ok()
        .and_then(|age| Utc::now().checked_add_signed(age))
        .unwrap_or(DateTime::<Utc>::MAX_UTC);
    format!("; Max-Age={}; Expires={}", max_age.as_secs(), date.format(format))
}

fn scope(info: &Values) -> String {
    let secure = if info.is_secure() { "; Secure" } else { "" };
    format!("; Path={}{secure}", path(info))
}

fn path(info: &Values) -> &str {
    match info.context_path.as_str() {
        "" => "/",
        path => path,
    }
}

/// The path can come from a header of the client, so it's not always valid.
fn to_header(cookie: String) -> HeaderValue {
    HeaderValue::try_from(cookie).unwrap_or(HeaderValue::from_static(""))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(scheme: &str, context_path: &str) -> Values {
        let mut info = Values::new(&HeaderMap::new(), scheme == "https", context_path, "/x", String::new());
        info.port = None;
        info
    }

    fn config() -> SessionCookie {
        SessionCookie {
            name: "KOMGA-SESSION".into(),
            max_age: None,
            path: None,
            domain: None,
            secure: None,
            http_only: None,
            same_site: None,
        }
    }

    #[test]
    fn attributes_follow_the_configuration_and_the_request() {
        let http = info("http", "");
        assert_eq!(
            session(&config(), &http, Some("id")),
            "KOMGA-SESSION=aWQ=; Path=/; HttpOnly; SameSite=Lax"
        );
        assert_eq!(
            session(&config(), &info("https", "/komga"), None),
            "KOMGA-SESSION=; Max-Age=0; Expires=Thu, 1 Jan 1970 00:00:00 GMT; Path=/komga; Secure; HttpOnly; SameSite=Lax"
        );
        let custom = SessionCookie {
            path: Some("/a".into()),
            domain: Some("example.org".into()),
            secure: Some(true),
            http_only: Some(false),
            same_site: Some("none".into()),
            ..config()
        };
        assert_eq!(
            session(&custom, &http, Some("id")),
            "KOMGA-SESSION=aWQ=; Domain=example.org; Path=/a; Secure; SameSite=None"
        );
        let omitted = SessionCookie {
            same_site: Some("omitted".into()),
            ..config()
        };
        assert_eq!(
            session(&omitted, &http, Some("id")),
            "KOMGA-SESSION=aWQ=; Path=/; HttpOnly"
        );
        assert_eq!(
            cleared("a", &info("https", "/komga")),
            "a=; Max-Age=0; Expires=Thu, 01 Jan 1970 00:00:10 GMT; Path=/komga; Secure"
        );
        let cookie = remember_me("a", &http, "b", Duration::from_secs(60));
        let cookie = cookie.to_str().unwrap();
        assert!(
            cookie.starts_with("a=b; Max-Age=60; Expires=") && cookie.ends_with(" GMT; Path=/; HttpOnly; SameSite=Lax")
        );
        // longer than what dates can have
        assert!(remember_me("a", &http, "b", Duration::MAX).to_str().is_ok());
    }

    #[test]
    fn reads_all_cookies() {
        let mut headers = HeaderMap::new();
        headers.append("cookie", "a=1; KOMGA-SESSION=aWQ=;b=2".parse().unwrap());
        headers.append("cookie", "KOMGA-SESSION=???; KOMGA-SESSION=aWQy; a=".parse().unwrap());
        assert_eq!(values(&headers, "a"), ["1", ""]);
        assert_eq!(session_ids(&headers, &config()), ["id", "id2"]);
    }
}
