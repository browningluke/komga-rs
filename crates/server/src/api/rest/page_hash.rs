//! Ports `PageHashController.kt`.
use super::dto::{PageHashCreationDto, PageHashKnownDto, PageHashMatchDto, PageHashUnknownDto};
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::json::{JsonBody, PageJson, ValidJson};
use crate::web::negotiation::{JPEG, JSON, produces};
use crate::web::params::Params;
use crate::web::response::media_type_or_default;
use crate::web::security::KomgaPrincipal;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use indexmap::IndexMap;
use komga_core::model::{BookPage, BookPageNumbered, PageHashKnown, UserRole, now};
use komga_core::page::Pageable;
use komga_core::task::DEFAULT_PRIORITY;
use komga_db::dao;
use komga_service::page_hash_lifecycle;

pub fn router() -> Router<AppState> {
    let json = Router::new()
        .route(
            "/api/v1/page-hashes",
            get(get_known_page_hashes).put(create_or_update_known_page_hash),
        )
        .route("/api/v1/page-hashes/unknown", get(get_unknown_page_hashes))
        .route("/api/v1/page-hashes/{pageHash}", get(get_page_hash_matches))
        .route(
            "/api/v1/page-hashes/{pageHash}/delete-all",
            post(delete_duplicate_pages_by_page_hash),
        )
        .route(
            "/api/v1/page-hashes/{pageHash}/delete-match",
            post(delete_single_match_by_page_hash),
        );
    let jpeg = Router::new()
        .route(
            "/api/v1/page-hashes/{pageHash}/thumbnail",
            get(get_known_page_hash_thumbnail),
        )
        .route(
            "/api/v1/page-hashes/unknown/{pageHash}/thumbnail",
            get(get_unknown_page_hash_thumbnail),
        );
    produces(JSON, json).merge(produces(JPEG, jpeg))
}

async fn get_known_page_hashes(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> Result<Json<PageJson<PageHashKnownDto>>, ApiError> {
    let actions = params.enums("action")?;
    principal.require(UserRole::Admin)?;
    let mut c = state.db.read().await?;
    let page = dao::page_hash::find_all_known(&mut c, actions.as_deref(), &params.pageable()).await?;
    Ok(Json(PageJson(page.map(PageHashKnownDto::from))))
}

async fn get_known_page_hash_thumbnail(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(page_hash): Path<String>,
) -> Result<Response, ApiError> {
    principal.require(UserRole::Admin)?;
    let thumbnail = dao::page_hash::get_known_thumbnail(&mut state.db.read().await?, &page_hash).await?;
    let thumbnail = thumbnail.ok_or(StatusCode::NOT_FOUND)?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg")], thumbnail).into_response())
}

async fn get_unknown_page_hashes(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> Result<Json<PageJson<PageHashUnknownDto>>, ApiError> {
    principal.require(UserRole::Admin)?;
    let page = dao::page_hash::find_all_unknown(&mut state.db.read().await?, &params.pageable()).await?;
    Ok(Json(PageJson(page.map(PageHashUnknownDto::from))))
}

async fn get_page_hash_matches(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(page_hash): Path<String>,
    params: Params,
) -> Result<Json<PageJson<PageHashMatchDto>>, ApiError> {
    principal.require(UserRole::Admin)?;
    let mut c = state.db.read().await?;
    let page = dao::page_hash::find_matches_by_hash(&mut c, &page_hash, &params.pageable()).await?;
    Ok(Json(PageJson(page.map(PageHashMatchDto::from))))
}

async fn get_unknown_page_hash_thumbnail(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(page_hash): Path<String>,
    params: Params,
) -> Result<Response, ApiError> {
    let resize = params.opt_int("resize")?;
    principal.require(UserRole::Admin)?;
    let resize = resize
        .map(|size| u32::try_from(size).ok().filter(|s| *s > 0))
        .map(|size| size.ok_or_else(|| ApiError::internal("the size must be positive")))
        .transpose()?;
    let page = page_hash_lifecycle::get_page(&state.services, &page_hash, resize).await?;
    let page = page.ok_or(StatusCode::NOT_FOUND)?;
    let content_type = media_type_or_default(Some(&page.media_type));
    Ok(([(header::CONTENT_TYPE, content_type)], page.bytes).into_response())
}

async fn create_or_update_known_page_hash(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    ValidJson(page_hash): ValidJson<PageHashCreationDto>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let now = now();
    let page_hash = PageHashKnown {
        hash: page_hash.hash,
        size: page_hash.size.filter(|s| *s >= 0),
        action: page_hash.action,
        delete_count: 0,
        match_count: 0,
        created_date: now,
        last_modified_date: now,
    };
    page_hash_lifecycle::create_or_update(&state.services, &page_hash).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn delete_duplicate_pages_by_page_hash(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(page_hash): Path<String>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let mut c = state.db.read().await?;
    let matches = dao::page_hash::find_matches_by_hash(&mut c, &page_hash, &Pageable::unpaged()).await?;
    drop(c);
    let mut to_remove: IndexMap<String, Vec<BookPageNumbered>> = IndexMap::new();
    for found in matches.content {
        let page = to_page(
            &page_hash,
            found.file_name,
            found.media_type,
            found.file_size,
            found.page_number,
        );
        to_remove.entry(found.book_id).or_default().push(page);
    }
    let emitter = &state.services.task_emitter;
    emitter.remove_duplicate_pages(to_remove, DEFAULT_PRIORITY).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn delete_single_match_by_page_hash(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(page_hash): Path<String>,
    JsonBody(found): JsonBody<PageHashMatchDto>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let page = to_page(
        &page_hash,
        found.file_name,
        found.media_type,
        found.file_size,
        found.page_number,
    );
    let to_remove = IndexMap::from([(found.book_id, vec![page])]);
    let emitter = &state.services.task_emitter;
    emitter.remove_duplicate_pages(to_remove, DEFAULT_PRIORITY).await?;
    Ok(StatusCode::ACCEPTED)
}

fn to_page(hash: &str, file_name: String, media_type: String, file_size: i64, page_number: i32) -> BookPageNumbered {
    BookPageNumbered {
        page: BookPage {
            file_name,
            media_type,
            dimension: None,
            file_hash: hash.to_owned(),
            file_size: Some(file_size),
        },
        page_number,
    }
}
