//! Ports the package `interfaces.api.opds`.
pub mod opds_common;
pub mod opds_generator;
pub mod v1;
pub mod v2;

use crate::state::AppState;
use axum::Router;

pub fn router() -> Router<AppState> {
    Router::new()
        .merge(opds_common::router())
        .merge(v1::router())
        .merge(v2::router())
}
