//! Ports `importBooks` of `BookController.kt`.
use super::dto::{BookImportBatchDto, BookImportDto};
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::json::JsonBody;
use crate::web::security::KomgaPrincipal;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use komga_core::model::UserRole;
use komga_core::task::HIGHEST_PRIORITY;

pub fn router() -> Router<AppState> {
    Router::new().route("/api/v1/books/import", post(import_books))
}

/// Only adds tasks. Paths are checked when they run, and clients get the result as an event.
async fn import_books(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    JsonBody(batch): JsonBody<BookImportBatchDto>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    for book in batch.books {
        let BookImportDto {
            source_file,
            series_id,
            upgrade_book_id,
            destination_name,
        } = book;
        let description = source_file.clone();
        let added = state.services.task_emitter.import_book(
            source_file,
            series_id,
            batch.copy_mode,
            destination_name,
            upgrade_book_id,
            HIGHEST_PRIORITY,
        );
        if let Err(e) = added.await {
            tracing::error!("Error while creating import task for {description}: {e}");
        }
    }
    Ok(StatusCode::ACCEPTED)
}
