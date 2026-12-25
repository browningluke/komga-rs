//! Who can access what. Ports the rules of `SecurityConfiguration.kt` and `KomgaPrincipal.kt`.
//!
//! Authentication puts a [`KomgaPrincipal`] in the extensions of the request. Without one, only public paths work.
use super::error::ApiError;
use crate::state::AppState;
use axum::extract::{FromRequestParts, OptionalFromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use komga_core::model::{KomgaUser, UserRole};
use std::convert::Infallible;
use std::sync::Arc;

/// An extractor for `@AuthenticationPrincipal`. Use `Option<KomgaPrincipal>` on public paths.
#[derive(Clone, Debug)]
pub struct KomgaPrincipal {
    pub user: Arc<KomgaUser>,
}

impl KomgaPrincipal {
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
        || is_under(path, "/oauth2/authorization")
        || is_under(path, "/login/oauth2/code")
        // `/api/v1/books/{bookId}/resource/**`
        || path
            .strip_prefix("/api/v1/books/")
            .and_then(|rest| rest.split_once('/'))
            .is_some_and(|(_, rest)| is_under(rest, "resource"))
}

/// Refuses requests before they are routed, so that unknown paths are not found only for users.
pub async fn authorize(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let management_path = &state.config.management.base_path;
    let principal: Option<&KomgaPrincipal> = request.extensions().get();
    let has_role = |role| principal.is_some_and(|p| p.has_role(role));
    let error = match FilterChain::of(path, management_path) {
        None => None,
        Some(FilterChain::Kobo) => (!has_role(UserRole::KoboSync)).then(forbidden),
        Some(FilterChain::Kosync) => (!has_role(UserRole::KoreaderSync)).then(forbidden),
        Some(FilterChain::Main) if is_public(path) => None,
        Some(FilterChain::Main) if !management_path.is_empty() && is_under(path, management_path) => {
            let is_health = is_under(&path[management_path.len()..], "/health");
            match principal {
                _ if is_health || has_role(UserRole::Admin) => None,
                Some(_) => Some(forbidden()),
                None => Some(unauthorized()),
            }
        }
        Some(FilterChain::Main) => principal.is_none().then(unauthorized),
    };
    let Some(error) = error else {
        return next.run(request).await;
    };
    let is_script = request
        .headers()
        .get("x-requested-with")
        .is_some_and(|v| v == "XMLHttpRequest");
    if is_script && error.status() == StatusCode::UNAUTHORIZED {
        // browsers would ask for a password if there was a WWW-Authenticate header
        let error = ApiError::from(StatusCode::UNAUTHORIZED);
        return error.without_body().before_handler().into_response();
    }
    error.before_handler().into_response()
}

fn unauthorized() -> ApiError {
    let challenge = HeaderValue::from_static("Basic realm=\"Realm\"");
    ApiError::new(StatusCode::UNAUTHORIZED, "Unauthorized").with_header(header::WWW_AUTHENTICATE, challenge)
}

fn forbidden() -> ApiError {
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
