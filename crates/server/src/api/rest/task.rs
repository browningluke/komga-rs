//! Ports `TaskController.kt`.
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::negotiation::{JSON, produces};
use crate::web::security::KomgaPrincipal;
use axum::extract::State;
use axum::routing::delete;
use axum::{Json, Router};
use komga_core::model::UserRole;
use komga_db::dao::tasks;

pub fn router() -> Router<AppState> {
    produces(JSON, Router::new().route("/api/v1/tasks", delete(empty_task_queue)))
}

/// Returns the number of tasks which were cancelled. Those which are running are not.
async fn empty_task_queue(State(state): State<AppState>, principal: KomgaPrincipal) -> Result<Json<u64>, ApiError> {
    principal.require(UserRole::Admin)?;
    let mut c = state.services.databases.tasks.begin().await?;
    let count = tasks::delete_all_without_owner(&mut c).await?;
    c.commit().await?;
    Ok(Json(count))
}
