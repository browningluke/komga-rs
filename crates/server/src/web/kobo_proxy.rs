//! Sends requests of Kobo devices to the official store. Ports `KoboProxy.kt` and `KoboHeaders.kt`.
use super::error::ApiError;
use super::response::JSON_UTF8;
use axum::body::Body;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use bytes::{Bytes, BytesMut};
use serde_json::{Map, Value};
use std::convert::Infallible;
use std::sync::{LazyLock, OnceLock};
use std::time::Duration;

pub const X_KOBO_SYNCTOKEN: HeaderName = HeaderName::from_static("x-kobo-synctoken");
pub const X_KOBO_SYNC: HeaderName = HeaderName::from_static("x-kobo-sync");

const STORE_URL: &str = "https://storeapi.kobo.com";
const TIMEOUT: Duration = Duration::from_secs(60);
/// Much more than what the store sends.
const MAX_BODY_SIZE: usize = 32 << 20;

const HEADERS_OUT: &[HeaderName] = &[
    header::AUTHORIZATION,
    header::USER_AGENT,
    header::ACCEPT,
    header::ACCEPT_LANGUAGE,
    header::CONTENT_TYPE,
];

fn is_kobo_header(name: &HeaderName) -> bool {
    name.as_str().starts_with("x-kobo-")
}

/// What is sent to the store. An extractor.
#[derive(Clone, Debug)]
pub struct CurrentRequest {
    pub method: Method,
    /// Without the context path.
    pub uri: Uri,
    pub headers: HeaderMap,
}

impl<S: Sync> FromRequestParts<S> for CurrentRequest {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(CurrentRequest {
            method: parts.method.clone(),
            uri: parts.uri.clone(),
            headers: parts.headers.clone(),
        })
    }
}

/// The answer of the store, which is not an error.
#[derive(Debug)]
pub struct StoreResponse {
    pub status: StatusCode,
    /// Only the ones of Kobo.
    pub headers: HeaderMap,
    /// Valid JSON, sent to the device as it is.
    pub body: Option<Bytes>,
}

impl IntoResponse for StoreResponse {
    fn into_response(self) -> Response {
        match self.body {
            Some(body) => (self.status, self.headers, JSON_UTF8, body).into_response(),
            None => (self.status, self.headers, Body::empty()).into_response(),
        }
    }
}

pub struct KoboProxy {
    client: reqwest::Client,
    store_url: OnceLock<String>,
}

impl KoboProxy {
    pub fn new() -> reqwest::Result<Self> {
        let client = reqwest::Client::builder()
            .connect_timeout(TIMEOUT)
            .read_timeout(TIMEOUT)
            .referer(false)
            .build()?;
        Ok(KoboProxy {
            client,
            store_url: OnceLock::new(),
        })
    }

    /// For tests. It has to be called before the first request.
    pub fn use_store(&self, url: &str) {
        _ = self.store_url.set(url.to_owned());
    }

    /// Without the token of the device, which is the one of Komga. `raw_sync_token` is the one of the store, for
    /// requests which need it.
    ///
    /// The caller checks that the proxy is enabled. Errors of the store have the same status here.
    pub async fn proxy_current_request(
        &self,
        request: &CurrentRequest,
        body: Option<Bytes>,
        raw_sync_token: Option<&str>,
    ) -> Result<StoreResponse, ApiError> {
        let store_url = self.store_url.get_or_init(|| STORE_URL.to_owned());
        let path = path_in_store(request.uri.path()).ok_or(StatusCode::NOT_FOUND)?;
        let query = request.uri.query().map(|q| format!("?{q}")).unwrap_or_default();
        let url = format!("{store_url}{path}{query}");
        tracing::debug!("Proxy URL: {url}");

        let mut headers: HeaderMap = HeaderMap::new();
        for (name, value) in &request.headers {
            if *name != X_KOBO_SYNCTOKEN && (HEADERS_OUT.contains(name) || is_kobo_header(name)) {
                headers.append(name, value.clone());
            }
        }
        let token = raw_sync_token.filter(|t| !t.trim().is_empty());
        if let Some(token) = token.and_then(|t| t.parse().ok()) {
            headers.insert(X_KOBO_SYNCTOKEN, token);
        }
        let mut outgoing = self.client.request(request.method.clone(), url).headers(headers);
        if let Some(body) = body {
            if !request.headers.contains_key(header::CONTENT_TYPE) {
                outgoing = outgoing.header(header::CONTENT_TYPE, "application/octet-stream");
            }
            outgoing = outgoing.body(body);
        } else if matches!(request.method, Method::POST | Method::PUT | Method::PATCH) {
            // some servers refuse them without a length
            outgoing = outgoing.header(header::CONTENT_LENGTH, 0);
        }

        let mut response = outgoing.send().await.map_err(failure)?;
        let status = response.status();
        tracing::debug!("Kobo response: {status}");
        if status.is_client_error() || status.is_server_error() {
            return Err(ApiError::new(status, status.canonical_reason().unwrap_or_default()));
        }
        let mut body = BytesMut::new();
        while let Some(chunk) = response.chunk().await.map_err(failure)? {
            if body.len() + chunk.len() > MAX_BODY_SIZE {
                return Err(ApiError::internal("the answer of the Kobo store is too large"));
            }
            body.extend_from_slice(&chunk);
        }
        let body = Some(body.freeze()).filter(|b| !b.is_empty());
        if let Some(body) = &body {
            check_json(response.headers(), body)?;
        }
        let headers = response.headers().iter().filter(|(name, _)| is_kobo_header(name));
        Ok(StoreResponse {
            status,
            headers: headers.map(|(name, value)| (name.clone(), value.clone())).collect(),
            body,
        })
    }
}

/// The address can have the key of the user, so it's not logged.
fn failure(error: reqwest::Error) -> ApiError {
    let error = error.without_url();
    let cause = std::error::Error::source(&error).map(|c| format!(": {c}"));
    ApiError::internal(format!("Kobo store: {error}{}", cause.unwrap_or_default()))
}

fn check_json(headers: &HeaderMap, body: &[u8]) -> Result<(), ApiError> {
    let content_type = headers.get(header::CONTENT_TYPE).and_then(|t| t.to_str().ok());
    let name = content_type.unwrap_or_default().split(';').next().unwrap_or_default();
    let name = name.trim().to_ascii_lowercase();
    if name != "application/json" && !(name.starts_with("application/") && name.ends_with("+json")) {
        return Err(ApiError::internal(format!("the Kobo store answered with '{name}'")));
    }
    serde_json::from_slice::<serde::de::IgnoredAny>(body)
        .map(|_| ())
        .map_err(|e| ApiError::internal(format!("the answer of the Kobo store is not valid: {e}")))
}

/// What comes after `/kobo/{authToken}`. The key must never be sent to the store.
fn path_in_store(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/kobo/")?;
    Some(rest.find('/').map_or("", |i| &rest[i..]))
}

pub const IMAGE_HOST_URL: &str = "https://cdn.kobo.com/book-images";

/// The resources of the store, for when it's not used. A new copy each time, because it gets the address of the client.
pub fn native_kobo_resources() -> Map<String, Value> {
    static RESOURCES: LazyLock<Map<String, Value>> =
        LazyLock::new(|| serde_json::from_str(include_str!("../../assets/kobo_resources.json")).expect("constant"));
    RESOURCES.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_is_not_sent_to_the_store() {
        for (path, expected) in [
            ("/kobo/key/v1/library/sync", Some("/v1/library/sync")),
            ("/kobo/key@example.org/v1/x", Some("/v1/x")),
            ("/kobo/key/", Some("/")),
            ("/kobo/key", Some("")),
            ("/api/v1", None),
        ] {
            assert_eq!(path_in_store(path), expected, "{path}");
        }
    }

    #[test]
    fn resources() {
        let mut resources = native_kobo_resources();
        assert_eq!(resources["image_host"], "//cdn.kobo.com/book-images/");
        resources.insert("image_host".to_owned(), Value::Null);
        assert_ne!(native_kobo_resources()["image_host"], Value::Null);
    }
}
