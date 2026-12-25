//! Ports `ClaimController.kt`.
use super::dto::UserDto;
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::negotiation::{JSON, produces};
use crate::web::validation::Violations;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use komga_core::model::{KomgaUser, UserRole};
use serde::Serialize;
use tokio::sync::Mutex;

/// Only one request can create the first user.
static CLAIM_LOCK: Mutex<()> = Mutex::const_new(());

pub fn router() -> Router<AppState> {
    let route = get(get_claim_status).post(claim_server);
    produces(JSON, Router::new().route("/api/v1/claim", route))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ClaimStatus {
    is_claimed: bool,
}

async fn get_claim_status(State(state): State<AppState>) -> Result<Json<ClaimStatus>, ApiError> {
    let is_claimed = state.user_lifecycle.count_users().await? > 0;
    Ok(Json(ClaimStatus { is_claimed }))
}

async fn claim_server(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<UserDto>, ApiError> {
    let header = |name: &str| {
        let value = headers
            .get(name)
            .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned());
        value.ok_or_else(|| ApiError::bad_request(format!("Required header '{name}' is not present.")))
    };
    let (email, password) = (header("X-Komga-Email")?, header("X-Komga-Password")?);
    let mut violations = Violations::default();
    violations.email("claimServer.email", &email);
    violations.not_blank("claimServer.password", &password);
    violations.into_result()?;

    let _guard = CLAIM_LOCK.lock().await;
    if state.user_lifecycle.count_users().await? > 0 {
        let message = "This server has already been claimed";
        return Err(ApiError::new(StatusCode::BAD_REQUEST, message));
    }
    let user = KomgaUser {
        roles: UserRole::ALL.iter().copied().collect(),
        ..KomgaUser::new(email, password)
    };
    let user = state.user_lifecycle.create_user(user).await?;
    Ok(Json(UserDto::from(&user)))
}
