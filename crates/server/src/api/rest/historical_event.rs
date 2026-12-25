//! Ports `HistoricalEventController.kt` and `HistoricalEventDto.kt`.
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::json::{PageJson, local_date_time};
use crate::web::negotiation::{JSON, produces};
use crate::web::params::Params;
use crate::web::security::KomgaPrincipal;
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use chrono::NaiveDateTime;
use indexmap::IndexMap;
use komga_core::model::{HistoricalEvent, UserRole};
use komga_core::page::SortOrder;
use komga_db::dao::historical_event;
use serde::Serialize;

pub fn router() -> Router<AppState> {
    produces(JSON, Router::new().route("/api/v1/history", get(get_historical_events)))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HistoricalEventDto {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(serialize_with = "local_date_time::serialize")]
    timestamp: NaiveDateTime,
    book_id: Option<String>,
    series_id: Option<String>,
    properties: IndexMap<String, String>,
}

impl From<HistoricalEvent> for HistoricalEventDto {
    fn from(e: HistoricalEvent) -> Self {
        HistoricalEventDto {
            id: e.id,
            kind: e.kind,
            timestamp: e.timestamp,
            book_id: e.book_id,
            series_id: e.series_id,
            properties: e.properties,
        }
    }
}

/// The most recent ones first by default.
async fn get_historical_events(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> Result<Json<PageJson<HistoricalEventDto>>, ApiError> {
    principal.require(UserRole::Admin)?;
    let mut pageable = params.pageable();
    if pageable.sort.is_empty() {
        pageable.sort.push(SortOrder {
            property: "timestamp".into(),
            ascending: false,
        });
    }
    let page = historical_event::find_all(&mut state.db.read().await?, &pageable).await?;
    Ok(Json(PageJson(page.map(HistoricalEventDto::from))))
}
