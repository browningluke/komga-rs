//! The web server.
pub mod api;
pub mod background;
pub mod copy_to_postgresql;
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
        // the last one runs first
        .layer(from_fn_with_state(state.clone(), web::security::authorize))
        .layer(from_fn_with_state(state.clone(), web::authentication::authenticate))
        .with_state(state.clone());
    Router::new()
        .fallback_service(controllers)
        .layer(from_fn_with_state(state, web::filters::filter))
}
