//! Ports `OAuth2Controller.kt`.
use crate::state::AppState;
use crate::web::negotiation::{JSON, produces};
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;

pub fn router() -> Router<AppState> {
    produces(
        JSON,
        Router::new().route("/api/v1/oauth2/providers", get(get_oauth2_providers)),
    )
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OAuth2ClientDto {
    name: String,
    registration_id: String,
}

async fn get_oauth2_providers(State(state): State<AppState>) -> Json<Vec<OAuth2ClientDto>> {
    let providers = state.oauth2.iter().map(|registration| OAuth2ClientDto {
        name: registration.client_name.clone(),
        registration_id: registration.registration_id.clone(),
    });
    Json(providers.collect())
}
