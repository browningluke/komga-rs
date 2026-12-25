//! The web interfaces, and everything which is not an API. Ports the package `interfaces.mvc`, the resource handlers of
//! `WebMvcConfiguration.kt`, and the endpoints of springdoc.
mod index;
mod openapi;
mod resources;

pub use index::WebInterfaces;

use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::filters::method_not_allowed;
use crate::web::request::RequestInfo;
use axum::Router;
use axum::extract::State;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};

pub fn router() -> Router<AppState> {
    Router::new()
        .merge(index::router())
        .merge(resources::router())
        .merge(openapi::router())
}

/// For unknown paths: an error for APIs, and the web interface for the others, which has its own routes.
/// Ports `ResourceNotFoundController.kt`.
pub async fn not_found(State(state): State<AppState>, info: RequestInfo, method: Method) -> Response {
    let path = info.request_uri.to_ascii_lowercase();
    if ["/api", "/opds", "/sse"].iter().any(|api| path.starts_with(api)) {
        let message = format!("No endpoint {method} {}.", info.request_uri);
        return ApiError::new(StatusCode::NOT_FOUND, message)
            .before_handler()
            .into_response();
    }
    match method {
        Method::GET | Method::HEAD => index::index(State(state), info).await,
        _ => method_not_allowed(&method, "GET,HEAD"),
    }
}
