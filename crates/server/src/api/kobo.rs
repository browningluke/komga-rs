//! Ports `KoboController.kt`: the API of the Kobo store, as devices use it.
//!
//! Devices have the address of this server instead of the one of the store, with an API key in the path. What is not
//! known here is sent to the store when the proxy is enabled.
use super::common_book::{check_content_restriction, find_book, find_book_with_media, get_book_file_internal};
use super::content_restriction_checker::{check_content_restriction_book, check_content_restriction_book_thumbnail};
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::filters::method_not_allowed;
use crate::web::json::{from_slice, read_body};
use crate::web::kobo_proxy::{
    CurrentRequest, IMAGE_HOST_URL, StoreResponse, X_KOBO_SYNC, X_KOBO_SYNCTOKEN, native_kobo_resources,
};
use crate::web::negotiation::{JPEG, JSON, OCTET_STREAM, negotiate, produces};
use crate::web::params::Params;
use crate::web::request::RequestInfo;
use crate::web::response::{JSON_UTF8, content_disposition, media_type_or_default};
use crate::web::security::KomgaPrincipal;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderName, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use futures::stream;
use indexmap::IndexMap;
use komga_core::Error;
use komga_core::dto::kobo::*;
use komga_core::model::{
    Book, KEPUB_DEFAULT, KomgaSyncToken, MediaType, R2Device, R2Location, R2Locator, R2Progression, SyncPoint,
    SyncPointBook, UserRole,
};
use komga_db::Conn;
use komga_db::dao::thumbnail::{self, ThumbnailOwner};
use komga_db::dao::{book, kobo_dto, media, read_progress, sync_point};
use komga_media::image::ImageType;
use komga_media::image::analyzer::get_dimension;
use komga_media::image::converter::convert_image;
use komga_service::kepub_cache::{ConvertedKepub, get_kepub};
use komga_service::services::blocking;
use komga_service::sync_point_lifecycle::{SyncItems, create_sync_point, find_items_to_sync, mark_synced};
use komga_service::{book_lifecycle, kobo};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use rand::distr::{Alphanumeric, SampleString};
use serde::Serialize;
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::os::unix::fs::FileExt;
use std::sync::Arc;

/// Empty JSON in base64.
const API_TOKEN: [(HeaderName, &str); 1] = [(HeaderName::from_static("x-kobo-apitoken"), "e30=")];

const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

pub fn router() -> Router<AppState> {
    let api = Router::new()
        .route("/kobo/{authToken}/ping", get(ping).fallback(catch_all))
        .route(
            "/kobo/{authToken}/v1/initialization",
            get(initialization).fallback(catch_all),
        )
        .route(
            "/kobo/{authToken}/v1/auth/device",
            post(auth_device).fallback(catch_all),
        )
        .route(
            "/kobo/{authToken}/v1/library/sync",
            get(sync_library).fallback(catch_all),
        )
        .route(
            "/kobo/{authToken}/v1/library/{bookId}/metadata",
            get(get_book_metadata).fallback(catch_all),
        )
        .route(
            "/kobo/{authToken}/v1/library/{bookId}/state",
            get(get_state).put(update_state).fallback(catch_all),
        )
        .route("/kobo/{authToken}", any(catch_all))
        .route("/kobo/{authToken}/", any(catch_all))
        .route("/kobo/{authToken}/{*path}", any(catch_all));
    let files = Router::new().route(
        "/kobo/{authToken}/v1/books/{bookId}/file/epub",
        get(get_book_file).fallback(catch_all),
    );
    let cover = get(get_book_cover).fallback(catch_all);
    let covers = Router::new()
        .route(
            "/kobo/{authToken}/v1/books/{thumbnailId}/thumbnail/{width}/{height}/{isGreyScale}/image.jpg",
            cover.clone(),
        )
        .route(
            "/kobo/{authToken}/v1/books/{thumbnailId}/thumbnail/{width}/{height}/{quality}/{isGreyScale}/image.jpg",
            cover,
        );
    // clients which only accept JSON get the answer of `catch_all`
    produces(JSON, api)
        .merge(produces(&["application/octet-stream", "application/json"], files))
        .merge(produces(&["image/jpeg", "application/json"], covers))
}

fn json_response(value: &impl Serialize) -> Result<Response, ApiError> {
    let body = serde_json::to_vec(value).map_err(ApiError::internal)?;
    Ok((JSON_UTF8, body).into_response())
}

fn is_proxy_enabled(state: &AppState) -> bool {
    state.settings.get().kobo_proxy
}

async fn ping() -> impl IntoResponse {
    (JSON_UTF8, "pong")
}

async fn initialization(
    State(state): State<AppState>,
    info: RequestInfo,
    Path(auth_token): Path<String>,
    request: CurrentRequest,
) -> Result<Response, ApiError> {
    let mut resources = None;
    if is_proxy_enabled(&state) {
        match state.kobo_proxy.proxy_current_request(&request, None, None).await {
            Ok(response) => resources = resources_of_store(response),
            Err(e) if e.status() == StatusCode::UNAUTHORIZED => return Err(e),
            Err(_) => tracing::warn!("Failed to get response from Kobo /v1/initialization, fallback to noproxy"),
        }
    }
    let mut resources = resources.unwrap_or_else(native_kobo_resources);
    let base_url = info.base_url();
    let books = format!("{base_url}/kobo/{auth_token}/v1/books");
    for (name, url) in [
        ("image_host", base_url),
        (
            "image_url_template",
            format!("{books}/{{ImageId}}/thumbnail/{{Width}}/{{Height}}/false/image.jpg"),
        ),
        (
            "image_url_quality_template",
            format!("{books}/{{ImageId}}/thumbnail/{{Width}}/{{Height}}/{{Quality}}/{{IsGreyscale}}/image.jpg"),
        ),
    ] {
        resources.insert(name.to_owned(), url.into());
    }
    let response = json_response(&ResourcesDto {
        resources: resources.into(),
    })?;
    Ok((API_TOKEN, response).into_response())
}

fn resources_of_store(response: StoreResponse) -> Option<Map<String, Value>> {
    let mut body: Value = serde_json::from_slice(&response.body?).ok()?;
    match body.get_mut("Resources")?.take() {
        Value::Object(resources) => Some(resources),
        _ => None,
    }
}

/// Keys of users are in the path, so this is not used for the authentication. Without the store, devices only need an
/// answer which looks like the one of the store.
async fn auth_device(State(state): State<AppState>, request: CurrentRequest, body: Body) -> Result<Response, ApiError> {
    let body = read_required_body(body).await?;
    if is_proxy_enabled(&state) {
        let proxy = &state.kobo_proxy;
        match proxy.proxy_current_request(&request, Some(body.clone()), None).await {
            Ok(response) => return Ok(response.into_response()),
            Err(_) => tracing::warn!("Failed to get response from Kobo /v1/auth/device, fallback to noproxy"),
        }
    }
    let body: Value = from_slice(&body)?;
    let user_key = match body.get("UserKey") {
        Some(Value::String(key)) => key.clone(),
        None | Some(Value::Array(_) | Value::Object(_)) => String::new(),
        Some(other) => other.to_string(),
    };
    let token = || Alphanumeric.sample_string(&mut rand::rng(), 24);
    json_response(&AuthDto {
        access_token: token(),
        refresh_token: token(),
        token_type: "Bearer".to_owned(),
        tracking_id: uuid::Uuid::new_v4().to_string(),
        user_key,
    })
}

async fn read_required_body(body: Body) -> Result<Bytes, ApiError> {
    let body = read_body(body).await?;
    match body.is_empty() {
        true => Err(ApiError::bad_request("Required request body is missing")),
        false => Ok(body),
    }
}

/// An element of the response to a sync.
#[derive(Serialize)]
#[serde(untagged)]
enum SyncResult {
    Komga(SyncResultDto),
    /// As it was sent by the store.
    Store(Box<RawValue>),
}

/// Devices ask again until they get everything. The state is in two sync points, whose ids are in the token: the last
/// one the device received completely, and the one it is receiving.
async fn sync_library(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    Path(auth_token): Path<String>,
    request: CurrentRequest,
) -> Result<Response, ApiError> {
    let token = request.headers.get(X_KOBO_SYNCTOKEN).and_then(|t| t.to_str().ok());
    let mut token = token.map(kobo::from_base64).unwrap_or_default();
    let user = &principal.user;

    let mut c = state.db.read().await?;
    let ongoing = get_sync_point_verified(&mut c, token.ongoing_sync_point_id.as_deref(), &user.id).await?;
    let from = get_sync_point_verified(&mut c, token.last_successful_sync_point_id.as_deref(), &user.id).await?;
    drop(c);
    let to = match ongoing {
        Some(sync_point) => sync_point,
        None => {
            let api_key_id = principal.api_key.as_ref().map(|k| k.id.as_str());
            // for now we sync all libraries
            create_sync_point(&state.services, user, api_key_id, None).await?
        }
    };
    tracing::debug!("Library sync from {from:?} to {to:?}");

    let mut c = state.db.read().await?;
    let limit = state.config.komga.kobo.sync_item_limit;
    let items = find_items_to_sync(&mut c, from.as_ref().map(|s| s.id.as_str()), &to.id, limit).await?;
    let urls = DownloadUrls::new(&state, &info, &auth_token);
    let results = to_sync_results(&mut c, &items, &to.id, &user.id, &urls).await?;
    // the store can take long
    drop(c);
    let mut results: Vec<SyncResult> = results.into_iter().map(SyncResult::Komga).collect();

    let mut should_continue = items.should_continue;
    // the store comes last
    if !should_continue && is_proxy_enabled(&state) {
        match sync_with_store(&state, &request, &token).await {
            Ok(store) => {
                results.extend(store.results.into_iter().map(SyncResult::Store));
                token.raw_kobo_sync_token = store.raw_sync_token.unwrap_or(token.raw_kobo_sync_token);
                should_continue = store.should_continue;
            }
            Err(e) => tracing::error!("Kobo sync endpoint failure: {}", e.message()),
        }
    }

    let mut c = state.db.begin().await?;
    mark_synced(&mut c, &to.id, &items).await?;
    if should_continue {
        token.ongoing_sync_point_id = Some(to.id);
    } else {
        if let Some(from) = from {
            sync_point::delete_one(&mut c, &from.id).await?;
        }
        token.ongoing_sync_point_id = None;
        token.last_successful_sync_point_id = Some(to.id);
    }
    c.commit().await?;

    let token = kobo::to_base64(&token).map_err(ApiError::internal)?;
    let proceed = should_continue.then_some([(X_KOBO_SYNC, "continue")]);
    let mut response = ([(X_KOBO_SYNCTOKEN, token)], json_response(&results)?).into_response();
    for (name, value) in proceed.into_iter().flatten() {
        response
            .headers_mut()
            .insert(name, header::HeaderValue::from_static(value));
    }
    Ok(response)
}

struct StoreSync {
    results: Vec<Box<RawValue>>,
    raw_sync_token: Option<String>,
    should_continue: bool,
}

async fn sync_with_store(
    state: &AppState,
    request: &CurrentRequest,
    token: &KomgaSyncToken,
) -> Result<StoreSync, ApiError> {
    let raw_token = Some(token.raw_kobo_sync_token.as_str());
    let response = state.kobo_proxy.proxy_current_request(request, None, raw_token).await?;
    let header = |name| response.headers.get(name).and_then(|v| v.to_str().ok());
    Ok(StoreSync {
        results: match &response.body {
            Some(body) => serde_json::from_slice(body).map_err(ApiError::internal)?,
            None => vec![],
        },
        raw_sync_token: header(X_KOBO_SYNCTOKEN).map(str::to_owned),
        should_continue: header(X_KOBO_SYNC).is_some_and(|v| v.eq_ignore_ascii_case("continue")),
    })
}

/// Only a sync point of the same user.
async fn get_sync_point_verified(c: &mut Conn, id: Option<&str>, user_id: &str) -> Result<Option<SyncPoint>, ApiError> {
    let Some(id) = id else { return Ok(None) };
    let sync_point = sync_point::find_by_id_or_null(c, id).await?;
    Ok(sync_point.filter(|s| s.user_id == user_id))
}

/// Books which were deleted since the sync point was created are left out. The next sync removes them.
async fn to_sync_results(
    c: &mut Conn,
    items: &SyncItems,
    to_sync_point_id: &str,
    user_id: &str,
    urls: &DownloadUrls,
) -> Result<Vec<SyncResultDto>, ApiError> {
    let id = |b: &SyncPointBook| b.book_id.clone();
    let sent = || items.books_added.iter().chain(&items.books_changed);
    let mut ids: Vec<String> = sent().map(id).collect();
    let metadata = kobo_dto::find_book_metadata_by_ids(c, &ids).await?;
    let metadata: HashMap<String, KoboBookMetadataDto> = metadata
        .into_iter()
        .map(|m| (m.entitlement_id.clone(), urls.add_to(m)))
        .collect();
    ids.extend(items.books_read_progress_changed.iter().map(id));
    let progress = read_progress::find_all_by_book_ids_and_user_id(c, &ids, user_id).await?;
    let progress: HashMap<&str, ReadingStateDto> = progress.iter().map(|p| (p.book_id.as_str(), p.into())).collect();

    let read_lists = items.read_lists_added.iter().chain(&items.read_lists_changed);
    let read_list_ids: Vec<String> = read_lists.map(|r| r.read_list_id.clone()).collect();
    let mut tag_items: IndexMap<String, Vec<TagItemDto>> = IndexMap::new();
    for b in sync_point::find_book_ids_by_read_list_ids(c, to_sync_point_id, &read_list_ids).await? {
        let items = tag_items.entry(b.read_list_id).or_default();
        items.push(TagItemDto::new(b.book_id));
    }

    let new_entitlement = |b: &SyncPointBook| {
        let state = progress.get(b.book_id.as_str()).cloned();
        SyncResultDto::NewEntitlement(Box::new(BookEntitlementContainerDto {
            book_entitlement: BookEntitlementDto::new(b, false),
            book_metadata: metadata.get(&b.book_id)?.clone(),
            reading_state: Some(state.unwrap_or_else(|| ReadingStateDto::empty(&b.book_id, b.created_date.and_utc()))),
        }))
        .into()
    };
    let changed_metadata = |b: &SyncPointBook| {
        let metadata = metadata.get(&b.book_id)?.clone();
        Some(SyncResultDto::ChangedProductMetadata(Box::new(metadata)))
    };
    let removed_entitlement = |b: &SyncPointBook| {
        SyncResultDto::ChangedEntitlement(Box::new(BookEntitlementContainerDto {
            book_entitlement: BookEntitlementDto::new(b, true),
            book_metadata: KoboBookMetadataDto::removed(&b.book_id),
            reading_state: None,
        }))
    };
    let reading_state = |b: &SyncPointBook| {
        let reading_state = progress.get(b.book_id.as_str())?.clone();
        Some(SyncResultDto::ChangedReadingState(Box::new(WrappedReadingStateDto {
            reading_state,
        })))
    };
    let mut results: Vec<SyncResultDto> = sent().filter_map(new_entitlement).collect();
    results.extend(items.books_changed.iter().filter_map(changed_metadata));
    results.extend(items.books_removed.iter().map(removed_entitlement));
    // devices ignore the reading state inside of the entitlement of a changed book
    let with_progress = items.books_changed.iter().chain(&items.books_read_progress_changed);
    results.extend(with_progress.filter_map(reading_state));
    let mut tag = |r| WrappedTagDto::new(r, tag_items.shift_remove(&r.read_list_id));
    results.extend(items.read_lists_added.iter().map(|r| SyncResultDto::NewTag(tag(r))));
    results.extend(
        items
            .read_lists_changed
            .iter()
            .map(|r| SyncResultDto::ChangedTag(tag(r))),
    );
    let removed = items.read_lists_removed.iter();
    results.extend(removed.map(|r| SyncResultDto::DeletedTag(WrappedTagDto::new(r, None))));
    Ok(results)
}

struct DownloadUrls {
    /// `https://example.org/kobo/{authToken}/v1/books`
    books: String,
    can_convert: bool,
}

impl DownloadUrls {
    fn new(state: &AppState, info: &RequestInfo, auth_token: &str) -> Self {
        let token = utf8_percent_encode(auth_token, SEGMENT);
        DownloadUrls {
            books: format!("{}/kobo/{token}/v1/books", info.base_url()),
            can_convert: state.services.kepub_converter.is_available(),
        }
    }

    fn add_to(&self, mut metadata: KoboBookMetadataDto) -> KoboBookMetadataDto {
        let (format, convert) = if metadata.is_pre_paginated {
            // shown in full screen, and with a page for each chapter the progress is precise enough
            (FormatDto::Epub3Fl, false)
        } else if metadata.is_kepub || self.can_convert {
            (FormatDto::Kepub, !metadata.is_kepub)
        } else {
            (FormatDto::Epub3, false)
        };
        let kepub_size = metadata.extra_file_sizes.get(KEPUB_DEFAULT).copied();
        let size = kepub_size.filter(|_| format == FormatDto::Kepub);
        metadata.download_urls = vec![DownloadUrlDto {
            drm_type: "None",
            format,
            size: size.unwrap_or(metadata.file_size),
            platform: "Generic",
            url: format!(
                "{}/{}/file/epub?convert_kepub={convert}",
                self.books, metadata.entitlement_id
            ),
        }];
        metadata
    }
}

async fn get_book_metadata(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    Path((auth_token, book_id)): Path<(String, String)>,
    request: CurrentRequest,
) -> Result<Response, ApiError> {
    let mut c = state.db.read().await?;
    if is_proxy_enabled(&state) && !book::exists_by_id(&mut c, &book_id).await? {
        drop(c);
        let response = state.kobo_proxy.proxy_current_request(&request, None, None).await?;
        return Ok(response.into_response());
    }
    check_content_restriction_book(&mut c, &principal.user, &book_id).await?;
    let metadata = kobo_dto::find_book_metadata_by_ids(&mut c, &[book_id]).await?;
    let urls = DownloadUrls::new(&state, &info, &auth_token);
    let metadata: Vec<_> = metadata.into_iter().map(|m| urls.add_to(m)).collect();
    json_response(&metadata)
}

/// The book, or `None` when the store has to be asked.
async fn find_book_or_ask_store(state: &AppState, c: &mut Conn, book_id: &str) -> Result<Option<Book>, ApiError> {
    if is_proxy_enabled(state) {
        return Ok(book::find_by_id_or_null(c, book_id).await?);
    }
    find_book(c, book_id).await.map(Some)
}

async fn get_state(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((_, book_id)): Path<(String, String)>,
    request: CurrentRequest,
) -> Result<Response, ApiError> {
    let mut c = state.db.read().await?;
    let Some(book) = find_book_or_ask_store(&state, &mut c, &book_id).await? else {
        drop(c);
        let response = state.kobo_proxy.proxy_current_request(&request, None, None).await?;
        return Ok(response.into_response());
    };
    check_content_restriction(&mut c, &principal.user, &book).await?;
    let progress = read_progress::find_by_book_id_and_user_id_or_null(&mut c, &book_id, &principal.user.id).await?;
    let state = match &progress {
        Some(progress) => ReadingStateDto::from(progress),
        None => ReadingStateDto::empty(&book.id, book.created_date.and_utc()),
    };
    json_response(&[state])
}

async fn update_state(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((_, book_id)): Path<(String, String)>,
    request: CurrentRequest,
    body: Body,
) -> Result<Response, ApiError> {
    let raw_body = read_required_body(body).await?;
    let body: ReadingStateStateUpdateDto = from_slice(&raw_body)?;
    let mut c = state.db.read().await?;
    let Some(book) = find_book_or_ask_store(&state, &mut c, &book_id).await? else {
        drop(c);
        let proxy = &state.kobo_proxy;
        let response = proxy.proxy_current_request(&request, Some(raw_body), None).await?;
        return Ok(response.into_response());
    };
    check_content_restriction(&mut c, &principal.user, &book).await?;
    let update = body.reading_states.into_iter().next().ok_or(StatusCode::BAD_REQUEST)?;
    let locator = to_locator(&mut c, &book, &update).await?;
    drop(c);

    let (id, name) = match &principal.api_key {
        Some(key) => (key.id.clone(), key.comment.clone()),
        None => ("unknown".to_owned(), "unknown".to_owned()),
    };
    let progression = R2Progression {
        modified: update.last_modified.into(),
        device: R2Device { id, name },
        locator,
    };
    let marked = book_lifecycle::mark_progression(&state.services, &book, &principal.user, progression).await;
    let (bookmark, statistics) = match marked {
        Ok(()) => (ResultDto::Success, ResultDto::Ignored),
        Err(e) => {
            tracing::error!("Could not update progression: {e}");
            (ResultDto::Failure, ResultDto::Failure)
        }
    };
    json_response(&RequestResultDto {
        request_result: bookmark,
        update_results: vec![ReadingStateUpdateResultDto {
            entitlement_id: book_id,
            current_bookmark_result: bookmark.wrapped(),
            statistics_result: statistics.wrapped(),
            status_info_result: bookmark.wrapped(),
        }],
    })
}

async fn to_locator(c: &mut Conn, book: &Book, update: &ReadingStateDto) -> Result<R2Locator, ApiError> {
    let bookmark = &update.current_bookmark;
    let (Some(location), Some(progress)) = (&bookmark.location, bookmark.content_source_progress_percent) else {
        return Err(StatusCode::BAD_REQUEST.into());
    };
    if update.status_info.status == StatusDto::Finished {
        // devices send the first resource instead of the last one
        let extension = media::find_extension_by_id_or_null(c, &book.id).await?;
        let last = extension.and_then(|mut e| e.positions.pop());
        return last.ok_or_else(|| {
            ApiError::internal(format!(
                "Epub extension not found for book {}. Book should be re-analyzed",
                book.id
            ))
        });
    }
    let is_kobo_span = |kind: &String| kind.eq_ignore_ascii_case("kobospan");
    Ok(R2Locator {
        href: location.source.clone(),
        // replaced by the one of the resource when it's saved
        media_type: "application/xhtml+xml".to_owned(),
        kobo_span: location
            .value
            .clone()
            .filter(|_| location.r#type.as_ref().is_some_and(is_kobo_span)),
        locations: Some(R2Location {
            progression: Some(progress / 100.0),
            total_progression: bookmark.progress_percent.map(|p| p / 100.0),
            ..Default::default()
        }),
        ..Default::default()
    })
}

async fn get_book_file(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((_, book_id)): Path<(String, String)>,
    params: Params,
    request: CurrentRequest,
) -> Result<Response, ApiError> {
    if negotiate(&request.headers, OCTET_STREAM).is_none() {
        return catch_all(State(state), request, Body::empty()).await;
    }
    let convert_to_kepub = params.bool("convert_kepub", false)?;
    principal.require(UserRole::FileDownload)?;
    if !convert_to_kepub {
        return get_book_file_internal(&state, &principal, &book_id).await;
    }
    let mut c = state.db.read().await?;
    let book = find_book_with_media(&mut c, &book_id).await?;
    check_content_restriction(&mut c, &principal.user, &book.book).await?;
    drop(c);
    let path = book.book.path();
    // also when the book is not an EPUB, or already a KEPUB
    let kepub = get_kepub(&state.services, book).await.map_err(ApiError::internal)?;
    let failed = || ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "Kepub conversion failed");
    let kepub = kepub.ok_or_else(failed)?;
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let headers = [
        (
            header::CONTENT_DISPOSITION,
            content_disposition("attachment", &format!("{name}.kepub.epub")),
        ),
        (
            header::CONTENT_TYPE,
            media_type_or_default(Some(MediaType::Epub.as_str())),
        ),
        (header::CONTENT_LENGTH, kepub.size.into()),
    ];
    Ok((headers, stream(kepub)).into_response())
}

/// Read by position, because others can read the same file.
fn stream(kepub: Arc<ConvertedKepub>) -> Body {
    const BUFFER_SIZE: u64 = 64 << 10;
    Body::from_stream(stream::try_unfold((kepub, 0), |(kepub, offset)| async move {
        let size = (kepub.size - offset).min(BUFFER_SIZE);
        if size == 0 {
            return Ok::<_, Error>(None);
        }
        let (kepub, chunk) = blocking(move || {
            let mut chunk = vec![0; size as usize];
            kepub.file.read_exact_at(&mut chunk, offset)?;
            Ok((kepub, Bytes::from(chunk)))
        })
        .await?;
        Ok(Some((chunk, (kepub, offset + size))))
    }))
}

/// Like the original, the size, the quality, and the colours which are asked for are ignored.
async fn get_book_cover(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(path): Path<HashMap<String, String>>,
    request: CurrentRequest,
) -> Result<Response, ApiError> {
    if negotiate(&request.headers, JPEG).is_none() {
        return catch_all(State(state), request, Body::empty()).await;
    }
    let segment = |name: &str| path.get(name).map(String::as_str).unwrap_or_default();
    let thumbnail_id = segment("thumbnailId");
    let mut c = state.db.read().await?;
    if is_proxy_enabled(&state) && !thumbnail::exists_by_id(&mut c, ThumbnailOwner::Book, thumbnail_id).await? {
        let encode = |name| utf8_percent_encode(segment(name), SEGMENT);
        let (id, width, height) = (encode("thumbnailId"), encode("width"), encode("height"));
        let location = format!("{IMAGE_HOST_URL}/{id}/{width}/{height}/false/image.jpg");
        return Ok((StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, location)]).into_response());
    }
    check_content_restriction_book_thumbnail(&mut c, &principal.user, thumbnail_id).await?;
    drop(c);
    let services = &state.services;
    let poster = book_lifecycle::get_thumbnail_bytes_by_thumbnail_id(services, thumbnail_id).await?;
    let poster = poster.ok_or(StatusCode::NOT_FOUND)?;
    let jpeg = ImageType::Jpeg.media_type();
    let bytes = if poster.media_type == jpeg {
        poster.bytes
    } else {
        // the decoded image and the new file, which can be as big
        let cost = get_dimension(&poster.bytes).map_or(64 << 20, |d| {
            u64::from(d.width.unsigned_abs()) * u64::from(d.height.unsigned_abs()) * 8
        });
        let convert = move |_: &_| convert_image(&poster.bytes, ImageType::Jpeg);
        let converted = services.memory_budget.run(cost, convert).await;
        converted.map_err(ApiError::internal)?
    };
    Ok(([(header::CONTENT_TYPE, jpeg)], bytes).into_response())
}

async fn catch_all(State(state): State<AppState>, request: CurrentRequest, body: Body) -> Result<Response, ApiError> {
    if request.method == Method::OPTIONS {
        return Ok(method_not_allowed(&request.method, "GET,HEAD,POST,PUT,PATCH,DELETE"));
    }
    if !is_proxy_enabled(&state) {
        return json_response(&json!({}));
    }
    let body = Some(read_body(body).await?).filter(|b| !b.is_empty());
    let response = state.kobo_proxy.proxy_current_request(&request, body, None).await?;
    Ok(response.into_response())
}
