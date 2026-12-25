//! Ports the package `interfaces.api.opds.v1`.
mod dto;
pub mod opds;

use crate::state::AppState;
use axum::Router;

pub fn router() -> Router<AppState> {
    Router::new().merge(opds::router())
}
