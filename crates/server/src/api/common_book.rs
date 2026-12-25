//! Ports `CommonBookController.kt`. The controllers of OPDS and the REST API share these functions.
use super::content_restriction_checker::check_content_restriction_of_book;
use super::dto::{MEDIATYPE_PROGRESSION_JSON_VALUE, WPPublicationDto};
use super::web_pub_generator::WebPubGenerator;
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::json::JsonBody;
use crate::web::negotiation::{JSON, MediaRange, OCTET_STREAM, accept, produces};
use crate::web::params::path_int;
use crate::web::response::{
    check_not_modified, content_disposition, download, media_type_of_file, media_type_or_default, not_modified,
    not_modified_headers,
};
use crate::web::security::KomgaPrincipal;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use chrono::{DateTime, Local, Utc};
use komga_core::Error;
use komga_core::dto::BookDto;
use komga_core::model::{Book, BookWithMedia, KomgaUser, Media, MediaProfile, R2Progression, TypedBytes, UserRole};
use komga_db::Conn;
use komga_db::dao::{book, book_dto, media, read_progress, series_metadata};
use komga_media::image::ImageType;
use komga_media::mediacontainer::content_detector::media_type_to_extension;
use komga_service::book_lifecycle;
use std::collections::HashMap;

/// For images: any `Accept` header is fine, except for an invalid one.
pub const ALL: &[&str] = &["*/*"];
const PROGRESSION: &[&str] = &[MEDIATYPE_PROGRESSION_JSON_VALUE];
const PDF: &str = "application/pdf";
const FONT_EXTENSIONS: &[&str] = &["otf", "woff", "woff2", "eot", "ttf", "svg"];
const PAGE_SECURITY_POLICY: HeaderValue =
    HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; sandbox");
const RESOURCE_SECURITY_POLICY: HeaderValue = HeaderValue::from_static("script-src 'none'; object-src 'none';");

pub fn router() -> Router<AppState> {
    let (raw, resource) = (get(get_book_page_raw_by_number), get(get_book_epub_resource));
    let content = Router::new()
        .route("/api/v1/books/{bookId}/resource", resource.clone())
        .route("/api/v1/books/{bookId}/resource/", resource.clone())
        .route("/opds/v2/books/{bookId}/resource", resource.clone())
        .route("/opds/v2/books/{bookId}/resource/", resource.clone())
        .route("/api/v1/books/{bookId}/pages/{pageNumber}/raw", raw.clone())
        .route("/opds/v2/books/{bookId}/pages/{pageNumber}/raw", raw)
        .route("/api/v1/books/{bookId}/resource/{*resource}", resource.clone())
        .route("/opds/v2/books/{bookId}/resource/{*resource}", resource);
    let file = get(download_book_file);
    let files = Router::new()
        .route("/api/v1/books/{bookId}/file", file.clone())
        .route("/api/v1/books/{bookId}/file/{name}", file.clone())
        .route("/opds/v1.2/books/{bookId}/file/{name}", file.clone())
        .route("/opds/v2/books/{bookId}/file", file.clone())
        .route("/opds/v2/books/{bookId}/file/{name}", file);
    let progression = Router::new()
        .route("/api/v1/books/{bookId}/progression", get(get_book_progression))
        .route("/opds/v2/books/{bookId}/progression", get(get_book_progression));
    let update_progression = Router::new()
        .route("/api/v1/books/{bookId}/progression", put(update_book_progression))
        .route("/opds/v2/books/{bookId}/progression", put(update_book_progression));
    produces(ALL, content)
        .merge(produces(OCTET_STREAM, files))
        .merge(produces(PROGRESSION, progression))
        .merge(produces(JSON, update_progression))
}

/// Ports `getBookLastModified`, for [`check_not_modified`]. It is the time in the timezone of the server, but it is
/// sent as if it was UTC.
pub fn get_book_last_modified(media: &Media) -> DateTime<Utc> {
    let date = media.last_modified_date.and_utc();
    date.with_timezone(&Local).naive_local().and_utc()
}

/// The book with its media, or 404.
pub async fn find_book_with_media(c: &mut Conn, book_id: &str) -> Result<BookWithMedia, ApiError> {
    let book = find_book(c, book_id).await?;
    let media = media::find_by_id(c, book_id).await?;
    Ok(BookWithMedia { book, media })
}

/// The book, or 404.
pub async fn find_book(c: &mut Conn, book_id: &str) -> Result<Book, ApiError> {
    let book = book::find_by_id_or_null(c, book_id).await?;
    book.ok_or_else(|| StatusCode::NOT_FOUND.into())
}

pub async fn check_content_restriction(c: &mut Conn, user: &KomgaUser, book: &Book) -> Result<(), ApiError> {
    check_content_restriction_of_book(c, user, &book.library_id, &book.series_id).await
}

async fn find_book_dto(c: &mut Conn, principal: &KomgaPrincipal, book_id: &str) -> Result<BookDto, ApiError> {
    let book = book_dto::find_by_id_or_null(c, book_id, &principal.user.id).await?;
    book.ok_or_else(|| StatusCode::NOT_FOUND.into())
}

fn check_profile(book: &BookDto, profile: MediaProfile) -> Result<(), ApiError> {
    if book.media.media_profile() == profile.as_str() {
        return Ok(());
    }
    Err(incompatible_profile(&book.media.media_type))
}

fn incompatible_profile(media_type: &str) -> ApiError {
    ApiError::bad_request(format!(
        "Book media type '{media_type}' not compatible with requested profile"
    ))
}

/// The most appropriate manifest for the book.
pub async fn get_web_pub_manifest_internal(
    state: &AppState,
    principal: &KomgaPrincipal,
    book_id: &str,
    generator: &WebPubGenerator,
) -> Result<WPPublicationDto, ApiError> {
    let media = media::find_by_id_or_null(&mut state.db.read().await?, book_id).await?;
    match media.ok_or(StatusCode::NOT_FOUND)?.profile() {
        Some(MediaProfile::Divina) => get_web_pub_manifest_divina_internal(state, principal, book_id, generator).await,
        Some(MediaProfile::Pdf) => get_web_pub_manifest_pdf_internal(state, principal, book_id, generator).await,
        Some(MediaProfile::Epub) => get_web_pub_manifest_epub_internal(state, principal, book_id, generator).await,
        None => Err(ApiError::new(StatusCode::NOT_FOUND, "Book analysis failed")),
    }
}

pub async fn get_web_pub_manifest_epub_internal(
    state: &AppState,
    principal: &KomgaPrincipal,
    book_id: &str,
    generator: &WebPubGenerator,
) -> Result<WPPublicationDto, ApiError> {
    let mut c = state.db.read().await?;
    let book = find_book_dto(&mut c, principal, book_id).await?;
    check_profile(&book, MediaProfile::Epub)?;
    check_content_restriction_of_book(&mut c, &principal.user, &book.library_id, &book.series_id).await?;
    let media = media::find_by_id(&mut c, book_id).await?;
    let metadata = series_metadata::find_by_id(&mut c, &book.series_id).await?;
    Ok(generator.to_manifest_epub(&mut c, &book, &media, &metadata).await?)
}

pub async fn get_web_pub_manifest_pdf_internal(
    state: &AppState,
    principal: &KomgaPrincipal,
    book_id: &str,
    generator: &WebPubGenerator,
) -> Result<WPPublicationDto, ApiError> {
    let mut c = state.db.read().await?;
    let book = find_book_dto(&mut c, principal, book_id).await?;
    check_profile(&book, MediaProfile::Pdf)?;
    check_content_restriction_of_book(&mut c, &principal.user, &book.library_id, &book.series_id).await?;
    let media = media::find_by_id(&mut c, book_id).await?;
    let metadata = series_metadata::find_by_id(&mut c, &book.series_id).await?;
    Ok(generator.to_manifest_pdf(&book, &media, &metadata))
}

pub async fn get_web_pub_manifest_divina_internal(
    state: &AppState,
    principal: &KomgaPrincipal,
    book_id: &str,
    generator: &WebPubGenerator,
) -> Result<WPPublicationDto, ApiError> {
    let mut c = state.db.read().await?;
    let book = find_book_dto(&mut c, principal, book_id).await?;
    check_content_restriction_of_book(&mut c, &principal.user, &book.library_id, &book.series_id).await?;
    let media = media::find_by_id(&mut c, book_id).await?;
    let metadata = series_metadata::find_by_id(&mut c, &book.series_id).await?;
    Ok(generator.to_manifest_divina(&book, &media, &metadata)?)
}

/// What [`get_book_page_internal`] needs from the request.
pub struct PageRequest<'a> {
    pub method: &'a Method,
    pub headers: &'a HeaderMap,
    /// From the query: `jpeg`, `png`, or nothing.
    pub convert_to: Option<&'a str>,
    /// Whether a page of a PDF can be sent as a PDF, if the client prefers it.
    pub content_negotiation: bool,
}

/// Page numbers start at 1.
pub async fn get_book_page_internal(
    state: &AppState,
    principal: &KomgaPrincipal,
    book_id: &str,
    page_number: i32,
    request: PageRequest<'_>,
) -> Result<Response, ApiError> {
    let mut c = state.db.read().await?;
    let book = find_book_with_media(&mut c, book_id).await?;
    let last_modified = get_book_last_modified(&book.media);
    if check_not_modified(request.method, request.headers, last_modified) {
        return Ok(not_modified(last_modified));
    }
    check_content_restriction(&mut c, &principal.user, &book.book).await?;
    // reading the page can take long
    drop(c);
    if request.content_negotiation
        && book.media.profile() == Some(MediaProfile::Pdf)
        && prefers_pdf(accept(request.headers).unwrap_or_default())
    {
        return get_book_page_raw_internal(state, book, page_number).await;
    }
    let convert_format = match request.convert_to.map(str::to_lowercase).as_deref() {
        Some("jpeg") => Some(ImageType::Jpeg),
        Some("png") => Some(ImageType::Png),
        Some("") | None => None,
        Some(_) => {
            let format = request.convert_to.unwrap_or_default();
            return Err(ApiError::bad_request(format!("Invalid conversion format: {format}")));
        }
    };
    let name = book.book.name.clone();
    let page = book_lifecycle::get_book_page(&state.services, book, page_number, convert_format, None);
    let page = page.await.map_err(page_error)?;
    let extension = media_type_to_extension(&page.media_type).unwrap_or("jpeg");
    Ok(page_response(
        page,
        &format!("{name}-{page_number}{extension}"),
        last_modified,
    ))
}

/// `ranges` are sorted by preference.
fn prefers_pdf(mut ranges: Vec<MediaRange>) -> bool {
    if !ranges.iter().any(|range| range.is_compatible_with(PDF)) {
        return false;
    }
    ranges.retain(|range| range.is_compatible_with(PDF) || range.is_compatible_with("image/*"));
    ranges.first().is_some_and(|range| range.is_compatible_with(PDF))
}

/// The original doesn't expect these errors when it reads the image of a page.
pub fn page_error(error: Error) -> ApiError {
    match error {
        Error::MediaUnsupported { .. } | Error::EntryNotFound(_) => ApiError::internal(error),
        error => error.into(),
    }
}

fn page_response(page: TypedBytes, name: &str, last_modified: DateTime<Utc>) -> Response {
    let headers = [
        (header::CONTENT_DISPOSITION, content_disposition("inline", name)),
        (header::CONTENT_SECURITY_POLICY, PAGE_SECURITY_POLICY),
        (header::CONTENT_TYPE, media_type_or_default(Some(&page.media_type))),
    ];
    (headers, not_modified_headers(last_modified), page.bytes).into_response()
}

async fn get_book_page_raw_by_number(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path((book_id, page_number)): Path<(String, String)>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let page_number = path_int("pageNumber", &page_number)?;
    principal.require(UserRole::PageStreaming)?;
    let mut c = state.db.read().await?;
    let book = find_book_with_media(&mut c, &book_id).await?;
    let last_modified = get_book_last_modified(&book.media);
    if check_not_modified(&method, &headers, last_modified) {
        return Ok(not_modified(last_modified));
    }
    check_content_restriction(&mut c, &principal.user, &book.book).await?;
    drop(c);
    get_book_page_raw_internal(&state, book, page_number).await
}

/// The page as it is in the book, only for PDF. Page numbers start at 1.
pub async fn get_book_page_raw_internal(
    state: &AppState,
    book: BookWithMedia,
    page_number: i32,
) -> Result<Response, ApiError> {
    let (name, last_modified) = (book.book.name.clone(), get_book_last_modified(&book.media));
    let page = book_lifecycle::get_book_page_raw(&state.services, book, page_number).await?;
    let extension = media_type_to_extension(&page.media_type).unwrap_or_default();
    Ok(page_response(
        page,
        &format!("{name}-{page_number}{extension}"),
        last_modified,
    ))
}

/// Readers load fonts without the session, so these don't need a user.
async fn get_book_epub_resource(
    State(state): State<AppState>,
    principal: Option<KomgaPrincipal>,
    Path(mut path): Path<HashMap<String, String>>,
    method: Method,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let book_id = path.remove("bookId").unwrap_or_default();
    let resource = path.remove("resource").unwrap_or_default();
    let file_name = resource.rsplit('/').next().unwrap_or_default();
    let extension = file_name.rsplit_once('.').map_or("", |(_, extension)| extension);
    let is_font = FONT_EXTENSIONS.contains(&extension.to_lowercase().as_str());
    if !is_font && principal.is_none() {
        return Err(StatusCode::UNAUTHORIZED.into());
    }
    let mut c = state.db.read().await?;
    let book = find_book_with_media(&mut c, &book_id).await?;
    let last_modified = get_book_last_modified(&book.media);
    // anyone can open these, so the book can't choose what they are
    let is_anonymous = principal.is_none();
    let policy = match is_anonymous {
        true => PAGE_SECURITY_POLICY,
        false => RESOURCE_SECURITY_POLICY,
    };
    let policy = [(header::CONTENT_SECURITY_POLICY, policy)];
    if check_not_modified(&method, &headers, last_modified) {
        return Ok((policy, not_modified(last_modified)).into_response());
    }
    if book.media.profile() != Some(MediaProfile::Epub) {
        return Err(incompatible_profile(book.media.media_type.as_deref().unwrap_or("null")));
    }
    if let Some(principal) = principal.filter(|_| !is_font) {
        check_content_restriction(&mut c, &principal.user, &book.book).await?;
    }
    drop(c);
    let file = book.media.files.iter().find(|f| f.file_name == resource);
    let declared = file.ok_or(StatusCode::NOT_FOUND)?.media_type.as_deref();
    let media_type = media_type_or_default(match is_anonymous {
        true => media_type_of_file(file_name),
        false => declared,
    });
    let headers = [
        (header::CONTENT_DISPOSITION, content_disposition("inline", file_name)),
        (header::CONTENT_TYPE, media_type),
    ];
    let bytes = book_lifecycle::get_book_file(&state.services, book, resource).await?;
    Ok((policy, headers, not_modified_headers(last_modified), bytes).into_response())
}

/// The name at the end of the path is only for the client.
async fn download_book_file(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(path): Path<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    principal.require(UserRole::FileDownload)?;
    let book_id = path.first().map(|(_, id)| id.as_str()).unwrap_or_default();
    get_book_file_internal(&state, &principal, book_id).await
}

pub async fn get_book_file_internal(
    state: &AppState,
    principal: &KomgaPrincipal,
    book_id: &str,
) -> Result<Response, ApiError> {
    let mut c = state.db.read().await?;
    let book = find_book(&mut c, book_id).await?;
    check_content_restriction(&mut c, &principal.user, &book).await?;
    let media = media::find_by_id(&mut c, book_id).await?;
    drop(c);
    let path = book.path();
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    download(&path, &name, media.media_type.as_deref()).await
}

pub async fn get_book_progression(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
) -> Result<Response, ApiError> {
    let mut c = state.db.read().await?;
    let book = find_book(&mut c, &book_id).await?;
    check_content_restriction(&mut c, &principal.user, &book).await?;
    let progress = read_progress::find_by_book_id_and_user_id_or_null(&mut c, &book_id, &principal.user.id).await?;
    Ok(match progress {
        Some(progress) => {
            let headers = [(header::CONTENT_TYPE, MEDIATYPE_PROGRESSION_JSON_VALUE)];
            (headers, Json(R2Progression::from(progress))).into_response()
        }
        None => StatusCode::NO_CONTENT.into_response(),
    })
}

async fn update_book_progression(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
    JsonBody(progression): JsonBody<R2Progression>,
) -> Result<StatusCode, ApiError> {
    let mut c = state.db.read().await?;
    let book = find_book(&mut c, &book_id).await?;
    check_content_restriction(&mut c, &principal.user, &book).await?;
    drop(c);
    match book_lifecycle::mark_progression(&state.services, &book, &principal.user, progression).await {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(Error::IllegalState(message)) => Err(ApiError::new(StatusCode::CONFLICT, message)),
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ports `BookControllerPageTest.kt`, the tests of the server use real books.
    #[test]
    fn given_accept_header_when_getting_pdf_page_then_the_preferred_format_is_used() {
        for (header, expected) in [
            ("", false),
            ("application/pdf", true),
            ("application/pdf, image/*", true),
            ("image/*", false),
            ("image/avif", false),
            ("application/atom+xml", false),
            ("image/jpeg, application/pdf", false),
            ("application/pdf;q=0.5, image/jpeg", false),
            ("image/jpeg;q=0.5, application/pdf;q=0.8", true),
            ("text/html, application/pdf;q=0.8", true),
            ("*/*", true),
        ] {
            let headers = HeaderMap::from_iter([(header::ACCEPT, HeaderValue::from_static(header))]);
            assert_eq!(prefers_pdf(accept(&headers).unwrap()), expected, "{header}");
        }
    }
}
