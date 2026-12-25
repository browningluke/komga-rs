//! Errors returned by handlers, with the same bodies as Spring. Ports `ErrorHandlingControllerAdvice.kt`,
//! `ApiV3ErrorHandlingControllerAdvice.kt`, and the error page of Spring Boot.
use super::negotiation::{self, MediaRange};
use super::request::RequestInfo;
use axum::body::Body;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use futures::stream;
use serde::Serialize;
use serde_json::json;
use std::convert::Infallible;

/// A handler fails with `Err(StatusCode::NOT_FOUND)?` or `Err(ApiError::new(StatusCode::NOT_FOUND, "Book not found"))`.
///
/// The body needs the request, so it is only written by [`crate::web::filters`].
#[derive(Clone, Debug)]
pub struct ApiError(Box<Inner>);

#[derive(Clone, Debug)]
struct Inner {
    status: StatusCode,
    message: String,
    /// Only for problem details, which leave it out when there is nothing to say.
    detail: Option<String>,
    body: ErrorBody,
    headers: HeaderMap,
    before_handler: bool,
}

#[derive(Clone, Debug)]
enum ErrorBody {
    Default,
    Violations(Vec<Violation>),
    Problem,
    Empty,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Violation {
    pub field_name: String,
    pub message: String,
}

impl ApiError {
    /// Same as `ResponseStatusException(status, reason)`.
    pub fn new(status: StatusCode, reason: impl Into<String>) -> Self {
        let reason = reason.into();
        ApiError(Box::new(Inner {
            status,
            message: reason.clone(),
            detail: Some(reason),
            body: ErrorBody::Default,
            headers: HeaderMap::new(),
            before_handler: false,
        }))
    }

    pub fn bad_request(reason: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, reason)
    }

    /// The cause is only logged.
    pub fn internal(cause: impl std::fmt::Display) -> Self {
        tracing::error!("Unexpected error: {cause}");
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error")
    }

    /// Failed validation of a body or parameters. In API v3, add [`ApiError::with_detail`] for parameters, with the same
    /// text as `ApiV3ErrorHandlingControllerAdvice.kt`.
    pub fn violations(violations: Vec<Violation>) -> Self {
        let mut error = Self::new(StatusCode::BAD_REQUEST, "Validation failed").with_detail("Invalid request content.");
        error.0.body = ErrorBody::Violations(violations);
        error
    }

    /// Always a problem detail, like uploads which are too large.
    pub fn problem(status: StatusCode, detail: impl Into<String>) -> Self {
        let mut error = Self::new(status, detail);
        error.0.body = ErrorBody::Problem;
        error
    }

    /// Only the status and headers.
    pub fn without_body(mut self) -> Self {
        self.0.body = ErrorBody::Empty;
        self
    }

    /// Text of the error for API v3, when it's not the same.
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.0.detail = Some(detail.into());
        self
    }

    pub fn with_header(mut self, name: HeaderName, value: impl TryInto<HeaderValue>) -> Self {
        if let Ok(value) = value.try_into() {
            self.0.headers.insert(name, value);
        }
        self
    }

    /// The original server finds these before it calls the controller, so the response has no `Cache-Control`.
    pub fn before_handler(mut self) -> Self {
        self.0.before_handler = true;
        self
    }

    pub fn is_before_handler(&self) -> bool {
        self.0.before_handler
    }

    pub fn status(&self) -> StatusCode {
        self.0.status
    }

    pub fn message(&self) -> &str {
        &self.0.message
    }

    /// The names in the violations.
    pub fn field_names(&self) -> impl Iterator<Item = &str> {
        let violations = match &self.0.body {
            ErrorBody::Violations(violations) => violations.as_slice(),
            _ => &[],
        };
        violations.iter().map(|v| v.field_name.as_str())
    }

    /// Writes the body, in the format the client accepts.
    pub fn render(self, method: &Method, info: &RequestInfo, headers: &HeaderMap) -> Response {
        let Inner {
            status,
            message,
            detail,
            body,
            headers: extra_headers,
            before_handler,
        } = *self.0;
        // only errors known by Spring are problem details in API v3
        let is_v3 = info.path.starts_with("/api/v3/") && !before_handler && status != StatusCode::INTERNAL_SERVER_ERROR;
        let is_default = matches!(body, ErrorBody::Default) && !is_v3;
        let (content_type, body) = match body {
            ErrorBody::Violations(violations) if !is_v3 => {
                json_body("application/json", &json!({ "violations": violations }))
            }
            ErrorBody::Empty => (None, String::new()),
            ErrorBody::Default if !is_v3 => default_body(status, &message, info, headers),
            body => {
                let mut problem =
                    json!({"type": "about:blank", "title": reason_phrase(status), "status": status.as_u16()});
                if let Some(detail) = detail {
                    problem["detail"] = detail.into();
                }
                problem["instance"] = info.request_uri.as_str().into();
                if let ErrorBody::Violations(violations) = body {
                    let violation = |v: &Violation| json!({"field": v.field_name, "message": v.message});
                    problem["violations"] = violations.iter().map(violation).collect();
                }
                json_body("application/problem+json", &problem)
            }
        };
        let is_unsized = is_default && !body.is_empty();
        let mut response = Response::new(if method == Method::HEAD {
            Body::empty()
        } else if is_unsized {
            body_without_length(body)
        } else {
            Body::from(body)
        });
        *response.status_mut() = status;
        *response.headers_mut() = extra_headers;
        if let Some(content_type) = content_type {
            if content_type.as_bytes().starts_with(b"text/html") {
                let language = HeaderValue::from_static("en-US");
                response.headers_mut().insert(header::CONTENT_LANGUAGE, language);
            } else if !has_safe_extension(&info.path) {
                // Spring protects against files downloaded with a name chosen by the attacker
                let value = HeaderValue::from_static("inline;filename=f.txt");
                response.headers_mut().insert(header::CONTENT_DISPOSITION, value);
            }
            response.headers_mut().insert(header::CONTENT_TYPE, content_type);
        }
        response
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = self.0.status.into_response();
        response.extensions_mut().insert(self);
        response
    }
}

/// Same as `ResponseStatusException(status)`.
impl From<StatusCode> for ApiError {
    fn from(status: StatusCode) -> Self {
        let name = status.canonical_reason().unwrap_or_default().to_uppercase();
        let mut error = Self::new(status, format!("{} {}", status.as_u16(), name.replace([' ', '-'], "_")));
        error.0.detail = None;
        error
    }
}

impl From<komga_db::DbError> for ApiError {
    fn from(error: komga_db::DbError) -> Self {
        Self::internal(error)
    }
}

/// Controllers of the original catch most of these, and answer with the code or the message.
/// Where one of them uses another status, the handler has to map the error itself.
impl From<komga_core::Error> for ApiError {
    fn from(error: komga_core::Error) -> Self {
        use komga_core::Error::*;
        match &error {
            DirectoryNotFound { code, .. }
            | DuplicateName { code, .. }
            | PathContainedInPath { code, .. }
            | ComicRackList { code, .. }
                if !code.is_empty() =>
            {
                Self::bad_request(code.as_str())
            }
            DirectoryNotFound { .. }
            | DuplicateName { .. }
            | PathContainedInPath { .. }
            | ComicRackList { .. }
            | MediaUnsupported { .. }
            | InvalidArgument(_) => Self::bad_request(error.to_string()),
            UserEmailAlreadyExists { .. } => Self::bad_request("A user with this email already exists"),
            IndexOutOfBounds(_) => Self::bad_request("Page number does not exist"),
            MediaNotReady => Self::new(StatusCode::NOT_FOUND, "Book analysis failed"),
            ImageConversion { .. } => Self::new(StatusCode::NOT_FOUND, error.to_string()),
            NoThumbnailFound | EntryNotFound(_) => StatusCode::NOT_FOUND.into(),
            Io(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tracing::warn!("File not found: {e}");
                Self::new(StatusCode::NOT_FOUND, "File not found, it may have moved")
            }
            Coded { .. } | BookConversion(_) | Configuration(_) | IllegalState(_) | Io(_) | Internal(_) => {
                Self::internal(error)
            }
        }
    }
}

/// The names used by Spring.
fn reason_phrase(status: StatusCode) -> &'static str {
    match status {
        StatusCode::RANGE_NOT_SATISFIABLE => "Requested range not satisfiable",
        _ => status.canonical_reason().unwrap_or_default(),
    }
}

fn json_body(content_type: &str, body: &serde_json::Value) -> (Option<HeaderValue>, String) {
    (HeaderValue::from_str(content_type).ok(), body.to_string())
}

/// Ports `BasicErrorController`. The body is empty when the client accepts none of the formats.
fn default_body(
    status: StatusCode,
    message: &str,
    info: &RequestInfo,
    headers: &HeaderMap,
) -> (Option<HeaderValue>, String) {
    let now = Utc::now();
    let error = reason_phrase(status);
    let timestamp = now.format("%Y-%m-%dT%H:%M:%S%.3f+00:00").to_string();
    let json = |content_type: &str| {
        let body = json!({
            "timestamp": timestamp,
            "status": status.as_u16(),
            "error": error,
            "message": message,
            "path": info.request_uri,
        });
        json_body(content_type, &body)
    };
    let accept = match negotiation::accept(headers) {
        Ok(accept) if accept.is_empty() => return json("application/json"),
        Ok(accept) => accept,
        Err(_) => return (None, String::new()),
    };
    if accept
        .iter()
        .any(|a| a.kind == "text" && matches!(a.subtype.as_str(), "html" | "*"))
    {
        return (
            Some(HeaderValue::from_static("text/html;charset=UTF-8")),
            whitelabel_page(status, error, message, now),
        );
    }
    let is_xml = |a: &MediaRange| matches!(a.kind.as_str(), "application" | "text") && a.subtype == "xml";
    for range in &accept {
        let name = format!("{}/{}", range.kind, range.subtype);
        if matches!(name.as_str(), "*/*" | "application/*" | "application/json") {
            return json("application/json");
        }
        if range.kind == "application" && range.subtype.ends_with("+json") {
            return json(&name);
        }
        if is_xml(range) || (range.kind == "application" && range.subtype.ends_with("+xml")) {
            let charset = if is_xml(range) { ";charset=UTF-8" } else { "" };
            let body = format!(
                "<Map><timestamp>{timestamp}</timestamp><status>{}</status><error>{error}</error>\
                 <message>{}</message><path>{}</path></Map>",
                status.as_u16(),
                escape_html(message),
                escape_html(&info.request_uri),
            );
            return (HeaderValue::from_str(&format!("{name}{charset}")).ok(), body);
        }
    }
    (None, String::new())
}

fn whitelabel_page(status: StatusCode, error: &str, message: &str, now: DateTime<Utc>) -> String {
    format!(
        "<html><body><h1>Whitelabel Error Page</h1><p>This application has no explicit mapping for /error, so you are \
         seeing this as a fallback.</p><div id='created'>{}</div><div>There was an unexpected error (type={error}, \
         status={}).</div><div>{}</div></body></html>",
        now.format("%a %b %d %H:%M:%S GMT %Y"),
        status.as_u16(),
        escape_html(message),
    )
}

/// Same as `HtmlUtils.htmlEscape` for the characters with a meaning.
pub fn escape_html(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            c => escaped.push(c),
        }
    }
    escaped
}

/// The original writes most errors directly, so clients don't get their length.
pub fn body_without_length(body: String) -> Body {
    Body::from_stream(stream::iter([Ok::<_, Infallible>(body)]))
}

pub fn has_safe_extension(path: &str) -> bool {
    // images, text, and formats based on XML
    const SAFE: &str = "txt text yml properties csv json xml atom rss png jpe jpeg jpg gif wbmp bmp ico webp svg avif \
                        xhtml opf ncx";
    let name = path.rsplit('/').next().unwrap_or_default();
    match name.rsplit_once('.') {
        Some((_, "")) => true,
        Some((_, extension)) => SAFE.split(' ').any(|safe| extension.eq_ignore_ascii_case(safe)),
        None => true,
    }
}
