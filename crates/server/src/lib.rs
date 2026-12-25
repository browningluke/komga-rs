//! The web server.
pub mod actuator;
pub mod api;
pub mod background;
pub mod copy_to_postgresql;
pub mod logging;
pub mod mvc;
pub mod server;
pub mod state;
pub mod web;

use axum::Router;
use axum::extract::{DefaultBodyLimit, Request};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use state::AppState;

/// Everything between the network and the controllers.
pub fn app(state: AppState) -> Router {
    let controllers = Router::new()
        .merge(api::router())
        .merge(actuator::router(&state.config.management))
        .merge(mvc::router())
        .fallback(mvc::not_found)
        // extractors have their own limits
        .layer(DefaultBodyLimit::disable())
        // the last one runs first
        .layer(from_fn_with_state(state.clone(), web::security::authorize))
        .layer(from_fn_with_state(state.clone(), web::authentication::authenticate))
        .layer(from_fn(finish_changes))
        .with_state(state.clone());
    Router::new()
        .fallback_service(controllers)
        .layer(from_fn_with_state(state, web::filters::filter))
}

/// Changes are finished even if the client doesn't wait for the answer, like in the original. Otherwise they would stop
/// in the middle, or without telling the search index.
async fn finish_changes(request: Request, next: Next) -> Response {
    if request.method().is_safe() {
        return next.run(request).await;
    }
    let response = tokio::spawn(next.run(request)).await;
    response.unwrap_or_else(|e| web::error::ApiError::internal(e).into_response())
}
