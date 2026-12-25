//! The controllers. Ports the package `interfaces.api` and `interfaces.sse`: one module for each controller, all registered.
pub mod common_book;
pub mod content_restriction_checker;
pub mod dto;
pub mod kobo;
pub mod kosync;
pub mod opds;
pub mod rest;
pub mod search;
pub mod sse;
pub mod web_pub_generator;

use crate::state::AppState;
use axum::Router;

pub fn router() -> Router<AppState> {
    Router::new()
        .merge(common_book::router())
        .merge(kobo::router())
        .merge(kosync::router())
        .merge(opds::router())
        .merge(rest::router())
        .merge(sse::router())
}
