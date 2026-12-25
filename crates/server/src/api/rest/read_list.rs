//! Ports `ReadListController.kt`.
use super::dto::{
    ReadListCreationDto, ReadListRequestMatchDto, ReadListUpdateDto, TachiyomiReadProgressUpdateDto,
    ThumbnailReadListDto,
};
use super::series_collection::{
    boolean, find_poster, page_request, page_request_sorted_by, poster, search_entities_ids, uploaded_thumbnail,
};
use crate::state::AppState;
use crate::web::download::{ZipEntry, zip_archive};
use crate::web::error::ApiError;
use crate::web::json::{PageJson, ValidJson};
use crate::web::multipart::Upload;
use crate::web::negotiation::{JPEG, JSON, OCTET_STREAM, produces};
use crate::web::params::Params;
use crate::web::security::KomgaPrincipal;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use komga_core::dto::{BookDto, ReadListDto, TachiyomiReadProgressDto};
use komga_core::event::DomainEvent;
use komga_core::model::{KomgaUser, ReadList, UserRole};
use komga_core::page::Pageable;
use komga_core::search::{AuthorMatch, BookCondition, Equality, EqualityNullable, SearchContext};
use komga_core::task::LuceneEntity;
use komga_db::dao::thumbnail::{self, ThumbnailOwner};
use komga_db::dao::{book, book_dto, read_list, read_progress_dto};
use komga_service::{book_lifecycle, read_list_lifecycle as lifecycle};
use std::collections::BTreeMap;

pub fn router() -> Router<AppState> {
    let read_list = get(get_read_list_by_id)
        .patch(update_read_list_by_id)
        .delete(delete_read_list_by_id);
    let posters = get(get_read_list_thumbnails).post(add_user_uploaded_read_list_thumbnail);
    let progress = get(get_mihon_read_progress_by_read_list_id).put(update_mihon_read_progress_by_read_list_id);
    let routes = Router::new()
        .route("/api/v1/readlists", get(get_read_lists).post(create_read_list))
        .route("/api/v1/readlists/match/comicrack", post(match_comic_rack_list))
        .route("/api/v1/readlists/{id}", read_list)
        .route("/api/v1/readlists/{id}/books", get(get_books_by_read_list_id))
        .route(
            "/api/v1/readlists/{id}/books/{bookId}/previous",
            get(get_book_sibling_previous_in_read_list),
        )
        .route(
            "/api/v1/readlists/{id}/books/{bookId}/next",
            get(get_book_sibling_next_in_read_list),
        )
        .route("/api/v1/readlists/{id}/read-progress/tachiyomi", progress)
        .route("/api/v1/readlists/{id}/thumbnails", posters)
        .route(
            "/api/v1/readlists/{id}/thumbnails/{thumbnailId}",
            delete(delete_user_uploaded_read_list_thumbnail),
        )
        .route(
            "/api/v1/readlists/{id}/thumbnails/{thumbnailId}/selected",
            put(mark_read_list_thumbnail_selected),
        );
    let images = Router::new()
        .route("/api/v1/readlists/{id}/thumbnail", get(get_read_list_thumbnail))
        .route(
            "/api/v1/readlists/{id}/thumbnails/{thumbnailId}",
            get(get_read_list_thumbnail_by_id),
        );
    let file = Router::new().route("/api/v1/readlists/{id}/file", get(download_read_list_as_zip));
    produces(JSON, routes)
        .merge(produces(JPEG, images))
        .merge(produces(OCTET_STREAM, file))
}

async fn get_read_lists(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> Result<Json<PageJson<ReadListDto>>, ApiError> {
    let search_term = params.text("search");
    let page_request = page_request(&params, search_term.as_deref())?;
    let library_ids = principal
        .user
        .authorized_library_ids(params.list("library_id").as_deref());
    let found = search_entities_ids(&state, search_term, LuceneEntity::ReadList).await?;
    let page = read_list::find_all(
        &mut state.db.read().await?,
        &SearchContext::new(&principal.user),
        &page_request,
        library_ids.as_deref(),
        found,
    )
    .await?;
    Ok(Json(PageJson(page.map(ReadListDto::from))))
}

/// Not found if the user can't see any of its books.
async fn find_read_list(state: &AppState, user: &KomgaUser, id: &str) -> Result<ReadList, ApiError> {
    let mut c = state.db.read().await?;
    let read_list = read_list::find_by_id_or_null(&mut c, id, &SearchContext::new(user)).await?;
    read_list.ok_or_else(|| StatusCode::NOT_FOUND.into())
}

async fn get_read_list_by_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
) -> Result<Json<ReadListDto>, ApiError> {
    Ok(Json(find_read_list(&state, &principal.user, &id).await?.into()))
}

async fn get_read_list_thumbnail(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let read_list = find_read_list(&state, &principal.user, &id).await?;
    Ok(poster(
        lifecycle::get_thumbnail_bytes(&state.services, &read_list).await?,
    ))
}

async fn get_read_list_thumbnail_by_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((id, thumbnail_id)): Path<(String, String)>,
) -> Result<impl IntoResponse, ApiError> {
    let read_list = find_read_list(&state, &principal.user, &id).await?;
    let poster = find_poster(&state, ThumbnailOwner::ReadList, &read_list.id, &thumbnail_id).await?;
    // whatever the format is, like the original
    let headers = [(header::CONTENT_TYPE, "image/jpeg")];
    Ok((headers, poster.thumbnail.unwrap_or_default()))
}

async fn get_read_list_thumbnails(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
) -> Result<Json<Vec<ThumbnailReadListDto>>, ApiError> {
    find_read_list(&state, &principal.user, &id).await?;
    let mut c = state.db.read().await?;
    let posters = thumbnail::find_all_by_owner_id(&mut c, ThumbnailOwner::ReadList, &id).await?;
    Ok(Json(posters.into_iter().map(Into::into).collect()))
}

async fn add_user_uploaded_read_list_thumbnail(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
    mut upload: Upload,
) -> Result<Json<ThumbnailReadListDto>, ApiError> {
    let file = upload.file("file")?;
    let selected = upload.params.bool("selected", true)?;
    principal.require(UserRole::Admin)?;
    let read_list = find_read_list(&state, &principal.user, &id).await?;
    let thumbnail = uploaded_thumbnail(read_list.id, file.bytes, selected).await?;
    Ok(Json(lifecycle::add_thumbnail(&state.services, thumbnail).await?.into()))
}

async fn mark_read_list_thumbnail_selected(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((id, thumbnail_id)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let read_list = find_read_list(&state, &principal.user, &id).await?;
    let mut poster = find_poster(&state, ThumbnailOwner::ReadList, &read_list.id, &thumbnail_id).await?;
    poster.thumbnail = None;
    poster.selected = true;
    lifecycle::mark_selected_thumbnail(&state.services, poster.clone()).await?;
    // a second time, like the original
    state.events.publish(DomainEvent::ThumbnailReadListAdded(poster));
    Ok(StatusCode::ACCEPTED)
}

async fn delete_user_uploaded_read_list_thumbnail(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((id, thumbnail_id)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let read_list = find_read_list(&state, &principal.user, &id).await?;
    let poster = find_poster(&state, ThumbnailOwner::ReadList, &read_list.id, &thumbnail_id).await?;
    lifecycle::delete_thumbnail(&state.services, poster).await?;
    Ok(StatusCode::ACCEPTED)
}

/// Ports `toIndexedMap`.
fn to_indexed_map(ids: Vec<String>) -> BTreeMap<i32, String> {
    (0..).zip(ids).collect()
}

async fn create_read_list(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    ValidJson(read_list): ValidJson<ReadListCreationDto>,
) -> Result<Json<ReadListDto>, ApiError> {
    principal.require(UserRole::Admin)?;
    let read_list = ReadList {
        summary: read_list.summary,
        ordered: read_list.ordered,
        book_ids: to_indexed_map(read_list.book_ids),
        ..ReadList::new(read_list.name)
    };
    Ok(Json(
        lifecycle::add_read_list(&state.services, &read_list).await?.into(),
    ))
}

async fn match_comic_rack_list(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    mut upload: Upload,
) -> Result<Json<ReadListRequestMatchDto>, ApiError> {
    let file = upload.file("file")?;
    principal.require(UserRole::Admin)?;
    let result = lifecycle::match_comic_rack_list(&state.services, file.bytes.into()).await?;
    Ok(Json(result.into()))
}

async fn update_read_list_by_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
    ValidJson(read_list): ValidJson<ReadListUpdateDto>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let existing = find_read_list(&state, &principal.user, &id).await?;
    let updated = ReadList {
        name: read_list.name.unwrap_or(existing.name),
        summary: read_list.summary.unwrap_or(existing.summary),
        ordered: read_list.ordered.unwrap_or(existing.ordered),
        book_ids: read_list.book_ids.map_or(existing.book_ids, to_indexed_map),
        ..existing
    };
    lifecycle::update_read_list(&state.services, &updated).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_read_list_by_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let read_list = find_read_list(&state, &principal.user, &id).await?;
    lifecycle::delete_read_list(&state.services, read_list).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Any of the values, or `None` without values.
fn any_of<T>(values: Option<Vec<T>>, to_condition: impl Fn(T) -> BookCondition) -> Option<BookCondition> {
    let values = values.filter(|v| !v.is_empty())?;
    Some(BookCondition::AnyOf(values.into_iter().map(to_condition).collect()))
}

async fn get_books_by_read_list_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
    params: Params,
) -> Result<Json<PageJson<BookDto>>, ApiError> {
    use BookCondition::*;
    let read_status = params.enums("read_status")?;
    let media_status = params.enums("media_status")?;
    let deleted = params.opt_bool("deleted")?;
    params.bool("unpaged", false)?;

    let read_list = find_read_list(&state, &principal.user, &id).await?;
    let sort = match read_list.ordered {
        true => "readList.number",
        false => "metadata.releaseDate",
    };
    let page_request = page_request_sorted_by(&params, sort)?;
    let is = |value| Equality::Is { value };
    let conditions = [
        Some(ReadListId(is(read_list.id))),
        any_of(params.list("library_id"), |id| LibraryId(is(id))),
        any_of(read_status, |value| ReadStatus(Equality::Is { value })),
        any_of(media_status, |value| MediaStatus(Equality::Is { value })),
        any_of(params.list("tag"), |value| Tag(EqualityNullable::Is { value })),
        any_of(params.authors(), |author| {
            let value = AuthorMatch {
                name: Some(author.name),
                role: Some(author.role),
            };
            Author(Equality::Is { value })
        }),
        deleted.map(|d| Deleted(boolean(d))),
    ];
    let condition = AllOf(conditions.into_iter().flatten().collect());
    let context = SearchContext::new(&principal.user);
    let mut c = state.db.read().await?;
    let page = book_dto::find_all(&mut c, Some(&condition), &context, &page_request, None).await?;
    let restrict = !principal.user.is_admin();
    Ok(Json(PageJson(page.map(|book| book.restrict_url(restrict)))))
}

fn sibling(book: Option<BookDto>, user: &KomgaUser) -> Result<Json<BookDto>, ApiError> {
    let book = book.ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(book.restrict_url(!user.is_admin())))
}

async fn get_book_sibling_previous_in_read_list(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((id, book_id)): Path<(String, String)>,
) -> Result<Json<BookDto>, ApiError> {
    let read_list = find_read_list(&state, &principal.user, &id).await?;
    let context = SearchContext::new(&principal.user);
    let mut c = state.db.read().await?;
    let book = book_dto::find_previous_in_read_list_or_null(&mut c, &read_list, &book_id, &context).await?;
    sibling(book, &principal.user)
}

async fn get_book_sibling_next_in_read_list(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((id, book_id)): Path<(String, String)>,
) -> Result<Json<BookDto>, ApiError> {
    let read_list = find_read_list(&state, &principal.user, &id).await?;
    let context = SearchContext::new(&principal.user);
    let mut c = state.db.read().await?;
    let book = book_dto::find_next_in_read_list_or_null(&mut c, &read_list, &book_id, &context).await?;
    sibling(book, &principal.user)
}

async fn get_mihon_read_progress_by_read_list_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
) -> Result<Json<TachiyomiReadProgressDto>, ApiError> {
    let read_list = find_read_list(&state, &principal.user, &id).await?;
    let mut c = state.db.read().await?;
    let progress = read_progress_dto::find_progress_by_read_list(&mut c, &read_list.id, &principal.user.id).await?;
    Ok(Json(progress))
}

/// Marks the first books of the list as read.
async fn update_mihon_read_progress_by_read_list_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
    ValidJson(read_progress): ValidJson<TachiyomiReadProgressUpdateDto>,
) -> Result<StatusCode, ApiError> {
    let user = &principal.user;
    let read_list = find_read_list(&state, user, &id).await?;
    let count = match u32::try_from(read_progress.last_book_read) {
        Ok(count) if count > 0 => count,
        _ => return Ok(StatusCode::NO_CONTENT),
    };
    let condition = BookCondition::ReadListId(Equality::Is { value: read_list.id });
    let first = Pageable::paged(0, count).sorted("readList.number", true);
    let mut c = state.db.read().await?;
    let books = book_dto::find_all(&mut c, Some(&condition), &SearchContext::new(user), &first, None).await?;
    drop(c);
    for book in books.content {
        if !book.read_progress.is_some_and(|p| p.completed) {
            book_lifecycle::mark_read_progress_completed(&state.services, &book.id, user).await?;
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn download_read_list_as_zip(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    principal.require(UserRole::FileDownload)?;
    let read_list = find_read_list(&state, &principal.user, &id).await?;
    let mut entries = vec![];
    let mut c = state.db.read().await?;
    for (index, book_id) in &read_list.book_ids {
        if let Some(book) = book::find_by_id_or_null(&mut c, book_id).await? {
            let path = book.path();
            let file_name = path.file_name().unwrap_or_default().to_string_lossy();
            entries.push(ZipEntry {
                name: format!("{} - {file_name}", i64::from(*index) + 1),
                path,
            });
        }
    }
    Ok(zip_archive(&read_list.name, entries))
}
