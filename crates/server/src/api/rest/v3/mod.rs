//! Ports the package `interfaces.api.rest.v3`. Errors are problem details.
pub mod referential_v3;

use crate::state::AppState;
use axum::Router;

pub fn router() -> Router<AppState> {
    Router::new().merge(referential_v3::router())
}
