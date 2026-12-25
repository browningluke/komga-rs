//! Ports `BookController.kt`, except for the import, which is in `book_import.rs`. The rest of the endpoints is in [`common_book`].
use crate::api::common_book::{
    self, ALL, PageRequest, check_content_restriction, find_book, find_book_with_media, get_book_last_modified,
    page_error,
};
use crate::api::content_restriction_checker::{
    check_content_restriction_book, check_content_restriction_book_thumbnail, check_content_restriction_of_book,
};
use crate::api::dto::{
    MEDIATYPE_DIVINA_JSON_VALUE, MEDIATYPE_POSITION_LIST_JSON_VALUE, MEDIATYPE_WEBPUB_JSON_VALUE, WPPublicationDto,
};
use crate::api::rest::dto::{BookMetadataUpdateDto, PageDto, R2Positions, ReadProgressUpdateDto, ThumbnailBookDto};
use crate::api::rest::series_collection::uploaded_thumbnail;
use crate::api::search::{find_all_books, page_request, page_request_or, page_request_sorted, sort_by};
use crate::api::web_pub_generator::WebPubGenerator;
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::json::{JsonBody, JsonMap, PageJson, ValidJson};
use crate::web::multipart::Upload;
use crate::web::negotiation::{JPEG, JSON, produces};
use crate::web::params::{Params, path_int};
use crate::web::request::RequestInfo;
use crate::web::response::{check_not_modified, media_type_or_default, not_modified, not_modified_headers};
use crate::web::security::KomgaPrincipal;
use crate::web::validation::{Validate, Violations};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, patch, post, put};
use axum::{Json, Router};
use chrono::NaiveTime;
use indexmap::IndexSet;
use komga_core::Error;
use komga_core::dto::{BookDto, ReadListDto};
use komga_core::event::DomainEvent;
use komga_core::model::{
    BookMetadataPatchCapability, MarkSelectedPreference, MediaProfile, MediaStatus, ReadStatus, Thumbnail, UserRole,
};
use komga_core::page::{Page, Pageable};
use komga_core::search::{BookCondition, BookSearch, DateOp, Equality, EqualityNullable, SearchContext};
use komga_core::task::{DEFAULT_PRIORITY, HIGH_PRIORITY, HIGHEST_PRIORITY, LOWEST_PRIORITY};
use komga_db::Conn;
use komga_db::dao::thumbnail::ThumbnailOwner;
use komga_db::dao::{self, book_dto, book_metadata, media, read_list};
use komga_service::book_analyzer::get_pdf_pages_dynamic;
use komga_service::book_lifecycle;

const WEBPUB: &[&str] = &[MEDIATYPE_WEBPUB_JSON_VALUE];
const DIVINA: &[&str] = &[MEDIATYPE_DIVINA_JSON_VALUE];
const WEBPUB_OR_DIVINA: &[&str] = &[MEDIATYPE_WEBPUB_JSON_VALUE, MEDIATYPE_DIVINA_JSON_VALUE];
const POSITION_LIST: &[&str] = &[MEDIATYPE_POSITION_LIST_JSON_VALUE];

pub fn router() -> Router<AppState> {
    let json = Router::new()
        .route("/api/v1/books", get(get_all_books_deprecated))
        .route("/api/v1/books/list", post(get_books).get(unknown_book))
        .route("/api/v1/books/import", get(unknown_book))
        .route("/api/v1/books/latest", get(get_books_latest))
        .route("/api/v1/books/ondeck", get(get_books_on_deck))
        .route("/api/v1/books/duplicates", get(get_books_duplicates))
        .route(
            "/api/v1/books/metadata",
            patch(update_book_metadata_by_batch).get(unknown_book),
        )
        .route(
            "/api/v1/books/thumbnails",
            put(books_regenerate_thumbnails).get(unknown_book),
        )
        .route("/api/v1/books/{bookId}", get(get_book_by_id))
        .route("/api/v1/books/{bookId}/previous", get(get_book_sibling_previous))
        .route("/api/v1/books/{bookId}/next", get(get_book_sibling_next))
        .route("/api/v1/books/{bookId}/readlists", get(get_read_lists_by_book_id))
        .route(
            "/api/v1/books/{bookId}/thumbnails",
            get(get_book_thumbnails).post(add_user_uploaded_book_thumbnail),
        )
        .route(
            "/api/v1/books/{bookId}/thumbnails/{thumbnailId}",
            delete(delete_user_uploaded_book_thumbnail),
        )
        .route(
            "/api/v1/books/{bookId}/thumbnails/{thumbnailId}/selected",
            put(mark_book_thumbnail_selected),
        )
        .route("/api/v1/books/{bookId}/pages", get(get_book_pages))
        .route("/api/v1/books/{bookId}/analyze", post(book_analyze))
        .route("/api/v1/books/{bookId}/metadata/refresh", post(book_refresh_metadata))
        .route("/api/v1/books/{bookId}/metadata", patch(update_book_metadata))
        .route(
            "/api/v1/books/{bookId}/read-progress",
            patch(mark_book_read_progress).delete(delete_book_read_progress),
        )
        .route("/api/v1/books/{bookId}/file", delete(delete_book_file));
    let images = Router::new()
        .route("/api/v1/books/{bookId}/thumbnail", get(get_book_thumbnail))
        .route(
            "/api/v1/books/{bookId}/thumbnails/{thumbnailId}",
            get(get_book_thumbnail_by_id),
        )
        .route(
            "/api/v1/books/{bookId}/pages/{pageNumber}/thumbnail",
            get(get_book_page_thumbnail_by_number),
        );
    let pages = Router::new().route(
        "/api/v1/books/{bookId}/pages/{pageNumber}",
        get(get_book_page_by_number),
    );
    let manifest = Router::new().route("/api/v1/books/{bookId}/manifest", get(get_book_web_pub_manifest));
    let web_pub = Router::new()
        .route(
            "/api/v1/books/{bookId}/manifest/epub",
            get(get_book_web_pub_manifest_epub),
        )
        .route(
            "/api/v1/books/{bookId}/manifest/pdf",
            get(get_book_web_pub_manifest_pdf),
        );
    let divina = Router::new().route(
        "/api/v1/books/{bookId}/manifest/divina",
        get(get_book_web_pub_manifest_divina),
    );
    let positions = Router::new().route("/api/v1/books/{bookId}/positions", get(get_book_positions));
    produces(JSON, json)
        .merge(produces(JPEG, images))
        .merge(produces(ALL, pages))
        .merge(produces(WEBPUB_OR_DIVINA, manifest))
        .merge(produces(WEBPUB, web_pub))
        .merge(produces(DIVINA, divina))
        .merge(produces(POSITION_LIST, positions))
}

type PageOfBooks = Result<Json<PageJson<BookDto>>, ApiError>;

fn to_json(page: Page<BookDto>, principal: &KomgaPrincipal) -> Json<PageJson<BookDto>> {
    let restrict = !principal.user.is_admin();
    Json(PageJson(page.map(|book| book.restrict_url(restrict))))
}

/// Same as `AnyOfBook(values.map { ... })`, or nothing without values.
pub fn any_of<T>(values: Option<Vec<T>>, condition: impl Fn(T) -> BookCondition) -> Option<BookCondition> {
    let values = values.filter(|values| !values.is_empty())?;
    Some(BookCondition::AnyOf(values.into_iter().map(condition).collect()))
}

pub fn media_status_is(value: MediaStatus) -> BookCondition {
    BookCondition::MediaStatus(Equality::Is { value })
}

pub fn read_status_is(value: ReadStatus) -> BookCondition {
    BookCondition::ReadStatus(Equality::Is { value })
}

pub fn tag_is(value: String) -> BookCondition {
    BookCondition::Tag(EqualityNullable::Is { value })
}

async fn get_all_books_deprecated(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> PageOfBooks {
    let search_term = params.text("search");
    let library_ids = params.list("library_id");
    let media_status = params.enums("media_status")?;
    let read_status = params.enums("read_status")?;
    let released_after = params.opt_date("released_after")?.map(|date| {
        let date_time = date.and_time(NaiveTime::MIN).and_utc().fixed_offset();
        BookCondition::ReleaseDate(DateOp::After { date_time })
    });
    let tags = params.list("tag");
    let unpaged = params.bool("unpaged", false)?;
    let pageable = page_request(&params, unpaged, search_term.as_deref());
    let library_id_is = |value| BookCondition::LibraryId(Equality::Is { value });
    let conditions = [
        any_of(library_ids, library_id_is),
        any_of(media_status, media_status_is),
        any_of(read_status, read_status_is),
        any_of(tags, tag_is),
        released_after,
    ];
    let search = BookSearch {
        condition: Some(BookCondition::AllOf(conditions.into_iter().flatten().collect())),
        full_text_search: search_term,
    };
    let page = find_all_books(&state, &search, &SearchContext::new(&principal.user), &pageable).await?;
    Ok(to_json(page, &principal))
}

async fn get_books(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
    JsonBody(search): JsonBody<BookSearch>,
) -> PageOfBooks {
    let unpaged = params.bool("unpaged", false)?;
    let pageable = page_request(&params, unpaged, search.full_text_search.as_deref());
    let page = find_all_books(&state, &search, &SearchContext::new(&principal.user), &pageable).await?;
    Ok(to_json(page, &principal))
}

async fn get_books_latest(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> PageOfBooks {
    let unpaged = params.bool("unpaged", false)?;
    let pageable = page_request_sorted(&params, unpaged, "lastModifiedDate", false);
    let context = SearchContext::new(&principal.user);
    let page = find_all_books(&state, &BookSearch::default(), &context, &pageable).await?;
    Ok(to_json(page, &principal))
}

async fn get_books_on_deck(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> PageOfBooks {
    let user = &principal.user;
    let library_ids = user.authorized_library_ids(params.list("library_id").as_deref());
    let page = book_dto::find_all_on_deck(
        &mut state.db.read().await?,
        &user.id,
        library_ids.as_deref(),
        &params.pageable(),
        &user.restrictions,
    )
    .await?;
    Ok(to_json(page, &principal))
}

async fn get_books_duplicates(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> PageOfBooks {
    let unpaged = params.bool("unpaged", false)?;
    principal.require(UserRole::Admin)?;
    let pageable = match unpaged {
        true => Pageable::unpaged(),
        false => page_request_or(&params, false, sort_by("fileHash", true)),
    };
    let mut c = state.db.read().await?;
    let page = book_dto::find_all_duplicates(&mut c, &principal.user.id, &pageable).await?;
    Ok(Json(PageJson(page)))
}

fn to_response(book: Option<BookDto>, principal: &KomgaPrincipal) -> Result<Json<BookDto>, ApiError> {
    let book = book.ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(book.restrict_url(!principal.user.is_admin())))
}

async fn get_book_by_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
) -> Result<Json<BookDto>, ApiError> {
    let mut c = state.db.read().await?;
    let book = book_dto::find_by_id_or_null(&mut c, &book_id, &principal.user.id).await?;
    if let Some(book) = &book {
        check_content_restriction_of_book(&mut c, &principal.user, &book.library_id, &book.series_id).await?;
    }
    to_response(book, &principal)
}

/// For the paths which only have other methods: in the original, their name is then the id of a book.
async fn unknown_book() -> ApiError {
    StatusCode::NOT_FOUND.into()
}

async fn get_book_sibling_previous(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
) -> Result<Json<BookDto>, ApiError> {
    let mut c = state.db.read().await?;
    check_content_restriction_book(&mut c, &principal.user, &book_id).await?;
    let book = book_dto::find_previous_in_series_or_null(&mut c, &book_id, &principal.user.id).await?;
    to_response(book, &principal)
}

async fn get_book_sibling_next(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
) -> Result<Json<BookDto>, ApiError> {
    let mut c = state.db.read().await?;
    check_content_restriction_book(&mut c, &principal.user, &book_id).await?;
    let book = book_dto::find_next_in_series_or_null(&mut c, &book_id, &principal.user.id).await?;
    to_response(book, &principal)
}

async fn get_read_lists_by_book_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
) -> Result<Json<Vec<ReadListDto>>, ApiError> {
    let mut c = state.db.read().await?;
    check_content_restriction_book(&mut c, &principal.user, &book_id).await?;
    let context = SearchContext::new(&principal.user);
    let read_lists = read_list::find_all_containing_book_id(&mut c, &book_id, &context).await?;
    Ok(Json(read_lists.into_iter().map(ReadListDto::from).collect()))
}

/// The media type is always the one of `produces`, even if the image has another one.
pub fn jpeg_response(bytes: Option<Vec<u8>>) -> Result<Response, ApiError> {
    let bytes = bytes.ok_or(StatusCode::NOT_FOUND)?;
    Ok(([(header::CONTENT_TYPE, "image/jpeg")], bytes).into_response())
}

async fn get_book_thumbnail(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
) -> Result<Response, ApiError> {
    check_content_restriction_book(&mut state.db.read().await?, &principal.user, &book_id).await?;
    let thumbnail = book_lifecycle::get_thumbnail_bytes(&state.services, &book_id, None).await?;
    jpeg_response(thumbnail.map(|t| t.bytes))
}

async fn get_book_thumbnail_by_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((book_id, thumbnail_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let mut c = state.db.read().await?;
    check_content_restriction_book(&mut c, &principal.user, &book_id).await?;
    check_content_restriction_book_thumbnail(&mut c, &principal.user, &thumbnail_id).await?;
    drop(c);
    let thumbnail = book_lifecycle::get_thumbnail_bytes_by_thumbnail_id(&state.services, &thumbnail_id).await?;
    jpeg_response(thumbnail.map(|t| t.bytes))
}

async fn get_book_thumbnails(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
) -> Result<Json<Vec<ThumbnailBookDto>>, ApiError> {
    let mut c = state.db.read().await?;
    check_content_restriction_book(&mut c, &principal.user, &book_id).await?;
    let thumbnails = dao::thumbnail::find_all_by_owner_id(&mut c, ThumbnailOwner::Book, &book_id).await?;
    Ok(Json(thumbnails.into_iter().map(ThumbnailBookDto::from).collect()))
}

async fn add_user_uploaded_book_thumbnail(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
    mut upload: Upload,
) -> Result<Json<ThumbnailBookDto>, ApiError> {
    let file = upload.file("file")?;
    let selected = upload.params.bool("selected", true)?;
    principal.require(UserRole::Admin)?;
    let book = find_book(&mut state.db.read().await?, &book_id).await?;
    let thumbnail = uploaded_thumbnail(book.id, file.bytes, selected).await?;
    let mark_selected = match selected {
        true => MarkSelectedPreference::Yes,
        false => MarkSelectedPreference::No,
    };
    let thumbnail = book_lifecycle::add_thumbnail_for_book(&state.services, thumbnail, mark_selected).await?;
    Ok(Json(thumbnail.into()))
}

/// The poster, which has to be the one of the book.
async fn find_poster(c: &mut Conn, book_id: &str, thumbnail_id: &str) -> Result<Thumbnail, ApiError> {
    let book = find_book(c, book_id).await?;
    let poster = dao::thumbnail::find_by_id_or_null(c, ThumbnailOwner::Book, thumbnail_id).await?;
    let mut poster = poster.ok_or(StatusCode::NOT_FOUND)?;
    if poster.owner_id != book.id {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    poster.thumbnail = None;
    Ok(poster)
}

async fn mark_book_thumbnail_selected(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((book_id, thumbnail_id)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let mut c = state.db.begin().await?;
    let mut poster = find_poster(&mut c, &book_id, &thumbnail_id).await?;
    dao::thumbnail::mark_selected(&mut c, ThumbnailOwner::Book, &poster).await?;
    c.commit().await?;
    poster.selected = true;
    state.events.publish(DomainEvent::ThumbnailBookAdded(poster));
    Ok(StatusCode::ACCEPTED)
}

async fn delete_user_uploaded_book_thumbnail(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((book_id, thumbnail_id)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let poster = find_poster(&mut state.db.read().await?, &book_id, &thumbnail_id).await?;
    book_lifecycle::delete_thumbnail_for_book(&state.services, poster).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn get_book_pages(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
) -> Result<Json<Vec<PageDto>>, ApiError> {
    let mut c = state.db.read().await?;
    let book = find_book(&mut c, &book_id).await?;
    check_content_restriction(&mut c, &principal.user, &book).await?;
    let media = media::find_by_id(&mut c, &book_id).await?;
    let reason = match media.status {
        MediaStatus::Unknown => "Book has not been analyzed yet",
        MediaStatus::Outdated => "Book is outdated and must be re-analyzed",
        MediaStatus::Error => "Book analysis failed",
        MediaStatus::Unsupported => "Book format is not supported",
        MediaStatus::Ready => {
            let pages = match media.profile() {
                Some(MediaProfile::Pdf) => get_pdf_pages_dynamic(&media)?,
                _ => media.pages,
            };
            return Ok(Json(PageDto::from_pages(pages)));
        }
    };
    Err(ApiError::new(StatusCode::NOT_FOUND, reason))
}

async fn get_book_page_by_number(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((book_id, page_number)): Path<(String, String)>,
    params: Params,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let page_number = path_int("pageNumber", &page_number)?;
    let convert_to = params.text("convert");
    let zero_based = params.bool_or_default("zero_based", false)?;
    let content_negotiation = params.bool_or_default("contentNegotiation", true)?;
    principal.require(UserRole::PageStreaming)?;
    let page_number = if zero_based {
        page_number.wrapping_add(1)
    } else {
        page_number
    };
    let request = PageRequest {
        method: &method,
        headers: &headers,
        convert_to: convert_to.as_deref(),
        content_negotiation,
    };
    common_book::get_book_page_internal(&state, &principal, &book_id, page_number, request).await
}

async fn get_book_page_thumbnail_by_number(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((book_id, page_number)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    const SIZE: u32 = 300;
    let page_number = path_int("pageNumber", &page_number)?;
    let mut c = state.db.read().await?;
    let book = find_book_with_media(&mut c, &book_id).await?;
    let last_modified = get_book_last_modified(&book.media);
    if check_not_modified(&method, &headers, last_modified) {
        return Ok(not_modified(last_modified));
    }
    check_content_restriction(&mut c, &principal.user, &book.book).await?;
    drop(c);
    let page = book_lifecycle::get_book_page(&state.services, book, page_number, None, Some(SIZE)).await;
    let page = page.map_err(page_error)?;
    let content_type = [(header::CONTENT_TYPE, media_type_or_default(Some(&page.media_type)))];
    Ok((content_type, not_modified_headers(last_modified), page.bytes).into_response())
}

fn manifest_response(manifest: WPPublicationDto) -> Response {
    ([(header::CONTENT_TYPE, manifest.media_type)], Json(manifest)).into_response()
}

async fn get_book_web_pub_manifest(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    Path(book_id): Path<String>,
) -> Result<Response, ApiError> {
    let generator = WebPubGenerator::new(&info);
    let manifest = common_book::get_web_pub_manifest_internal(&state, &principal, &book_id, &generator).await?;
    Ok(manifest_response(manifest))
}

async fn get_book_web_pub_manifest_epub(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    Path(book_id): Path<String>,
) -> Result<Response, ApiError> {
    let generator = WebPubGenerator::new(&info);
    let manifest = common_book::get_web_pub_manifest_epub_internal(&state, &principal, &book_id, &generator).await?;
    Ok(manifest_response(manifest))
}

async fn get_book_web_pub_manifest_pdf(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    Path(book_id): Path<String>,
) -> Result<Response, ApiError> {
    let generator = WebPubGenerator::new(&info);
    let manifest = common_book::get_web_pub_manifest_pdf_internal(&state, &principal, &book_id, &generator).await?;
    Ok(manifest_response(manifest))
}

async fn get_book_web_pub_manifest_divina(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    Path(book_id): Path<String>,
) -> Result<Response, ApiError> {
    let generator = WebPubGenerator::new(&info);
    let manifest = common_book::get_web_pub_manifest_divina_internal(&state, &principal, &book_id, &generator).await?;
    Ok(manifest_response(manifest))
}

async fn get_book_positions(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let mut c = state.db.read().await?;
    let book = find_book_with_media(&mut c, &book_id).await?;
    let last_modified = get_book_last_modified(&book.media);
    if check_not_modified(&method, &headers, last_modified) {
        return Ok(not_modified(last_modified));
    }
    check_content_restriction(&mut c, &principal.user, &book.book).await?;
    let extension = media::find_extension_by_id_or_null(&mut c, &book_id).await?;
    let positions = extension.ok_or(StatusCode::NOT_FOUND)?.positions;
    let total = positions.len();
    Ok((
        [(header::CONTENT_TYPE, MEDIATYPE_POSITION_LIST_JSON_VALUE)],
        not_modified_headers(last_modified),
        Json(R2Positions { total, positions }),
    )
        .into_response())
}

async fn book_analyze(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let book = find_book(&mut state.db.read().await?, &book_id).await?;
    let emitter = &state.services.task_emitter;
    emitter.analyze_book(&[book], HIGH_PRIORITY).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn book_refresh_metadata(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let books = [find_book(&mut state.db.read().await?, &book_id).await?];
    let emitter = &state.services.task_emitter;
    let capabilities = BookMetadataPatchCapability::ALL;
    emitter
        .refresh_book_metadata(&books, capabilities, HIGH_PRIORITY)
        .await?;
    emitter.refresh_book_local_artwork(&books, HIGH_PRIORITY).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn update_book_metadata(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
    ValidJson(new_metadata): ValidJson<BookMetadataUpdateDto>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let mut c = state.db.begin().await?;
    let existing = book_metadata::find_by_id_or_null(&mut c, &book_id).await?;
    let updated = new_metadata.patch(existing.ok_or(StatusCode::NOT_FOUND)?)?;
    book_metadata::update(&mut c, &updated).await?;
    let book = dao::book::find_by_id_or_null(&mut c, &book_id).await?;
    c.commit().await?;
    if let Some(book) = book {
        let emitter = &state.services.task_emitter;
        emitter
            .aggregate_series_metadata(&book.series_id, DEFAULT_PRIORITY)
            .await?;
        state.events.publish(DomainEvent::BookUpdated(book));
    }
    Ok(StatusCode::NO_CONTENT)
}

/// Unknown books are ignored.
async fn update_book_metadata_by_batch(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    JsonBody(new_metadatas): JsonBody<JsonMap<BookMetadataUpdateDto>>,
) -> Result<StatusCode, ApiError> {
    let mut violations = Violations::default();
    new_metadatas.values().for_each(|m| m.validate(&mut violations));
    if violations.into_result().is_err() {
        // unlike for a single book, the original doesn't list what is wrong
        return Err(ApiError::bad_request("Validation failed"));
    }
    principal.require(UserRole::Admin)?;
    let mut updated_books = vec![];
    let mut c = state.db.begin().await?;
    for (book_id, new_metadata) in new_metadatas {
        let Some(existing) = book_metadata::find_by_id_or_null(&mut c, &book_id).await? else {
            continue;
        };
        book_metadata::update(&mut c, &new_metadata.patch(existing)?).await?;
        updated_books.extend(dao::book::find_by_id_or_null(&mut c, &book_id).await?);
    }
    c.commit().await?;
    let series_ids: IndexSet<String> = updated_books.iter().map(|b| b.series_id.clone()).collect();
    for book in updated_books {
        state.events.publish(DomainEvent::BookUpdated(book));
    }
    for series_id in series_ids {
        let emitter = &state.services.task_emitter;
        emitter.aggregate_series_metadata(&series_id, DEFAULT_PRIORITY).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn mark_book_read_progress(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
    ValidJson(read_progress): ValidJson<ReadProgressUpdateDto>,
) -> Result<StatusCode, ApiError> {
    let mut c = state.db.read().await?;
    let book = find_book(&mut c, &book_id).await?;
    check_content_restriction(&mut c, &principal.user, &book).await?;
    drop(c);
    let (services, user) = (&state.services, &principal.user);
    let result = match read_progress.page {
        Some(page) if read_progress.completed != Some(true) => {
            book_lifecycle::mark_read_progress(services, &book, user, page).await
        }
        _ => book_lifecycle::mark_read_progress_completed(services, &book.id, user).await,
    };
    match result {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        // an EPUB with fewer positions than pages
        Err(e @ Error::IndexOutOfBounds(_)) => Err(ApiError::internal(e)),
        Err(e) => Err(e.into()),
    }
}

async fn delete_book_read_progress(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let mut c = state.db.read().await?;
    let book = find_book(&mut c, &book_id).await?;
    check_content_restriction(&mut c, &principal.user, &book).await?;
    drop(c);
    book_lifecycle::delete_read_progress(&state.services, &book, &principal.user).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The book is not checked.
async fn delete_book_file(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let emitter = &state.services.task_emitter;
    emitter.delete_book(&book_id, HIGHEST_PRIORITY).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn books_regenerate_thumbnails(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> Result<StatusCode, ApiError> {
    let for_bigger_result_only = params.bool("for_bigger_result_only", false)?;
    principal.require(UserRole::Admin)?;
    let emitter = &state.services.task_emitter;
    emitter
        .find_book_thumbnails_to_regenerate(for_bigger_result_only, LOWEST_PRIORITY)
        .await?;
    Ok(StatusCode::ACCEPTED)
}
