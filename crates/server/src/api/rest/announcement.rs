//! Ports `AnnouncementController.kt`.
//!
//! The routes are not registered yet: they need the announcements read by the user, from the database, and
//! `principal.require(UserRole::Admin)?` like in [`super::release`].
use crate::state::AppState;
use crate::web::cache::ExpiringCache;
use crate::web::error::ApiError;
use crate::web::json::zoned_date_time;
use axum::Router;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const WEBSITE: &str = "https://komga.org/blog/feed.json";

static CACHE: ExpiringCache<JsonFeedDto> = ExpiringCache::new();

pub fn router() -> Router<AppState> {
    Router::new()
}

/// All announcements, without `_komga`.
pub async fn announcements(state: &AppState) -> Result<Arc<JsonFeedDto>, ApiError> {
    CACHE.get(|| fetch_website_announcements(&state.http, WEBSITE)).await
}

async fn fetch_website_announcements(http: &reqwest::Client, url: &str) -> Result<JsonFeedDto, ApiError> {
    let response = http.get(url).send().await.and_then(|r| r.error_for_status());
    let feed = response.map_err(ApiError::internal)?.json().await;
    feed.map_err(ApiError::internal)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JsonFeedDto {
    pub version: String,
    pub title: String,
    pub home_page_url: Option<String>,
    pub description: Option<String>,
    #[serde(default)]
    pub items: Vec<ItemDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ItemDto {
    pub id: String,
    pub url: Option<String>,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub content_html: Option<String>,
    #[serde(serialize_with = "zoned_date_time::option::serialize")]
    pub date_modified: Option<DateTime<Utc>>,
    pub author: Option<ItemAuthorDto>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(rename = "_komga")]
    pub komga_extension: Option<KomgaExtensionDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ItemAuthorDto {
    pub name: Option<String>,
    pub url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct KomgaExtensionDto {
    pub read: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_is_the_same_as_the_original() {
        let feed = r#"{"version":"1","title":"Announcements","home_page_url":"https://komga.org/blog","description":null,"items":[{"id":"a","url":"b","title":"c","summary":"d","content_html":"<p>","date_modified":"2023-12-15T00:00:00Z","author":{"name":"gotson","url":null},"tags":["upgrade"],"_komga":null}]}"#;
        let parsed: JsonFeedDto = serde_json::from_str(feed).unwrap();
        assert_eq!(serde_json::to_string(&parsed).unwrap(), feed);
        let unknown = r#"{"version":"1","title":"a","icon":"x"}"#;
        assert!(serde_json::from_str::<JsonFeedDto>(unknown).unwrap().items.is_empty());
    }
}
