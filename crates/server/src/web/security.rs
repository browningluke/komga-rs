//! Who can access what. Ports the rules of `SecurityConfiguration.kt` and `KomgaPrincipal.kt`.
//!
//! Authentication puts a [`KomgaPrincipal`] in the extensions of the request. Without one, only public paths work.
use super::error::ApiError;
use super::filters::BeforeHandler;
use super::negotiation;
use super::request::RequestInfo;
use crate::api::opds::opds_generator;
use crate::state::AppState;
use axum::extract::{FromRequestParts, OptionalFromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use komga_core::model::{ApiKey, KomgaUser, UserRole};
use std::convert::Infallible;
use std::sync::Arc;

/// An extractor for `@AuthenticationPrincipal`. Use `Option<KomgaPrincipal>` on public paths.
#[derive(Clone, Debug)]
pub struct KomgaPrincipal {
    pub user: Arc<KomgaUser>,
    /// The key which was used for this request, if there was one.
    pub api_key: Option<Arc<ApiKey>>,
}

impl KomgaPrincipal {
    pub fn new(user: KomgaUser) -> Self {
        KomgaPrincipal {
            user: Arc::new(user),
            api_key: None,
        }
    }

    pub fn has_role(&self, role: UserRole) -> bool {
        self.user.roles.contains(&role)
    }

    /// Same as `@PreAuthorize("hasRole('...')")`.
    pub fn require(&self, role: UserRole) -> Result<(), ApiError> {
        match self.has_role(role) {
            true => Ok(()),
            false => Err(forbidden()),
        }
    }
}

impl<S: Sync> FromRequestParts<S> for KomgaPrincipal {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, ApiError> {
        parts.extensions.get().cloned().ok_or_else(unauthorized)
    }
}

impl<S: Sync> OptionalFromRequestParts<S> for KomgaPrincipal {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Option<Self>, Infallible> {
        Ok(parts.extensions.get().cloned())
    }
}

/// The filter chains of Spring Security. Other paths have none, like the web interfaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterChain {
    Main,
    Kobo,
    Kosync,
}

impl FilterChain {
    pub fn of(path: &str, management_path: &str) -> Option<Self> {
        let main = ["/api", "/opds", "/sse", "/oauth2/authorization", "/login/oauth2/code"];
        if main.iter().any(|p| is_under(path, p)) || (!management_path.is_empty() && is_under(path, management_path)) {
            Some(FilterChain::Main)
        } else if is_under(path, "/kobo") {
            Some(FilterChain::Kobo)
        } else if is_under(path, "/koreader") {
            Some(FilterChain::Kosync)
        } else {
            None
        }
    }
}

/// Same as the pattern `/parent/**`.
pub fn is_under(path: &str, parent: &str) -> bool {
    path.strip_prefix(parent)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Paths which don't need a user.
fn is_public(path: &str) -> bool {
    const PUBLIC: &[&str] = &[
        "/api/v1/claim",
        "/api/v1/oauth2/providers",
        "/api/v1/client-settings/global/list",
        "/opds/v2/auth",
    ];
    PUBLIC.contains(&path)
        || is_under(path, "/api/v1/fonts/resource")
        // `/api/v1/books/{bookId}/resource/**`
        || path
            .strip_prefix("/api/v1/books/")
            .and_then(|rest| rest.split_once('/'))
            .is_some_and(|(_, rest)| is_under(rest, "resource"))
}

/// In the extensions of the response when a request was refused because it has no user.
#[derive(Clone, Copy)]
pub struct AnonymousRefused;

/// Refuses requests before they are routed, so that unknown paths are not found only for users.
pub async fn authorize(State(state): State<AppState>, info: RequestInfo, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let management_path = &state.config.management.base_path;
    let principal: Option<&KomgaPrincipal> = request.extensions().get();
    let has_role = |role| principal.is_some_and(|p| p.has_role(role));
    let chain = FilterChain::of(path, management_path);
    let is_allowed = match chain {
        None => true,
        Some(FilterChain::Kobo) => has_role(UserRole::KoboSync),
        Some(FilterChain::Kosync) => has_role(UserRole::KoreaderSync),
        Some(FilterChain::Main) if is_public(path) => true,
        Some(FilterChain::Main) if !management_path.is_empty() && is_under(path, management_path) => {
            is_under(&path[management_path.len()..], "/health") || has_role(UserRole::Admin)
        }
        // the valid ones were handled by the authentication
        Some(FilterChain::Main) if is_under(path, "/oauth2") || is_under(path, "/login") => false,
        Some(FilterChain::Main) => principal.is_some(),
    };
    if is_allowed {
        return next.run(request).await;
    }
    if principal.is_some() {
        return forbidden().before_handler().into_response();
    }
    let mut response = match chain {
        Some(FilterChain::Main) => entry_point(path, &info, request.headers(), state.oauth2.is_enabled()),
        _ => forbidden().before_handler().into_response(),
    };
    response.extensions_mut().insert(AnonymousRefused);
    response
}

/// Asks the client to log in. The first match wins, and the document of OPDS is the default, like with the
/// `DelegatingAuthenticationEntryPoint` of the original server.
fn entry_point(path: &str, info: &RequestInfo, headers: &HeaderMap, has_login_page: bool) -> Response {
    if !is_under(path, "/opds/v2") {
        if is_script(headers) || accepts_api_response(headers) {
            return basic_entry_point(headers);
        }
        let pages = ["application/xhtml+xml", "image/*", "text/html", "text/plain"];
        if has_login_page && accepts_one_of(headers, &pages) {
            return redirect(&format!("{}/login", info.base_url()));
        }
    }
    opds_generator::authentication_entry_point(info)
}

/// Asks for HTTP Basic, except scripts: browsers would show their own dialog.
pub fn basic_entry_point(headers: &HeaderMap) -> Response {
    let error = match is_script(headers) {
        true => ApiError::from(StatusCode::UNAUTHORIZED).without_body(),
        false => unauthorized(),
    };
    error.before_handler().into_response()
}

pub fn redirect(location: &str) -> Response {
    // the host is chosen by the client
    let Ok(location) = HeaderValue::try_from(location) else {
        return ApiError::bad_request("Invalid host").before_handler().into_response();
    };
    let mut response = (StatusCode::FOUND, [(header::LOCATION, location)]).into_response();
    response.extensions_mut().insert(BeforeHandler);
    response
}

pub fn is_script(headers: &HeaderMap) -> bool {
    headers.get("x-requested-with").is_some_and(|v| v == "XMLHttpRequest")
}

/// Whether the client is not a browser, as decided by `HttpBasicConfigurer`.
pub fn accepts_api_response(headers: &HeaderMap) -> bool {
    const TYPES: &[&str] = &[
        "application/atom+xml",
        "application/x-www-form-urlencoded",
        "application/json",
        "application/octet-stream",
        "application/xml",
        "multipart/form-data",
        "text/xml",
    ];
    let Ok(ranges) = negotiation::accept(headers) else {
        return false;
    };
    match ranges.first() {
        None => true,
        Some(first) if first.is_all() && !first.has_parameters => true,
        Some(_) => !ranges.iter().any(|r| r.is_compatible_with("text/html")) && accepts_one_of(headers, TYPES),
    }
}

/// `*/*` and invalid headers don't count.
fn accepts_one_of(headers: &HeaderMap, types: &[&str]) -> bool {
    let ranges = negotiation::accept(headers).unwrap_or_default();
    let mut ranges = ranges.iter().filter(|r| !r.is_all());
    ranges.any(|range| types.iter().any(|t| range.is_compatible_with(t)))
}

/// Whether the original server remembers the refused page, for which it creates a session.
pub fn is_page_remembered(path: &str, headers: &HeaderMap) -> bool {
    let is_icon = path.rsplit('/').next().is_some_and(|name| name.starts_with("favicon."));
    let others = ["application/json", "multipart/form-data", "text/event-stream"];
    !is_icon && !is_script(headers) && !accepts_one_of(headers, &others)
}

fn unauthorized() -> ApiError {
    let challenge = HeaderValue::from_static("Basic realm=\"Realm\"");
    ApiError::new(StatusCode::UNAUTHORIZED, "Unauthorized").with_header(header::WWW_AUTHENTICATE, challenge)
}

pub fn forbidden() -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "Forbidden")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_chains() {
        let chain = |path: &str| FilterChain::of(path, "/actuator");
        for path in [
            "/api",
            "/api/v1/x",
            "/opds/v2/auth",
            "/sse/v1/events",
            "/actuator/info",
            "/oauth2/authorization/x",
        ] {
            assert_eq!(chain(path), Some(FilterChain::Main), "{path}");
        }
        assert_eq!(chain("/kobo/x"), Some(FilterChain::Kobo));
        assert_eq!(chain("/koreader/x"), Some(FilterChain::Kosync));
        for path in ["/", "/apifoo", "/API/v1", "/js/app.js", "/login", "/actuators"] {
            assert_eq!(chain(path), None, "{path}");
        }
    }

    #[test]
    fn public_paths() {
        for path in [
            "/api/v1/claim",
            "/api/v1/books/1/resource/a/b.woff",
            "/api/v1/books/1/resource",
            "/api/v1/fonts/resource/a/css",
        ] {
            assert!(is_public(path), "{path}");
        }
        for path in [
            "/api/v1/claim/x",
            "/api/v1/books/resource/x",
            "/api/v1/books/1/2/resource/x",
            "/api/v1/books/1/resources",
        ] {
            assert!(!is_public(path), "{path}");
        }
    }
}
