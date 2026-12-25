//! The web server.
pub mod api;
pub mod logging;
pub mod mvc;
pub mod server;
pub mod state;
pub mod web;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::middleware::from_fn_with_state;
use state::AppState;

/// Everything between the network and the controllers.
pub fn app(state: AppState) -> Router {
    let controllers = Router::new()
        .merge(api::router())
        .merge(mvc::router())
        .fallback(mvc::not_found)
        // extractors have their own limits
        .layer(DefaultBodyLimit::disable())
        // authentication has to be added after this line, to run before the authorization
        .layer(from_fn_with_state(state.clone(), web::security::authorize))
        .with_state(state.clone());
    Router::new()
        .fallback_service(controllers)
        .layer(from_fn_with_state(state, web::filters::filter))
}
