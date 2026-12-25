//! Ports `SyncPointController.kt`.
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::negotiation::{JSON, produces};
use crate::web::params::Params;
use crate::web::security::KomgaPrincipal;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::delete;
use komga_db::dao::sync_point;

pub fn router() -> Router<AppState> {
    let route = delete(delete_sync_points_for_current_user);
    produces(JSON, Router::new().route("/api/v1/syncpoints/me", route))
}

/// A Kobo then syncs from scratch.
async fn delete_sync_points_for_current_user(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> Result<StatusCode, ApiError> {
    let key_ids = params.list("key_id").unwrap_or_default();
    let mut c = state.db.begin().await?;
    match key_ids.is_empty() {
        true => sync_point::delete_by_user_id(&mut c, &principal.user.id).await?,
        false => sync_point::delete_by_user_id_and_api_key_ids(&mut c, &principal.user.id, &key_ids).await?,
    }
    c.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
