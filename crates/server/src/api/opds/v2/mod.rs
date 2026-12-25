//! Ports the package `interfaces.api.opds.v2`.
mod dto;
pub mod opds2;

use crate::state::AppState;
use axum::Router;

pub fn router() -> Router<AppState> {
    Router::new().merge(opds2::router())
}
