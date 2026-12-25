//! Ports `TransientBooksController.kt`. Only for administrators, because it reads files outside of the libraries.
use super::dto::{ScanRequestDto, TransientBookDto};
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::json::JsonBody;
use crate::web::negotiation::{JSON, produces};
use crate::web::params::path_int;
use crate::web::response::{check_not_modified, media_type_or_default, not_modified, not_modified_headers};
use crate::web::security::KomgaPrincipal;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Local;
use komga_core::Error;
use komga_core::model::{TransientBook, UserRole};
use komga_core::url::url_to_path;
use komga_service::transient_book_lifecycle as lifecycle;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::sync::Arc;

pub fn router() -> Router<AppState> {
    let json = Router::new()
        .route("/api/v1/transient-books", post(scan_transient_books))
        .route("/api/v1/transient-books/{id}/analyze", post(analyze_transient_book));
    let pages = Router::new().route(
        "/api/v1/transient-books/{id}/pages/{pageNumber}",
        get(get_page_by_transient_book_id),
    );
    produces(JSON, json).merge(pages)
}

async fn scan_transient_books(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    JsonBody(request): JsonBody<ScanRequestDto>,
) -> Result<Json<Vec<TransientBookDto>>, ApiError> {
    principal.require(UserRole::Admin)?;
    let mut books = lifecycle::scan_and_persist(&state.services, &request.path).await?;
    // in the order of Java, which compares bytes and not the names of directories
    books.sort_by_cached_key(|b| url_to_path(&b.book.url).map(|p| p.as_os_str().as_bytes().to_vec()));
    let to_dto = |book: Arc<TransientBook>| TransientBookDto::try_from(Arc::unwrap_or_clone(book));
    Ok(Json(books.into_iter().map(to_dto).collect::<Result<_, _>>()?))
}

async fn analyze_transient_book(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
) -> Result<Json<TransientBookDto>, ApiError> {
    principal.require(UserRole::Admin)?;
    let book = find(&state, &id)?;
    let analyzed = lifecycle::analyze_and_persist(&state.services, &book).await?;
    Ok(Json(Arc::unwrap_or_clone(analyzed).try_into()?))
}

async fn get_page_by_transient_book_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((id, number)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let number = path_int("pageNumber", &number)?;
    principal.require(UserRole::Admin)?;
    let book = find(&state, &id)?;
    // like in the original, the local time is sent as if it was UTC
    let last_modified = book.media.last_modified_date.and_utc().with_timezone(&Local);
    let last_modified = last_modified.naive_local().and_utc();
    if check_not_modified(&method, &headers, last_modified) {
        return Ok(not_modified(last_modified));
    }
    let page = lifecycle::get_book_page(&book, number).await.map_err(|e| match e {
        Error::IndexOutOfBounds(_) | Error::MediaNotReady => e.into(),
        Error::Io(ref io) if io.kind() == ErrorKind::NotFound => e.into(),
        // the original only handles the ones above
        e => ApiError::internal(e),
    })?;
    let content_type = [(header::CONTENT_TYPE, media_type_or_default(Some(&page.media_type)))];
    Ok((content_type, not_modified_headers(last_modified), page.bytes).into_response())
}

fn find(state: &AppState, id: &str) -> Result<Arc<TransientBook>, ApiError> {
    let book = state.services.transient_books.find_by_id_or_null(id);
    book.ok_or_else(|| StatusCode::NOT_FOUND.into())
}
