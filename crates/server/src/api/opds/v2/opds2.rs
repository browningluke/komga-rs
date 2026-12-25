//! Ports `Opds2Controller.kt`. Only the authentication document for now.
use crate::api::dto::MEDIATYPE_OPDS_AUTHENTICATION_JSON_VALUE;
use crate::api::opds::opds_generator::generate_opds_auth_document;
use crate::state::AppState;
use crate::web::negotiation::produces;
use crate::web::request::RequestInfo;
use axum::Router;
use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::get;

pub fn router() -> Router<AppState> {
    let route = get(get_authentication);
    produces(
        &[MEDIATYPE_OPDS_AUTHENTICATION_JSON_VALUE],
        Router::new().route("/opds/v2/auth", route),
    )
}

async fn get_authentication(info: RequestInfo) -> impl IntoResponse {
    let headers = [(header::CONTENT_TYPE, MEDIATYPE_OPDS_AUTHENTICATION_JSON_VALUE)];
    (headers, generate_opds_auth_document(&info).to_string())
}
