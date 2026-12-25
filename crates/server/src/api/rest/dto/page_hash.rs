//! Ports `PageHashCreationDto.kt`, `PageHashKnownDto.kt`, `PageHashUnknownDto.kt`, and `PageHashMatchDto.kt`.
use crate::web::json::local_date_time;
use crate::web::validation::{Validate, Violations};
use chrono::NaiveDateTime;
use komga_core::model::{PageHashAction, PageHashKnown, PageHashMatch, PageHashUnknown};
use komga_core::url::url_to_file_path;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct PageHashCreationDto {
    pub hash: String,
    pub size: Option<i64>,
    pub action: PageHashAction,
}

impl Validate for PageHashCreationDto {
    fn validate(&self, violations: &mut Violations) {
        violations.not_blank("hash", &self.hash);
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageHashKnownDto {
    pub hash: String,
    pub size: Option<i64>,
    pub action: PageHashAction,
    pub delete_count: i32,
    pub match_count: i32,
    #[serde(serialize_with = "local_date_time::serialize")]
    pub created: NaiveDateTime,
    #[serde(serialize_with = "local_date_time::serialize")]
    pub last_modified: NaiveDateTime,
}

impl From<PageHashKnown> for PageHashKnownDto {
    fn from(h: PageHashKnown) -> Self {
        PageHashKnownDto {
            hash: h.hash,
            size: h.size,
            action: h.action,
            delete_count: h.delete_count,
            match_count: h.match_count,
            created: h.created_date,
            last_modified: h.last_modified_date,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageHashUnknownDto {
    pub hash: String,
    pub size: Option<i64>,
    pub match_count: i32,
}

impl From<PageHashUnknown> for PageHashUnknownDto {
    fn from(h: PageHashUnknown) -> Self {
        PageHashUnknownDto {
            hash: h.hash,
            size: h.size,
            match_count: h.match_count,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageHashMatchDto {
    pub book_id: String,
    pub url: String,
    pub page_number: i32,
    pub file_name: String,
    pub file_size: i64,
    pub media_type: String,
}

impl From<PageHashMatch> for PageHashMatchDto {
    fn from(m: PageHashMatch) -> Self {
        PageHashMatchDto {
            book_id: m.book_id,
            url: url_to_file_path(&m.url),
            page_number: m.page_number,
            file_name: m.file_name,
            file_size: m.file_size,
            media_type: m.media_type,
        }
    }
}
