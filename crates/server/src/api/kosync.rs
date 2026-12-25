//! Ports `KoreaderSyncController.kt`.
use super::common_book::check_content_restriction;
use crate::state::AppState;
use crate::web::error::{ApiError, body_without_length};
use crate::web::json::JsonBody;
use crate::web::negotiation::{negotiate, produces};
use crate::web::security::KomgaPrincipal;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use indexmap::IndexSet;
use komga_core::model::{Book, KomgaUser, MediaProfile, R2Progression};
use komga_db::{Conn, dao};
use komga_service::book_lifecycle;
use komga_service::koreader::{KoreaderProgress, convert_koreader_progress_to_r2};
use serde::{Deserialize, Serialize};
use serde_json::json;

const TYPES: &[&str] = &["application/json", "application/vnd.koreader.v1+json"];

pub fn router() -> Router<AppState> {
    let routes = Router::new()
        .route("/koreader/users/create", post(register_user))
        .route("/koreader/users/auth", get(authorize))
        .route("/koreader/syncs/progress/{book_hash}", get(get_progress))
        .route("/koreader/syncs/progress", put(update_progress));
    produces(TYPES, routes)
}

/// Ports `DocumentProgressDto.kt`.
#[derive(Debug, Serialize, Deserialize)]
struct DocumentProgressDto {
    /// The hash of the document, computed with the partial MD5 algorithm of KOReader.
    document: String,
    /// Between 0 and 1.
    percentage: f32,
    /// The page from 1 for PDF and CBZ, or a position in an EPUB like `/body/DocFragment[10]/body/div/p[1]/text().0`.
    progress: String,
    device: String,
    device_id: String,
}

fn json_response(headers: &HeaderMap, body: &impl Serialize) -> Result<Response, ApiError> {
    let content_type = negotiate(headers, TYPES).unwrap_or(TYPES[0]);
    let body = serde_json::to_string(body).map_err(ApiError::internal)?;
    Ok(([(header::CONTENT_TYPE, content_type)], body_without_length(body)).into_response())
}

async fn register_user() -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "User creation is disabled")
}

/// Ports `UserAuthenticationDto.kt`.
async fn authorize(headers: HeaderMap) -> Result<Response, ApiError> {
    json_response(&headers, &json!({"authorized": "OK"}))
}

/// Unlike the original, books which the user can't see are like the ones which don't exist.
async fn find_book(c: &mut Conn, user: &KomgaUser, hash: &str) -> Result<Book, ApiError> {
    let mut books = vec![];
    for book in dao::book::find_all_by_hash_koreader(c, hash).await? {
        match check_content_restriction(c, user, &book).await {
            Ok(()) => books.push(book),
            Err(e) if e.status() == StatusCode::FORBIDDEN => {}
            Err(e) => return Err(e),
        }
    }
    // those in the trash only count when there is no other, because the progress is kept when they are restored
    if books.iter().any(|b| b.deleted_date.is_none()) {
        books.retain(|b| b.deleted_date.is_none());
    }
    if books.len() > 1 {
        let count = books.len();
        tracing::debug!("No unique book found with KOReader hash: {hash}. Found {count} books with the same hash.");
        let message = "More than 1 book found with the same hash";
        return Err(ApiError::new(StatusCode::CONFLICT, message));
    }
    books.pop().ok_or_else(|| {
        tracing::debug!("No book found with KOReader hash: {hash}");
        ApiError::new(StatusCode::NOT_FOUND, "Book not found")
    })
}

async fn get_progress(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_hash): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let mut c = state.db.read().await?;
    let book = find_book(&mut c, &principal.user, &book_hash).await?;
    let media = dao::media::find_by_id(&mut c, &book.id).await?;
    let user_id = &principal.user.id;
    let read_progress = dao::read_progress::find_by_book_id_and_user_id_or_null(&mut c, &book.id, user_id).await?;
    // this is what the original sends, KOReader only looks for the fields
    let read_progress =
        read_progress.ok_or_else(|| ApiError::new(StatusCode::OK, "No progress found for this book"))?;

    let page = read_progress.page;
    // without the locator of comics, so their percentage always comes from the page
    let R2Progression { device, locator, .. } = read_progress.into();
    let total_progression = locator.locations.and_then(|l| l.total_progression);
    let percentage = total_progression.unwrap_or(page as f32 / media.page_count as f32);
    let progress = match media.profile() {
        Some(MediaProfile::Divina | MediaProfile::Pdf) => page.to_string(),
        Some(MediaProfile::Epub) => {
            let extension = dao::media::find_extension_by_id_or_null(&mut c, &book.id).await?;
            let extension = extension.ok_or_else(|| {
                let id = &book.id;
                tracing::error!("Epub extension not found for book {id}. Book should be re-analyzed.");
                ApiError::bad_request("Epub extension not found")
            })?;
            // the start of the resource. Its index starts at 1, and is 0 when it's not found
            let resources: IndexSet<&str> = extension.positions.iter().map(|p| p.href.as_str()).collect();
            let index = resources.get_index_of(locator.href.as_str()).map_or(0, |i| i + 1);
            format!("/body/DocFragment[{index}].0")
        }
        None => return Err(ApiError::new(StatusCode::NOT_FOUND, "Book has no media profile")),
    };
    let body = DocumentProgressDto {
        document: book_hash,
        percentage,
        progress,
        device: device.name,
        device_id: device.id,
    };
    json_response(&headers, &body)
}

async fn update_progress(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    JsonBody(dto): JsonBody<DocumentProgressDto>,
) -> Result<(), ApiError> {
    let mut c = state.db.read().await?;
    let book = find_book(&mut c, &principal.user, &dto.document).await?;
    let profile = dao::media::find_by_id(&mut c, &book.id).await?.profile();
    let extension = match profile {
        Some(MediaProfile::Epub) => dao::media::find_extension_by_id_or_null(&mut c, &book.id).await?,
        _ => None,
    };
    drop(c);
    let progress = KoreaderProgress {
        progress: &dto.progress,
        percentage: dto.percentage,
        device: &dto.device,
        device_id: &dto.device_id,
    };
    // the original doesn't handle these errors, even when the client is wrong
    let progression =
        convert_koreader_progress_to_r2(&progress, profile, extension.as_ref()).map_err(ApiError::internal)?;
    let progression = progression.ok_or(StatusCode::BAD_REQUEST)?;
    book_lifecycle::mark_progression(&state.services, &book, &principal.user, progression)
        .await
        .map_err(ApiError::internal)
}
