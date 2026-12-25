//! Ports `LoginController.kt`.
use crate::state::AppState;
use crate::web::authentication::CurrentSession;
use crate::web::cookies;
use crate::web::negotiation::{JSON, produces};
use crate::web::request::RequestInfo;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Router};
use komga_service::session_repository::SessionRepository;

pub fn router() -> Router<AppState> {
    let route = get(convert_header_session_to_cookie);
    produces(JSON, Router::new().route("/api/v1/login/set-cookie", route))
}

/// Returns the session as a cookie, even if it was sent in the header `X-Auth-Token`.
async fn convert_header_session_to_cookie(
    State(state): State<AppState>,
    info: RequestInfo,
    session: Option<Extension<CurrentSession>>,
) -> Response {
    // API keys have no session: the original creates one without a user, which is as useless as an unknown one
    let id = session.map_or_else(SessionRepository::new_id, |Extension(session)| session.0);
    let cookie = cookies::session(&state.config.server.session_cookie, &info, Some(&id));
    (StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response()
}
