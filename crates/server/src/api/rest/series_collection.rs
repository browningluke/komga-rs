//! Ports `SeriesCollectionController.kt`.
use super::dto::{CollectionCreationDto, CollectionUpdateDto, ThumbnailSeriesCollectionDto};
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::json::{PageJson, ValidJson};
use crate::web::multipart::Upload;
use crate::web::negotiation::{JPEG, JSON, produces};
use crate::web::params::Params;
use crate::web::security::KomgaPrincipal;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{delete, get, put};
use axum::{Json, Router};
use bytes::Bytes;
use chrono::{DateTime, FixedOffset, TimeZone, Utc};
use komga_core::dto::{CollectionDto, SeriesDto};
use komga_core::event::DomainEvent;
use komga_core::model::{Dimension, KomgaUser, SeriesCollection, Thumbnail, ThumbnailType, UserRole};
use komga_core::page::Pageable;
use komga_core::search::{
    AuthorMatch, BooleanOp, DateOp, Equality, EqualityNullable, NumericNullable, SearchContext, SeriesCondition,
    SeriesSearch,
};
use komga_core::task::LuceneEntity;
use komga_db::dao::thumbnail::{self, ThumbnailOwner};
use komga_db::dao::{series_collection, series_dto};
use komga_media::image::analyzer::get_dimension;
use komga_media::mediacontainer::content_detector::{detect_media_type, is_image};
use komga_service::series_collection_lifecycle as lifecycle;
use komga_service::services::blocking;

pub fn router() -> Router<AppState> {
    let collection = get(get_collection_by_id)
        .patch(update_collection_by_id)
        .delete(delete_collection_by_id);
    let posters = get(get_collection_thumbnails).post(add_user_uploaded_collection_thumbnail);
    let routes = Router::new()
        .route("/api/v1/collections", get(get_collections).post(create_collection))
        .route("/api/v1/collections/{id}", collection)
        .route("/api/v1/collections/{id}/series", get(get_series_by_collection_id))
        .route("/api/v1/collections/{id}/thumbnails", posters)
        .route(
            "/api/v1/collections/{id}/thumbnails/{thumbnailId}",
            delete(delete_user_uploaded_collection_thumbnail),
        )
        .route(
            "/api/v1/collections/{id}/thumbnails/{thumbnailId}/selected",
            put(mark_collection_thumbnail_selected),
        );
    let images = Router::new()
        .route("/api/v1/collections/{id}/thumbnail", get(get_collection_thumbnail))
        .route(
            "/api/v1/collections/{id}/thumbnails/{thumbnailId}",
            get(get_collection_thumbnail_by_id),
        );
    produces(JSON, routes).merge(produces(JPEG, images))
}

/// The page of the request, by relevance or by name when it is not sorted.
pub(super) fn page_request(params: &Params, search_term: Option<&str>) -> Result<Pageable, ApiError> {
    let unpaged = params.bool("unpaged", false)?;
    let mut pageable = params.pageable();
    if unpaged {
        pageable.page = None;
    }
    if pageable.sort.is_empty() {
        let is_search = search_term.is_some_and(|s| !s.trim().is_empty());
        pageable = pageable.sorted(if is_search { "relevance" } else { "name" }, true);
    }
    Ok(pageable)
}

/// The page of the request, with a sort that clients can't choose.
pub(super) fn page_request_sorted_by(params: &Params, property: &str) -> Result<Pageable, ApiError> {
    let page = match params.bool("unpaged", false)? {
        true => None,
        false => params.pageable().page,
    };
    Ok(Pageable { page, sort: vec![] }.sorted(property, true))
}

/// `None` when there is nothing to search.
pub(super) async fn search_entities_ids(
    state: &AppState,
    search_term: Option<String>,
    entity: LuceneEntity,
) -> Result<Option<Vec<String>>, ApiError> {
    let index = state.services.search_index.clone();
    Ok(blocking(move || Ok(index.search_entities_ids(search_term.as_deref(), entity))).await?)
}

async fn get_collections(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> Result<Json<PageJson<CollectionDto>>, ApiError> {
    let search_term = params.text("search");
    let page_request = page_request(&params, search_term.as_deref())?;
    let library_ids = principal
        .user
        .authorized_library_ids(params.list("library_id").as_deref());
    let found = search_entities_ids(&state, search_term, LuceneEntity::Collection).await?;
    let page = series_collection::find_all(
        &mut state.db.read().await?,
        &SearchContext::new(&principal.user),
        &page_request,
        library_ids.as_deref(),
        found,
    )
    .await?;
    Ok(Json(PageJson(page.map(CollectionDto::from))))
}

/// Not found if the user can't see any of its series.
async fn find_collection(state: &AppState, user: &KomgaUser, id: &str) -> Result<SeriesCollection, ApiError> {
    let mut c = state.db.read().await?;
    let collection = series_collection::find_by_id_or_null(&mut c, id, &SearchContext::new(user)).await?;
    collection.ok_or_else(|| StatusCode::NOT_FOUND.into())
}

async fn get_collection_by_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
) -> Result<Json<CollectionDto>, ApiError> {
    Ok(Json(find_collection(&state, &principal.user, &id).await?.into()))
}

/// The poster of a collection or a read list, which changes with their content.
pub(super) fn poster(bytes: Vec<u8>) -> impl IntoResponse {
    let headers = [
        (header::CONTENT_TYPE, "image/jpeg"),
        (header::CACHE_CONTROL, "max-age=3600, private"),
    ];
    (headers, bytes)
}

async fn get_collection_thumbnail(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let collection = find_collection(&state, &principal.user, &id).await?;
    let bytes = lifecycle::get_thumbnail_bytes(&state.services, &collection, &principal.user.id).await?;
    Ok(poster(bytes))
}

/// A poster of this owner.
pub(super) async fn find_poster(
    state: &AppState,
    owner: ThumbnailOwner,
    owner_id: &str,
    thumbnail_id: &str,
) -> Result<Thumbnail, ApiError> {
    let poster = thumbnail::find_by_id_or_null(&mut state.db.read().await?, owner, thumbnail_id).await?;
    let poster = poster.ok_or(StatusCode::NOT_FOUND)?;
    match poster.owner_id == owner_id {
        true => Ok(poster),
        false => Err(StatusCode::BAD_REQUEST.into()),
    }
}

async fn get_collection_thumbnail_by_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((id, thumbnail_id)): Path<(String, String)>,
) -> Result<impl IntoResponse, ApiError> {
    let collection = find_collection(&state, &principal.user, &id).await?;
    let poster = find_poster(&state, ThumbnailOwner::Collection, &collection.id, &thumbnail_id).await?;
    // whatever the format is, like the original
    let headers = [(header::CONTENT_TYPE, "image/jpeg")];
    Ok((headers, poster.thumbnail.unwrap_or_default()))
}

async fn get_collection_thumbnails(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
) -> Result<Json<Vec<ThumbnailSeriesCollectionDto>>, ApiError> {
    find_collection(&state, &principal.user, &id).await?;
    let mut c = state.db.read().await?;
    let posters = thumbnail::find_all_by_owner_id(&mut c, ThumbnailOwner::Collection, &id).await?;
    Ok(Json(posters.into_iter().map(Into::into).collect()))
}

/// The poster in the part `file` of a form. Fails if it's not an image.
pub(super) async fn uploaded_thumbnail(owner_id: String, file: Bytes, selected: bool) -> Result<Thumbnail, ApiError> {
    let thumbnail = blocking(move || {
        let media_type = detect_media_type(&file);
        if !is_image(media_type) {
            return Ok(None);
        }
        let dimension = get_dimension(&file).unwrap_or(Dimension { width: 0, height: 0 });
        Ok(Some(Thumbnail {
            selected,
            file_size: file.len() as i64,
            thumbnail: Some(file.into()),
            ..Thumbnail::new(owner_id, ThumbnailType::UserUploaded, media_type, dimension)
        }))
    });
    thumbnail
        .await?
        .ok_or_else(|| StatusCode::UNSUPPORTED_MEDIA_TYPE.into())
}

async fn add_user_uploaded_collection_thumbnail(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
    mut upload: Upload,
) -> Result<Json<ThumbnailSeriesCollectionDto>, ApiError> {
    let file = upload.file("file")?;
    let selected = upload.params.bool("selected", true)?;
    principal.require(UserRole::Admin)?;
    let collection = find_collection(&state, &principal.user, &id).await?;
    let thumbnail = uploaded_thumbnail(collection.id, file.bytes, selected).await?;
    Ok(Json(lifecycle::add_thumbnail(&state.services, thumbnail).await?.into()))
}

async fn mark_collection_thumbnail_selected(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((id, thumbnail_id)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let collection = find_collection(&state, &principal.user, &id).await?;
    let mut poster = find_poster(&state, ThumbnailOwner::Collection, &collection.id, &thumbnail_id).await?;
    poster.thumbnail = None;
    poster.selected = true;
    lifecycle::mark_selected_thumbnail(&state.services, poster.clone()).await?;
    // a second time, like the original
    state.events.publish(DomainEvent::ThumbnailCollectionAdded(poster));
    Ok(StatusCode::ACCEPTED)
}

async fn delete_user_uploaded_collection_thumbnail(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((id, thumbnail_id)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let collection = find_collection(&state, &principal.user, &id).await?;
    let poster = find_poster(&state, ThumbnailOwner::Collection, &collection.id, &thumbnail_id).await?;
    lifecycle::delete_thumbnail(&state.services, poster).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn create_collection(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    ValidJson(collection): ValidJson<CollectionCreationDto>,
) -> Result<Json<CollectionDto>, ApiError> {
    principal.require(UserRole::Admin)?;
    let collection = SeriesCollection {
        ordered: collection.ordered,
        series_ids: collection.series_ids,
        ..SeriesCollection::new(collection.name)
    };
    Ok(Json(
        lifecycle::add_collection(&state.services, &collection).await?.into(),
    ))
}

async fn update_collection_by_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
    ValidJson(collection): ValidJson<CollectionUpdateDto>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let existing = find_collection(&state, &principal.user, &id).await?;
    let updated = SeriesCollection {
        name: collection.name.unwrap_or(existing.name),
        ordered: collection.ordered.unwrap_or(existing.ordered),
        series_ids: collection.series_ids.unwrap_or(existing.series_ids),
        ..existing
    };
    lifecycle::update_collection(&state.services, &updated).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_collection_by_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let collection = find_collection(&state, &principal.user, &id).await?;
    lifecycle::delete_collection(&state.services, collection).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Any of the values, or `None` without values.
fn any_of<T>(values: Option<Vec<T>>, to_condition: impl Fn(T) -> SeriesCondition) -> Option<SeriesCondition> {
    let values = values.filter(|v| !v.is_empty())?;
    Some(SeriesCondition::AnyOf(values.into_iter().map(to_condition).collect()))
}

pub(super) fn boolean(value: bool) -> BooleanOp {
    match value {
        true => BooleanOp::IsTrue,
        false => BooleanOp::IsFalse,
    }
}

/// Noon of the last day before the year, and of the first day after it.
fn released_in(year: i32) -> SeriesCondition {
    // dates have limits, and nothing is released outside of these
    let year = year.clamp(-9998, 9998);
    let noon = |year, month, day| -> DateTime<FixedOffset> {
        let date = Utc.with_ymd_and_hms(year, month, day, 12, 0, 0).single();
        date.unwrap_or_default().fixed_offset()
    };
    let (after, before) = (noon(year - 1, 12, 31), noon(year + 1, 1, 1));
    SeriesCondition::AllOf(vec![
        SeriesCondition::ReleaseDate(DateOp::After { date_time: after }),
        SeriesCondition::ReleaseDate(DateOp::Before { date_time: before }),
    ])
}

async fn get_series_by_collection_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
    params: Params,
) -> Result<Json<PageJson<SeriesDto>>, ApiError> {
    use SeriesCondition::*;
    let metadata_status = params.enums("status")?;
    let read_status = params.enums("read_status")?;
    let deleted = params.opt_bool("deleted")?;
    let complete = params.opt_bool("complete")?;
    params.bool("unpaged", false)?;

    let collection = find_collection(&state, &principal.user, &id).await?;
    let sort = match collection.ordered {
        true => "collection.number",
        false => "metadata.titleSort",
    };
    let page_request = page_request_sorted_by(&params, sort)?;
    let is = |value| Equality::Is { value };
    let is_nullable = |value| EqualityNullable::Is { value };
    // those which are not numbers are ignored
    let release_years = params.list("release_year").filter(|years| !years.is_empty());
    let release_years = release_years.map(|years| years.iter().filter_map(|y| y.parse().ok()).collect::<Vec<i32>>());
    let conditions = [
        Some(CollectionId(is(collection.id))),
        any_of(params.list("library_id"), |id| LibraryId(is(id))),
        deleted.map(|d| Deleted(boolean(d))),
        complete.map(|c| Complete(boolean(c))),
        any_of(metadata_status, |value| SeriesStatus(Equality::Is { value })),
        any_of(params.list("publisher"), |p| Publisher(is(p))),
        any_of(params.list("language"), |l| Language(is(l))),
        any_of(params.list("tag"), |t| Tag(is_nullable(t))),
        any_of(params.list("genre"), |g| Genre(is_nullable(g))),
        any_of(params.list("age_rating"), |rating| {
            AgeRating(match rating.parse() {
                Ok(value) => NumericNullable::Is { value },
                Err(_) => NumericNullable::IsNull,
            })
        }),
        release_years.map(|years| AnyOf(years.into_iter().map(released_in).collect())),
        any_of(read_status, |value| ReadStatus(Equality::Is { value })),
        any_of(params.authors(), |author| {
            let value = AuthorMatch {
                name: Some(author.name),
                role: Some(author.role),
            };
            Author(Equality::Is { value })
        }),
    ];
    let search = SeriesSearch {
        condition: Some(AllOf(conditions.into_iter().flatten().collect())),
        ..Default::default()
    };
    let context = SearchContext::new(&principal.user);
    let page = series_dto::find_all(&mut state.db.read().await?, &search, &context, &page_request, None).await?;
    let restrict = !principal.user.is_admin();
    Ok(Json(PageJson(page.map(|series| series.restrict_url(restrict)))))
}
