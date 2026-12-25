//! What happens to every request around the controllers: checks of the path, forwarded headers, CORS, error bodies,
//! caching headers, and security headers. Ports `EtagFilterConfiguration.kt`, `CorsConfiguration.kt`,
//! `KoboMissingPortFilterConfiguration.kt`, `RequestLoggingFilterConfig.kt`, and the interceptor of
//! `WebMvcConfiguration.kt`.
use super::error::{ApiError, body_without_length};
use super::request::{RequestInfo, Values, has_forwarded_headers};
use super::response::CACHE_PRIVATE;
use super::security::{FilterChain, is_under};
use crate::state::{AppState, RemoteAddress};
use axum::body::{Body, HttpBody, to_bytes};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::uri::PathAndQuery;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use md5::{Digest, Md5};

/// Put in the extensions of a response which doesn't come from a controller, like a redirect to the login page.
#[derive(Clone, Copy)]
pub struct BeforeHandler;

/// The header with the id of the session, for clients without cookies.
pub const SESSION_HEADER: &str = "X-Auth-Token";

const METHODS: &str = "GET,HEAD,POST,PUT,PATCH,DELETE,OPTIONS,TRACE";
const INVALID_CORS: &str = "Invalid CORS request";
const ACCEPT_PATCH: HeaderName = HeaderName::from_static("accept-patch");

/// This is outside of the router, because it changes the path.
pub async fn filter(State(state): State<AppState>, mut request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let is_known = matches!(
        method.as_str(),
        "GET" | "HEAD" | "POST" | "PUT" | "PATCH" | "DELETE" | "OPTIONS"
    );
    if method == Method::TRACE {
        // refused by Tomcat, and this is its list
        let allow = [(header::ALLOW, "HEAD, DELETE, POST, GET, OPTIONS, PUT")];
        return (StatusCode::BAD_REQUEST, allow).into_response();
    }
    if !is_known {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let info = match request_info(&state, &request) {
        Ok(info) => info,
        Err(response) => return *response,
    };
    let headers = request.headers().clone();
    let query = request.uri().query().map(|q| format!("?{q}")).unwrap_or_default();
    let target = format!("{}{query}", info.request_uri);
    let is_normalized = is_normalized(&info.path);
    let is_preflight = method == Method::OPTIONS
        && headers.contains_key(header::ORIGIN)
        && headers.contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    let chain = FilterChain::of(&info.path, &state.config.management.base_path).filter(|_| is_normalized);
    let mut response = if !is_normalized {
        ApiError::bad_request("No message available")
            .before_handler()
            .into_response()
    } else {
        request.extensions_mut().insert(info.clone());
        let cors = match chain {
            Some(_) => check_cors(&state.config.komga.cors_allowed_origins, is_preflight, &headers, &info),
            // the settings are only for APIs
            None if is_preflight => check_cors(&[], true, &headers, &info),
            None => Cors::default(),
        };
        let mut response = match cors.response {
            Some(response) => response,
            None => {
                set_path(&mut request, &info.path);
                let response = next.run(request).await;
                after_handler(response, &method, &headers, &info).await
            }
        };
        response.headers_mut().extend(cors.headers);
        response
    };
    if let Some(error) = response.extensions_mut().remove::<ApiError>() {
        let (parts, _) = response.into_parts();
        response = error.render(&method, &info, &headers);
        for (name, value) in &parts.headers {
            // the body is not the one the handler described, and the router adds Allow to refused requests
            let is_replaced = matches!(*name, header::CONTENT_TYPE | header::CONTENT_LENGTH | header::ALLOW);
            let is_list = matches!(*name, header::VARY | header::SET_COOKIE);
            if !is_replaced && (is_list || !response.headers().contains_key(name)) {
                response.headers_mut().append(name, value.clone());
            }
        }
    }
    match chain {
        Some(chain) => security_headers(response.headers_mut(), chain, &info),
        None if is_preflight => vary(response.headers_mut()),
        None => {}
    }
    if state.log_requests {
        log_request(&method, &target, &headers, &info);
    }
    response
}

fn request_info(state: &AppState, request: &Request) -> Result<RequestInfo, Box<Response>> {
    let config = &state.config.server;
    let headers = request.headers();
    let context_path = config.context_path.as_deref().unwrap_or_default();
    let full_path = request.uri().path();
    let remote_address = request.extensions().get::<ConnectInfo<RemoteAddress>>();
    let remote_address = remote_address
        .map(|a| a.0.0.ip().to_canonical().to_string())
        .unwrap_or_default();
    let path = match full_path.strip_prefix(context_path) {
        Some(path) if path.starts_with('/') => path,
        Some("") => {
            let info = Values::new(headers, config.ssl.is_some(), context_path, "/", remote_address);
            let location = [(header::LOCATION, format!("{}/", info.base_url()))];
            return Err(Box::new((StatusCode::FOUND, location).into_response()));
        }
        _ => return Err(Box::new(StatusCode::NOT_FOUND.into_response())),
    };
    let mut info = Values::new(headers, config.ssl.is_some(), context_path, path, remote_address);
    if is_under(path, "/kobo") && !has_forwarded_headers(headers) {
        // Kobo devices don't send the port in the Host header
        info.port = Some(kobo_port(state));
        info.remove_default_port();
    }
    if config.forward_headers && info.apply_forwarded_headers(headers).is_err() {
        return Err(Box::new(StatusCode::BAD_REQUEST.into_response()));
    }
    Ok(info.into())
}

fn kobo_port(state: &AppState) -> u16 {
    let port = state.settings.get().kobo_port.and_then(|p| p.try_into().ok());
    port.unwrap_or(state.config.server.port)
}

/// Same as `StrictHttpFirewall`: refuses paths which could be understood in several ways.
fn is_normalized(path: &str) -> bool {
    const FORBIDDEN: &[&str] = &[
        ";",
        "\\",
        "//",
        "%00",
        "%0a",
        "%0d",
        "%25",
        "%2e",
        "%2f",
        "%3b",
        "%5c",
        "%e2%80%a8",
        "%e2%80%a9",
    ];
    let lower = path.to_ascii_lowercase();
    let has_valid_escapes = lower
        .split('%')
        .skip(1)
        .all(|e| e.len() >= 2 && e.as_bytes()[..2].iter().all(u8::is_ascii_hexdigit));
    has_valid_escapes && !FORBIDDEN.iter().any(|f| lower.contains(f)) && !path.split('/').any(|s| s == "." || s == "..")
}

fn set_path(request: &mut Request, path: &str) {
    let uri = request.uri();
    if uri.path() == path && uri.scheme().is_none() {
        return;
    }
    let target = match uri.query() {
        Some(query) => format!("{path}?{query}"),
        None => path.to_string(),
    };
    if let Ok(target) = target.parse::<PathAndQuery>() {
        *request.uri_mut() = Uri::from(target);
    }
}

#[derive(Default)]
struct Cors {
    headers: HeaderMap,
    /// When the request must not go further.
    response: Option<Response>,
}

fn check_cors(allowed_origins: &[String], is_preflight: bool, headers: &HeaderMap, info: &Values) -> Cors {
    let mut cors = Cors::default();
    let Some(origin) = headers.get(header::ORIGIN) else {
        return cors;
    };
    if info.origin().as_bytes() == origin.as_bytes() {
        // there is nothing to allow, but it still ends here
        cors.response = is_preflight.then(|| StatusCode::OK.into_response());
        return cors;
    }
    let requested_method = headers.get(header::ACCESS_CONTROL_REQUEST_METHOD);
    let without_slash = |o: &[u8]| o.strip_suffix(b"/").unwrap_or(o).to_vec();
    let is_allowed = allowed_origins
        .iter()
        .any(|o| without_slash(o.as_bytes()).eq_ignore_ascii_case(&without_slash(origin.as_bytes())));
    let is_known_method = requested_method.is_none_or(|m| METHODS.split(',').any(|known| m == known));
    if allowed_origins.is_empty() && !is_preflight {
        return cors;
    }
    if !is_allowed || (is_preflight && !is_known_method) {
        let body = body_without_length(INVALID_CORS.to_string());
        cors.response = Some((StatusCode::FORBIDDEN, body).into_response());
        return cors;
    }
    let exposed = HeaderValue::from_static("Content-Disposition, X-Auth-Token");
    cors.headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin.clone());
    cors.headers.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, exposed);
    let yes = HeaderValue::from_static("true");
    cors.headers.insert(header::ACCESS_CONTROL_ALLOW_CREDENTIALS, yes);
    if is_preflight {
        let methods = HeaderValue::from_static(METHODS);
        cors.headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, methods);
        if let Some(requested) = headers.get(header::ACCESS_CONTROL_REQUEST_HEADERS) {
            cors.headers
                .insert(header::ACCESS_CONTROL_ALLOW_HEADERS, requested.clone());
        }
        let max_age = HeaderValue::from_static("1800");
        cors.headers.insert(header::ACCESS_CONTROL_MAX_AGE, max_age);
        cors.response = Some(StatusCode::OK.into_response());
    }
    cors
}

async fn after_handler(mut response: Response, method: &Method, headers: &HeaderMap, info: &Values) -> Response {
    if response.extensions().get::<BeforeHandler>().is_some() {
        // the router adds it to refused requests
        response.headers_mut().remove(header::ALLOW);
        return response;
    }
    // the router found the path, but not the method
    let error = response.extensions().get::<ApiError>();
    let mut is_handled = !error.is_some_and(|e| e.is_before_handler());
    if response.status() == StatusCode::METHOD_NOT_ALLOWED && error.is_none() {
        let allowed = response.headers().get(header::ALLOW).and_then(|a| a.to_str().ok());
        let allowed = allowed.unwrap_or_default().to_string();
        response = method_not_allowed(method, &allowed);
        is_handled = method == Method::OPTIONS;
    }
    if is_handled && (is_under(&info.path, "/api") || is_under(&info.path, "/opds")) {
        // some handlers set it too, then there are two of them
        let headers = response.headers_mut();
        let others: Vec<_> = headers.get_all(header::CACHE_CONTROL).iter().cloned().collect();
        headers.insert(header::CACHE_CONTROL, CACHE_PRIVATE);
        for value in others {
            headers.append(header::CACHE_CONTROL, value);
        }
    }
    if method == Method::GET && response.status().is_success() && has_etag(&info.path) {
        response = add_etag(response, headers).await;
    }
    response
}

/// `allowed` is a list like `GET,HEAD,POST`.
pub fn method_not_allowed(method: &Method, allowed: &str) -> Response {
    if method == Method::OPTIONS {
        let allow = [
            (header::ALLOW, format!("{allowed},OPTIONS")),
            (ACCEPT_PATCH, String::new()),
        ];
        return (StatusCode::OK, allow).into_response();
    }
    let allowed: Vec<&str> = allowed.split(',').filter(|m| *m != "HEAD").collect();
    let message = format!("Method '{method}' is not supported.");
    ApiError::new(StatusCode::METHOD_NOT_ALLOWED, message)
        .with_header(header::ALLOW, allowed.join(", "))
        .before_handler()
        .into_response()
}

fn has_etag(path: &str) -> bool {
    let segments: Vec<&str> = path.split('/').skip(1).collect();
    let is_file = matches!(
        segments[..],
        ["api", "v1", "books" | "readlists" | "series", _, "file", ..]
            | ["opds", "v1.2", "books", _, "file", ..]
            | ["kobo", _, "v1", "books", _, "file", ..]
    );
    !is_file && matches!(segments[0], "api" | "opds" | "kobo")
}

/// Same as `ShallowEtagHeaderFilter`. Bodies which are streamed are left alone.
async fn add_etag(response: Response, request_headers: &HeaderMap) -> Response {
    let is_error = response.extensions().get::<ApiError>().is_some();
    let headers = response.headers();
    let no_store = headers
        .get_all(header::CACHE_CONTROL)
        .iter()
        .any(|v| v.to_str().is_ok_and(|v| v.contains("no-store")));
    if is_error || no_store || headers.contains_key(header::ETAG) || response.body().size_hint().exact().is_none() {
        return response;
    }
    let (mut parts, body) = response.into_parts();
    let bytes = match to_bytes(body, usize::MAX).await {
        Ok(bytes) => bytes,
        Err(e) => return ApiError::internal(e).into_response(),
    };
    let etag = format!("\"0{}\"", hex::encode(Md5::digest(&bytes)));
    let is_same = request_headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .any(|v| v.trim().trim_start_matches("W/") == etag);
    parts
        .headers
        .extend(HeaderValue::try_from(etag).map(|v| (header::ETAG, v)));
    if is_same {
        parts.status = StatusCode::NOT_MODIFIED;
        parts.headers.remove(header::CONTENT_TYPE);
        parts.headers.remove(header::CONTENT_LENGTH);
        return Response::from_parts(parts, Body::empty());
    }
    Response::from_parts(parts, Body::from(bytes))
}

/// Added wherever CORS could apply, even without settings for it.
pub fn vary(headers: &mut HeaderMap) {
    for name in [
        "Origin",
        "Access-Control-Request-Method",
        "Access-Control-Request-Headers",
    ] {
        headers.append(header::VARY, HeaderValue::from_static(name));
    }
}

fn security_headers(headers: &mut HeaderMap, chain: FilterChain, info: &Values) {
    for name in [
        "Origin",
        "Access-Control-Request-Method",
        "Access-Control-Request-Headers",
    ] {
        headers.append(header::VARY, HeaderValue::from_static(name));
    }
    let frame_options = match chain {
        // for the EPUB reader
        FilterChain::Main => "SAMEORIGIN",
        FilterChain::Kobo | FilterChain::Kosync => "DENY",
    };
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::X_XSS_PROTECTION, HeaderValue::from_static("0"));
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static(frame_options));
    if info.is_secure() {
        let value = HeaderValue::from_static("max-age=31536000 ; includeSubDomains");
        headers.insert(header::STRICT_TRANSPORT_SECURITY, value);
    }
}

fn log_request(method: &Method, target: &str, headers: &HeaderMap, info: &Values) {
    let headers: Vec<String> = headers
        .iter()
        .map(|(name, value)| match name.as_str() {
            "authorization" | "cookie" | "x-auth-token" | "x-api-key" | "x-auth-user" | "x-auth-key"
            | "x-kobo-userkey" => {
                format!("{name}:\"masked\"")
            }
            "x-komga-password" => format!("{name}:\"masked\""),
            _ => format!("{name}:{value:?}"),
        })
        .collect();
    let headers = headers.join(", ");
    let target = masked_target(target);
    tracing::debug!(target: "requests", "REQUEST DATA: {method} {target}, client={}, headers=[{headers}]", info.remote_address);
}

/// Without the key of Kobo devices, which is in the path, and what an OAuth2 provider sends.
fn masked_target(target: &str) -> String {
    let (path, query) = target.split_once('?').map_or((target, None), |(p, q)| (p, Some(q)));
    let is_callback = path.contains("/login/oauth2/code/");
    let mut masked = path.to_owned();
    if let Some((before, rest)) = path.split_once("/kobo/") {
        // also in paths which are refused
        let key = rest.trim_start_matches('/');
        let slashes = &rest[..rest.len() - key.len()];
        let after = key.find('/').map_or("", |i| &key[i..]);
        let shown = if key.is_empty() { "" } else { "masked" };
        masked = format!("{before}/kobo/{slashes}{shown}{after}");
    }
    match query {
        Some(_) if is_callback => masked + "?masked",
        Some(query) => format!("{masked}?{query}"),
        None => masked,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_ambiguous_paths() {
        for path in ["/", "/api/v1/books", "/a%20b", "/%C3%89", "/a.b/..c", "/x/"] {
            assert!(is_normalized(path), "{path}");
        }
        for path in [
            "/x;a=b",
            "//x",
            "/a//b",
            "/./x",
            "/a/..",
            "/x%2Fy",
            "/%2e%2e/x",
            "/%zz",
            "/%2",
            "/%25",
            "/a%5cb",
            "/%00",
        ] {
            assert!(!is_normalized(path), "{path}");
        }
    }

    #[test]
    fn secrets_in_addresses_are_not_logged() {
        for (target, expected) in [
            ("/kobo/SECRET/v1/library/sync?a=b", "/kobo/masked/v1/library/sync?a=b"),
            ("/komga/kobo/SECRET", "/komga/kobo/masked"),
            ("/kobo/SECRET?a=/b", "/kobo/masked?a=/b"),
            // refused, but still logged
            ("//kobo//SECRET/v1", "//kobo//masked/v1"),
            ("/a/../kobo/SECRET;x/v1", "/a/../kobo/masked/v1"),
            (
                "/login/oauth2/code/google?code=SECRET&state=SECRET",
                "/login/oauth2/code/google?masked",
            ),
            (
                "/komga/login/oauth2/code/x?code=SECRET",
                "/komga/login/oauth2/code/x?masked",
            ),
            ("/login/oauth2/code/x", "/login/oauth2/code/x"),
            ("/api/v1/books?search=kobo", "/api/v1/books?search=kobo"),
            ("/kobo", "/kobo"),
            ("/kobo/", "/kobo/"),
        ] {
            assert_eq!(masked_target(target), expected);
        }
    }

    #[test]
    fn files_have_no_etag() {
        for path in [
            "/api/v1/books/1/file",
            "/api/v1/series/1/file/x",
            "/kobo/token/v1/books/1/file/epub",
            "/js/x",
            "/sse/v1",
        ] {
            assert!(!has_etag(path), "{path}");
        }
        for path in [
            "/api/v1/books/1",
            "/opds/v2/books/1/file",
            "/kobo/token/v1/library/sync",
            "/api/v1/books/file",
        ] {
            assert!(has_etag(path), "{path}");
        }
    }
}
