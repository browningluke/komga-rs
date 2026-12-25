//! Ports `OpdsCommonController.kt`.
use crate::api::content_restriction_checker::check_content_restriction_book;
use crate::api::rest::book::jpeg_response;
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::negotiation::{JPEG, produces};
use crate::web::security::KomgaPrincipal;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::get;
use komga_media::image::ImageType;
use komga_media::image::analyzer::get_dimension;
use komga_media::image::converter::convert_image;
use komga_service::book_lifecycle;

pub fn router() -> Router<AppState> {
    let thumbnail = get(get_book_thumbnail);
    let routes = Router::new()
        .route("/opds/v1.2/books/{bookId}/thumbnail", thumbnail.clone())
        .route("/opds/v2/books/{bookId}/thumbnail", thumbnail);
    produces(JPEG, routes)
}

/// The poster in its original size.
async fn get_book_thumbnail(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(book_id): Path<String>,
) -> Result<Response, ApiError> {
    check_content_restriction_book(&mut state.db.read().await?, &principal.user, &book_id).await?;
    let poster = book_lifecycle::get_thumbnail_bytes_original(&state.services, &book_id).await?;
    let poster = poster.ok_or(StatusCode::NOT_FOUND)?;
    if poster.media_type == ImageType::Jpeg.media_type() {
        return jpeg_response(Some(poster.bytes));
    }
    // the decoded image and the new file, which can be as big
    let pixels =
        get_dimension(&poster.bytes).map(|d| u64::from(d.width.unsigned_abs()) * u64::from(d.height.unsigned_abs()));
    let cost = pixels.unwrap_or_default().saturating_mul(8);
    let convert = move |_: &_| convert_image(&poster.bytes, ImageType::Jpeg);
    let jpeg = state.services.memory_budget.run(cost, convert).await;
    jpeg_response(Some(jpeg.map_err(ApiError::internal)?))
}
