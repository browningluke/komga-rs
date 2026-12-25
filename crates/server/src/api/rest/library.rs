//! Ports `LibraryController.kt`.
use super::dto::{LibraryCreationDto, LibraryDto, LibraryUpdateDto};
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::json::ValidJson;
use crate::web::negotiation::{JSON, produces};
use crate::web::params::Params;
use crate::web::security::KomgaPrincipal;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use komga_core::Error;
use komga_core::model::{Book, BookMetadataPatchCapability, Library, UserRole};
use komga_core::page::Pageable;
use komga_core::search::{BookCondition, Equality, SearchContext};
use komga_core::task::{HIGH_PRIORITY, HIGHEST_PRIORITY};
use komga_db::dao;
use komga_service::library_lifecycle;
use std::io::ErrorKind;

pub fn router() -> Router<AppState> {
    let library = get(get_library_by_id)
        .put(update_library_by_id)
        .patch(update_library_by_id)
        .delete(delete_library_by_id);
    let routes = Router::new()
        .route("/api/v1/libraries", get(get_libraries).post(add_library))
        .route("/api/v1/libraries/{libraryId}", library)
        .route("/api/v1/libraries/{libraryId}/scan", post(library_scan))
        .route("/api/v1/libraries/{libraryId}/analyze", post(library_analyze))
        .route(
            "/api/v1/libraries/{libraryId}/metadata/refresh",
            post(library_refresh_metadata),
        )
        .route("/api/v1/libraries/{libraryId}/empty-trash", post(library_empty_trash));
    produces(JSON, routes)
}

async fn find_library(state: &AppState, id: &str) -> Result<Library, ApiError> {
    let library = dao::library::find_by_id_or_null(&mut state.db.read().await?, id).await?;
    library.ok_or_else(|| StatusCode::NOT_FOUND.into())
}

async fn get_libraries(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
) -> Result<Json<Vec<LibraryDto>>, ApiError> {
    let user = &principal.user;
    let mut c = state.db.read().await?;
    let mut libraries = match user.can_access_all_libraries() {
        true => dao::library::find_all(&mut c).await?,
        false => {
            let ids: Vec<String> = user.shared_libraries_ids.iter().cloned().collect();
            dao::library::find_all_by_ids(&mut c, &ids).await?
        }
    };
    libraries.sort_by_cached_key(|l| l.name.to_lowercase());
    let to_dto = |library| LibraryDto::new(library, user.is_admin());
    Ok(Json(libraries.into_iter().map(to_dto).collect()))
}

async fn get_library_by_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(library_id): Path<String>,
) -> Result<Json<LibraryDto>, ApiError> {
    let library = find_library(&state, &library_id).await?;
    match principal.user.can_access_library(&library) {
        true => Ok(Json(LibraryDto::new(library, principal.user.is_admin()))),
        false => Err(StatusCode::FORBIDDEN.into()),
    }
}

/// A root which doesn't exist is a mistake in the request, and not something which was not found.
fn invalid_library(error: Error) -> ApiError {
    match error {
        Error::Io(e) if e.kind() == ErrorKind::NotFound => ApiError::bad_request(e.to_string()),
        error => error.into(),
    }
}

async fn add_library(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    ValidJson(library): ValidJson<LibraryCreationDto>,
) -> Result<Json<LibraryDto>, ApiError> {
    principal.require(UserRole::Admin)?;
    let library = library.into_domain()?;
    let created = library_lifecycle::add_library(&state.services, &library).await;
    Ok(Json(LibraryDto::new(created.map_err(invalid_library)?, true)))
}

async fn update_library_by_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(library_id): Path<String>,
    ValidJson(library): ValidJson<LibraryUpdateDto>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let to_update = library.patch(find_library(&state, &library_id).await?)?;
    let update = library_lifecycle::update_library(&state.services, &to_update);
    update.await.map_err(invalid_library)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_library_by_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(library_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let library = find_library(&state, &library_id).await?;
    library_lifecycle::delete_library(&state.services, &library).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn library_scan(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(library_id): Path<String>,
    params: Params,
) -> Result<StatusCode, ApiError> {
    let deep = params.bool("deep", false)?;
    principal.require(UserRole::Admin)?;
    let library = find_library(&state, &library_id).await?;
    let emitter = &state.services.task_emitter;
    emitter.scan_library(&library.id, deep, HIGHEST_PRIORITY).await?;
    Ok(StatusCode::ACCEPTED)
}

/// Empty when the library doesn't exist, which is not an error.
async fn find_books(state: &AppState, library_id: String) -> Result<Vec<Book>, ApiError> {
    let condition = BookCondition::LibraryId(Equality::Is { value: library_id });
    let (context, all) = (SearchContext::empty(), Pageable::unpaged());
    let mut c = state.db.read().await?;
    let books = dao::book::find_all_by_condition(&mut c, Some(&condition), &context, &all).await?;
    Ok(books.content)
}

async fn library_analyze(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(library_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let books = find_books(&state, library_id).await?;
    state.services.task_emitter.analyze_book(&books, HIGH_PRIORITY).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn library_refresh_metadata(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(library_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let series_ids = dao::series::find_all_ids_by_library_id(&mut state.db.read().await?, &library_id).await?;
    let books = find_books(&state, library_id).await?;
    let emitter = &state.services.task_emitter;
    let capabilities = BookMetadataPatchCapability::ALL;
    emitter
        .refresh_book_metadata(&books, capabilities, HIGH_PRIORITY)
        .await?;
    emitter.refresh_book_local_artwork(&books, HIGH_PRIORITY).await?;
    emitter.refresh_series_local_artwork(series_ids, HIGH_PRIORITY).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn library_empty_trash(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(library_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let library = find_library(&state, &library_id).await?;
    let emitter = &state.services.task_emitter;
    emitter.empty_trash(&library.id, HIGH_PRIORITY).await?;
    Ok(StatusCode::ACCEPTED)
}
