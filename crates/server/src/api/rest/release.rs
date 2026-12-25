//! Ports `ReleaseController.kt`.
use crate::state::AppState;
use crate::web::cache::ExpiringCache;
use crate::web::error::ApiError;
use crate::web::json::zoned_date_time;
use crate::web::negotiation::{JSON, produces};
use crate::web::security::KomgaPrincipal;
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use komga_core::model::UserRole;
use serde::{Deserialize, Serialize};

const GITHUB_API: &str = "https://api.github.com/repos/gotson/komga/releases?per_page=20";

static CACHE: ExpiringCache<Vec<GithubRelease>> = ExpiringCache::new();

pub fn router() -> Router<AppState> {
    produces(JSON, Router::new().route("/api/v1/releases", get(get_releases)))
}

async fn get_releases(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
) -> Result<Json<Vec<ReleaseDto>>, ApiError> {
    principal.require(UserRole::Admin)?;
    let releases = CACHE.get(|| fetch_github_releases(&state.http, GITHUB_API)).await?;
    let to_dto = |(index, release): (usize, &GithubRelease)| ReleaseDto {
        version: release.tag_name.clone(),
        release_date: release.published_at,
        url: release.html_url.clone(),
        latest: index == 0,
        pre_release: release.prerelease,
        description: release.body.clone(),
    };
    Ok(Json(releases.iter().enumerate().map(to_dto).collect()))
}

async fn fetch_github_releases(http: &reqwest::Client, url: &str) -> Result<Vec<GithubRelease>, ApiError> {
    let response = http.get(url).send().await.and_then(|r| r.error_for_status());
    let releases = response.map_err(ApiError::internal)?.json().await;
    releases.map_err(ApiError::internal)
}

/// Ports `GithubReleaseDto.kt`.
#[derive(Debug, Deserialize)]
struct GithubRelease {
    html_url: String,
    tag_name: String,
    published_at: DateTime<Utc>,
    body: String,
    prerelease: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseDto {
    version: String,
    #[serde(serialize_with = "zoned_date_time::serialize")]
    release_date: DateTime<Utc>,
    url: String,
    latest: bool,
    pre_release: bool,
    description: String,
}
