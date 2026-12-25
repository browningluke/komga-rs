//! Ports `SeriesController.kt`.
use super::book::{any_of as any_of_book, jpeg_response, media_status_is, read_status_is, tag_is};
use super::series_collection::uploaded_thumbnail;
use crate::api::content_restriction_checker::{
    check_content_restriction_series, check_content_restriction_series_dto, check_content_restriction_series_thumbnail,
};
use crate::api::rest::dto::{SeriesMetadataUpdateDto, TachiyomiReadProgressUpdateV2Dto, ThumbnailSeriesDto};
use crate::api::search::{
    count_series_by_first_character, find_all_books, find_all_series, find_all_series_recently_updated, page_request,
    page_request_or, page_request_sorted, sort_by,
};
use crate::state::AppState;
use crate::web::download::{ZipEntry, zip_archive};
use crate::web::error::ApiError;
use crate::web::json::{JsonBody, PageJson, ValidJson};
use crate::web::multipart::Upload;
use crate::web::negotiation::{JPEG, JSON, OCTET_STREAM, produces};
use crate::web::params::Params;
use crate::web::security::KomgaPrincipal;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use chrono::{DateTime, FixedOffset, NaiveDate};
use komga_core::dto::{BookDto, CollectionDto, GroupCountDto, SeriesDto, TachiyomiReadProgressV2Dto};
use komga_core::event::DomainEvent;
use komga_core::model::{Author, BookMetadataPatchCapability, MarkSelectedPreference, Series, Thumbnail, UserRole};
use komga_core::page::{Page, Pageable};
use komga_core::search::{
    AuthorMatch, BookCondition, BookSearch, BooleanOp, DateOp, Equality, EqualityNullable, NumericNullable,
    SearchContext, SearchField, SeriesCondition, SeriesSearch,
};
use komga_core::task::{HIGH_PRIORITY, HIGHEST_PRIORITY};
use komga_db::Conn;
use komga_db::dao::thumbnail::ThumbnailOwner;
use komga_db::dao::{self, read_progress_dto, series_collection, series_dto, series_metadata};
use komga_service::{book_lifecycle, series_lifecycle};

pub fn router() -> Router<AppState> {
    let json = Router::new()
        .route("/api/v1/series", get(get_series_deprecated))
        .route("/api/v1/series/list", post(get_series).get(unknown_series))
        .route(
            "/api/v1/series/alphabetical-groups",
            get(get_series_alphabetical_groups_deprecated),
        )
        .route(
            "/api/v1/series/list/alphabetical-groups",
            post(get_series_alphabetical_groups),
        )
        .route("/api/v1/series/latest", get(get_series_latest))
        .route("/api/v1/series/new", get(get_series_new))
        .route("/api/v1/series/updated", get(get_series_updated))
        .route("/api/v1/series/{seriesId}", get(get_series_by_id))
        .route(
            "/api/v1/series/{seriesId}/thumbnails",
            get(get_series_thumbnails).post(add_user_uploaded_series_thumbnail),
        )
        .route(
            "/api/v1/series/{seriesId}/thumbnails/{thumbnailId}",
            delete(delete_user_uploaded_series_thumbnail),
        )
        .route(
            "/api/v1/series/{seriesId}/thumbnails/{thumbnailId}/selected",
            put(mark_series_thumbnail_selected),
        )
        .route("/api/v1/series/{seriesId}/books", get(get_books_by_series_id))
        .route(
            "/api/v1/series/{seriesId}/collections",
            get(get_collections_by_series_id),
        )
        .route("/api/v1/series/{seriesId}/analyze", post(series_analyze))
        .route(
            "/api/v1/series/{seriesId}/metadata/refresh",
            post(series_refresh_metadata),
        )
        .route("/api/v1/series/{seriesId}/metadata", patch(update_series_metadata))
        .route(
            "/api/v1/series/{seriesId}/read-progress",
            post(mark_series_as_read).delete(mark_series_as_unread),
        )
        .route(
            "/api/v2/series/{seriesId}/read-progress/tachiyomi",
            get(get_mihon_read_progress_by_series_id).put(update_mihon_read_progress_by_series_id),
        )
        .route("/api/v1/series/{seriesId}/file", delete(delete_series_file));
    let images = Router::new()
        .route("/api/v1/series/{seriesId}/thumbnail", get(get_series_thumbnail))
        .route(
            "/api/v1/series/{seriesId}/thumbnails/{thumbnailId}",
            get(get_series_thumbnail_by_id),
        );
    let file = Router::new().route("/api/v1/series/{seriesId}/file", get(download_series_as_zip));
    produces(JSON, json)
        .merge(produces(JPEG, images))
        .merge(produces(OCTET_STREAM, file))
}

type PageOfSeries = Result<Json<PageJson<SeriesDto>>, ApiError>;

fn to_json(page: Page<SeriesDto>, principal: &KomgaPrincipal) -> Json<PageJson<SeriesDto>> {
    let restrict = !principal.user.is_admin();
    Json(PageJson(page.map(|series| series.restrict_url(restrict))))
}

/// Same as `AnyOfSeries(values.map { ... })`, or nothing without values.
pub(super) fn any_of<T>(values: Option<Vec<T>>, condition: impl Fn(T) -> SeriesCondition) -> Option<SeriesCondition> {
    let values = values.filter(|values| !values.is_empty())?;
    Some(SeriesCondition::AnyOf(values.into_iter().map(condition).collect()))
}

fn all_of(conditions: impl IntoIterator<Item = Option<SeriesCondition>>) -> Option<SeriesCondition> {
    Some(SeriesCondition::AllOf(conditions.into_iter().flatten().collect()))
}

fn library_id_is(value: String) -> SeriesCondition {
    SeriesCondition::LibraryId(Equality::Is { value })
}

pub(super) fn boolean(value: bool) -> BooleanOp {
    match value {
        true => BooleanOp::IsTrue,
        false => BooleanOp::IsFalse,
    }
}

fn author_is(author: Author) -> Equality<AuthorMatch> {
    Equality::Is {
        value: AuthorMatch {
            name: Some(author.name),
            role: Some(author.role),
        },
    }
}

/// Anything which is not a number is for series without a rating.
fn age_rating_is(value: String) -> SeriesCondition {
    SeriesCondition::AgeRating(match value.parse() {
        Ok(value) => NumericNullable::Is { value },
        Err(_) => NumericNullable::IsNull,
    })
}

/// `None` if the year is out of range.
fn release_year_is(year: i32) -> Option<SeriesCondition> {
    let noon = |year: Option<i32>, month, day| -> Option<DateTime<FixedOffset>> {
        let date = NaiveDate::from_ymd_opt(year?, month, day)?;
        Some(date.and_hms_opt(12, 0, 0)?.and_utc().fixed_offset())
    };
    let after = noon(year.checked_sub(1), 12, 31)?;
    let before = noon(year.checked_add(1), 1, 1)?;
    Some(SeriesCondition::AllOf(vec![
        SeriesCondition::ReleaseDate(DateOp::After { date_time: after }),
        SeriesCondition::ReleaseDate(DateOp::Before { date_time: before }),
    ]))
}

/// The search of the deprecated endpoints, from the query.
fn series_search(params: &Params) -> Result<SeriesSearch, ApiError> {
    let full_text_search = params.text("search");
    let regex_search = params.delimited_pair("search_regex").and_then(|(regex, field)| {
        let field = match field.to_lowercase().as_str() {
            "title" => SearchField::Title,
            "title_sort" => SearchField::TitleSort,
            _ => return None,
        };
        Some((regex, field))
    });
    let status = params.enums("status")?;
    let read_status = params.enums("read_status")?;
    let release_years = params
        .list("release_year")
        .filter(|years| !years.is_empty())
        .map(|years| {
            let years = years.iter().filter_map(|year| release_year_is(year.parse().ok()?));
            SeriesCondition::AnyOf(years.collect())
        });
    let deleted = params.opt_bool("deleted")?;
    let complete = params.opt_bool("complete")?;
    let oneshot = params.opt_bool("oneshot")?;
    let condition = all_of([
        any_of(params.list("library_id"), library_id_is),
        any_of(params.list("collection_id"), |value| {
            SeriesCondition::CollectionId(Equality::Is { value })
        }),
        any_of(status, |value| SeriesCondition::SeriesStatus(Equality::Is { value })),
        any_of(params.list("publisher"), |value| {
            SeriesCondition::Publisher(Equality::Is { value })
        }),
        any_of(params.list("language"), |value| {
            SeriesCondition::Language(Equality::Is { value })
        }),
        any_of(params.list("genre"), |value| {
            SeriesCondition::Genre(EqualityNullable::Is { value })
        }),
        any_of(params.list("tag"), |value| {
            SeriesCondition::Tag(EqualityNullable::Is { value })
        }),
        any_of(read_status, |value| SeriesCondition::ReadStatus(Equality::Is { value })),
        any_of(params.authors(), |author| SeriesCondition::Author(author_is(author))),
        any_of(params.list("age_rating"), age_rating_is),
        release_years,
        any_of(params.list("sharing_label"), |value| {
            SeriesCondition::SharingLabel(EqualityNullable::Is { value })
        }),
        oneshot.map(|value| SeriesCondition::OneShot(boolean(value))),
        complete.map(|value| SeriesCondition::Complete(boolean(value))),
        deleted.map(|value| SeriesCondition::Deleted(boolean(value))),
    ]);
    Ok(SeriesSearch {
        condition,
        full_text_search,
        regex_search,
    })
}

async fn get_series_deprecated(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> PageOfSeries {
    let search = series_search(&params)?;
    let unpaged = params.bool("unpaged", false)?;
    let pageable = page_request(&params, unpaged, search.full_text_search.as_deref());
    let page = find_all_series(&state, &search, &SearchContext::new(&principal.user), &pageable).await?;
    Ok(to_json(page, &principal))
}

async fn get_series(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
    JsonBody(search): JsonBody<SeriesSearch>,
) -> PageOfSeries {
    let unpaged = params.bool("unpaged", false)?;
    let pageable = page_request(&params, unpaged, search.full_text_search.as_deref());
    let page = find_all_series(&state, &search, &SearchContext::new(&principal.user), &pageable).await?;
    Ok(to_json(page, &principal))
}

async fn get_series_alphabetical_groups_deprecated(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> Result<Json<Vec<GroupCountDto>>, ApiError> {
    let search = series_search(&params)?;
    let context = SearchContext::new(&principal.user);
    Ok(Json(count_series_by_first_character(&state, &search, &context).await?))
}

async fn get_series_alphabetical_groups(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    JsonBody(search): JsonBody<SeriesSearch>,
) -> Result<Json<Vec<GroupCountDto>>, ApiError> {
    let context = SearchContext::new(&principal.user);
    Ok(Json(count_series_by_first_character(&state, &search, &context).await?))
}

/// The search and the page of the lists which have their own order.
fn recent_series(params: &Params, property: &str) -> Result<(SeriesSearch, Pageable), ApiError> {
    let deleted = params.opt_bool("deleted")?;
    let oneshot = params.opt_bool("oneshot")?;
    let unpaged = params.bool("unpaged", false)?;
    let condition = all_of([
        any_of(params.list("library_id"), library_id_is),
        deleted.map(|value| SeriesCondition::Deleted(boolean(value))),
        oneshot.map(|value| SeriesCondition::OneShot(boolean(value))),
    ]);
    let search = SeriesSearch {
        condition,
        ..Default::default()
    };
    Ok((search, page_request_sorted(params, unpaged, property, false)))
}

async fn get_series_latest(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> PageOfSeries {
    let (search, pageable) = recent_series(&params, "lastModified")?;
    let page = find_all_series(&state, &search, &SearchContext::new(&principal.user), &pageable).await?;
    Ok(to_json(page, &principal))
}

async fn get_series_new(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> PageOfSeries {
    let (search, pageable) = recent_series(&params, "created")?;
    let page = find_all_series(&state, &search, &SearchContext::new(&principal.user), &pageable).await?;
    Ok(to_json(page, &principal))
}

async fn get_series_updated(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> PageOfSeries {
    let (search, pageable) = recent_series(&params, "lastModified")?;
    let context = SearchContext::new(&principal.user);
    let page = find_all_series_recently_updated(&state, &search, &context, &pageable).await?;
    Ok(to_json(page, &principal))
}

async fn get_series_by_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(series_id): Path<String>,
) -> Result<Json<SeriesDto>, ApiError> {
    let mut c = state.db.read().await?;
    let series = series_dto::find_by_id_or_null(&mut c, &series_id, &principal.user.id).await?;
    let series = series.ok_or(StatusCode::NOT_FOUND)?;
    check_content_restriction_series_dto(&principal.user, &series)?;
    Ok(Json(series.restrict_url(!principal.user.is_admin())))
}

/// For the path which only has another method: in the original, its name is then the id of a series.
async fn unknown_series() -> ApiError {
    StatusCode::NOT_FOUND.into()
}

async fn get_series_thumbnail(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(series_id): Path<String>,
) -> Result<Response, ApiError> {
    check_content_restriction_series(&mut state.db.read().await?, &principal.user, &series_id).await?;
    jpeg_response(series_lifecycle::get_thumbnail_bytes(&state.services, &series_id, &principal.user.id).await?)
}

async fn get_series_thumbnail_by_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((series_id, thumbnail_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let mut c = state.db.read().await?;
    check_content_restriction_series(&mut c, &principal.user, &series_id).await?;
    check_content_restriction_series_thumbnail(&mut c, &principal.user, &thumbnail_id).await?;
    drop(c);
    jpeg_response(series_lifecycle::get_thumbnail_bytes_by_thumbnail_id(&state.services, &thumbnail_id).await?)
}

async fn get_series_thumbnails(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(series_id): Path<String>,
) -> Result<Json<Vec<ThumbnailSeriesDto>>, ApiError> {
    let mut c = state.db.read().await?;
    check_content_restriction_series(&mut c, &principal.user, &series_id).await?;
    let thumbnails = dao::thumbnail::find_all_by_owner_id(&mut c, ThumbnailOwner::Series, &series_id).await?;
    Ok(Json(thumbnails.into_iter().map(ThumbnailSeriesDto::from).collect()))
}

/// The series, or 404.
async fn find_series(c: &mut Conn, series_id: &str) -> Result<Series, ApiError> {
    let series = dao::series::find_by_id_or_null(c, series_id).await?;
    series.ok_or_else(|| StatusCode::NOT_FOUND.into())
}

async fn add_user_uploaded_series_thumbnail(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(series_id): Path<String>,
    mut upload: Upload,
) -> Result<Json<ThumbnailSeriesDto>, ApiError> {
    let file = upload.file("file")?;
    let selected = upload.params.bool("selected", true)?;
    principal.require(UserRole::Admin)?;
    let series = find_series(&mut state.db.read().await?, &series_id).await?;
    if series.oneshot {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let thumbnail = uploaded_thumbnail(series.id, file.bytes, selected).await?;
    let mark_selected = match selected {
        true => MarkSelectedPreference::Yes,
        false => MarkSelectedPreference::No,
    };
    let thumbnail = series_lifecycle::add_thumbnail_for_series(&state.services, thumbnail, mark_selected).await?;
    Ok(Json(thumbnail.into()))
}

/// The poster, which has to be the one of the series.
async fn find_poster(c: &mut Conn, series_id: &str, thumbnail_id: &str) -> Result<Thumbnail, ApiError> {
    let series = find_series(c, series_id).await?;
    let poster = dao::thumbnail::find_by_id_or_null(c, ThumbnailOwner::Series, thumbnail_id).await?;
    let mut poster = poster.ok_or(StatusCode::NOT_FOUND)?;
    if poster.owner_id != series.id {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    poster.thumbnail = None;
    Ok(poster)
}

async fn mark_series_thumbnail_selected(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((series_id, thumbnail_id)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let mut c = state.db.begin().await?;
    let mut poster = find_poster(&mut c, &series_id, &thumbnail_id).await?;
    dao::thumbnail::mark_selected(&mut c, ThumbnailOwner::Series, &poster).await?;
    c.commit().await?;
    poster.selected = true;
    state.events.publish(DomainEvent::ThumbnailSeriesAdded(poster));
    Ok(StatusCode::ACCEPTED)
}

async fn delete_user_uploaded_series_thumbnail(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((series_id, thumbnail_id)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let poster = find_poster(&mut state.db.read().await?, &series_id, &thumbnail_id).await?;
    series_lifecycle::delete_thumbnail_for_series(&state.services, poster).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn get_books_by_series_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(series_id): Path<String>,
    params: Params,
) -> Result<Json<PageJson<BookDto>>, ApiError> {
    let media_status = params.enums("media_status")?;
    let read_status = params.enums("read_status")?;
    let deleted = params.opt_bool("deleted")?;
    let unpaged = params.bool("unpaged", false)?;
    let pageable = page_request_or(&params, unpaged, sort_by("metadata.numberSort", true));
    check_content_restriction_series(&mut state.db.read().await?, &principal.user, &series_id).await?;
    let conditions = [
        Some(BookCondition::SeriesId(Equality::Is { value: series_id })),
        any_of_book(media_status, media_status_is),
        any_of_book(read_status, read_status_is),
        any_of_book(params.list("tag"), tag_is),
        any_of_book(params.authors(), |author| BookCondition::Author(author_is(author))),
        deleted.map(|value| BookCondition::Deleted(boolean(value))),
    ];
    let search = BookSearch {
        condition: Some(BookCondition::AllOf(conditions.into_iter().flatten().collect())),
        full_text_search: None,
    };
    let page = find_all_books(&state, &search, &SearchContext::new(&principal.user), &pageable).await?;
    let restrict = !principal.user.is_admin();
    Ok(Json(PageJson(page.map(|book| book.restrict_url(restrict)))))
}

async fn get_collections_by_series_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(series_id): Path<String>,
) -> Result<Json<Vec<CollectionDto>>, ApiError> {
    let mut c = state.db.read().await?;
    check_content_restriction_series(&mut c, &principal.user, &series_id).await?;
    let context = SearchContext::new(&principal.user);
    let collections = series_collection::find_all_containing_series_id(&mut c, &series_id, &context).await?;
    Ok(Json(collections.into_iter().map(CollectionDto::from).collect()))
}

/// The series is not checked.
async fn series_analyze(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(series_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let books = dao::book::find_all_by_series_id(&mut state.db.read().await?, &series_id).await?;
    let emitter = &state.services.task_emitter;
    emitter.analyze_book(&books, HIGH_PRIORITY).await?;
    Ok(StatusCode::ACCEPTED)
}

/// The series is not checked.
async fn series_refresh_metadata(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(series_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let books = dao::book::find_all_by_series_id(&mut state.db.read().await?, &series_id).await?;
    let emitter = &state.services.task_emitter;
    let capabilities = BookMetadataPatchCapability::ALL;
    emitter
        .refresh_book_metadata(&books, capabilities, HIGH_PRIORITY)
        .await?;
    emitter.refresh_book_local_artwork(&books, HIGH_PRIORITY).await?;
    emitter
        .refresh_series_local_artwork(vec![series_id], HIGH_PRIORITY)
        .await?;
    Ok(StatusCode::ACCEPTED)
}

async fn update_series_metadata(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(series_id): Path<String>,
    ValidJson(new_metadata): ValidJson<SeriesMetadataUpdateDto>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let mut c = state.db.begin().await?;
    let existing = series_metadata::find_by_id_or_null(&mut c, &series_id).await?;
    let updated = new_metadata.patch(existing.ok_or(StatusCode::NOT_FOUND)?)?;
    series_metadata::update(&mut c, &updated).await?;
    let series = dao::series::find_by_id_or_null(&mut c, &series_id).await?;
    c.commit().await?;
    if let Some(series) = series {
        state.events.publish(DomainEvent::SeriesUpdated(series));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn mark_series_as_read(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(series_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    check_content_restriction_series(&mut state.db.read().await?, &principal.user, &series_id).await?;
    series_lifecycle::mark_read_progress_completed(&state.services, &series_id, &principal.user).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn mark_series_as_unread(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(series_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    check_content_restriction_series(&mut state.db.read().await?, &principal.user, &series_id).await?;
    series_lifecycle::delete_read_progress(&state.services, &series_id, &principal.user).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_mihon_read_progress_by_series_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(series_id): Path<String>,
) -> Result<Json<TachiyomiReadProgressV2Dto>, ApiError> {
    let mut c = state.db.read().await?;
    check_content_restriction_series(&mut c, &principal.user, &series_id).await?;
    let progress = read_progress_dto::find_progress_v2_by_series(&mut c, &series_id, &principal.user.id).await?;
    Ok(Json(progress))
}

async fn update_mihon_read_progress_by_series_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(series_id): Path<String>,
    JsonBody(read_progress): JsonBody<TachiyomiReadProgressUpdateV2Dto>,
) -> Result<StatusCode, ApiError> {
    check_content_restriction_series(&mut state.db.read().await?, &principal.user, &series_id).await?;
    let search = BookSearch {
        condition: Some(BookCondition::SeriesId(Equality::Is { value: series_id })),
        full_text_search: None,
    };
    let pageable = Pageable::unpaged().sorted("metadata.numberSort", true);
    let books = find_all_books(&state, &search, &SearchContext::new(&principal.user), &pageable).await?;
    for book in books.content {
        let is_read = book.read_progress.is_some_and(|p| p.completed);
        if book.metadata.number_sort <= read_progress.last_book_number_sort_read && !is_read {
            book_lifecycle::mark_read_progress_completed(&state.services, &book.id, &principal.user).await?;
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn download_series_as_zip(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(series_id): Path<String>,
) -> Result<Response, ApiError> {
    principal.require(UserRole::FileDownload)?;
    let mut c = state.db.read().await?;
    check_content_restriction_series(&mut c, &principal.user, &series_id).await?;
    let books = dao::book::find_all_by_series_id(&mut c, &series_id).await?;
    let title = series_metadata::find_by_id(&mut c, &series_id).await?.title;
    let files = books.iter().map(|book| {
        let path = book.path();
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        ZipEntry { name, path }
    });
    Ok(zip_archive(&title, files.collect()))
}

/// The series is not checked.
async fn delete_series_file(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(series_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let emitter = &state.services.task_emitter;
    emitter.delete_series(&series_id, HIGHEST_PRIORITY).await?;
    Ok(StatusCode::ACCEPTED)
}
