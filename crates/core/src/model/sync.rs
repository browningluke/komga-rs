use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq)]
pub struct SyncPoint {
    pub id: String,
    pub user_id: String,
    pub api_key_id: Option<String>,
    pub created_date: NaiveDateTime,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SyncPointBook {
    pub sync_point_id: String,
    pub book_id: String,
    pub created_date: NaiveDateTime,
    pub last_modified_date: NaiveDateTime,
    pub file_last_modified: NaiveDateTime,
    pub file_size: i64,
    pub file_hash: String,
    pub metadata_last_modified_date: NaiveDateTime,
    pub thumbnail_id: Option<String>,
    pub synced: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SyncPointReadList {
    pub sync_point_id: String,
    pub read_list_id: String,
    pub read_list_name: String,
    pub created_date: NaiveDateTime,
    pub last_modified_date: NaiveDateTime,
    pub synced: bool,
}

pub const SYNC_POINT_ON_DECK_ID: &str = "KOMGA-ONDECK";

#[derive(Clone, Debug, PartialEq)]
pub struct SyncPointReadListBook {
    pub sync_point_id: String,
    pub read_list_id: String,
    pub book_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KomgaSyncToken {
    #[serde(default = "version")]
    pub version: i32,
    #[serde(default)]
    pub raw_kobo_sync_token: String,
    /// Only while a sync is ongoing.
    pub ongoing_sync_point_id: Option<String>,
    pub last_successful_sync_point_id: Option<String>,
}

fn version() -> i32 {
    1
}

impl Default for KomgaSyncToken {
    fn default() -> Self {
        KomgaSyncToken {
            version: version(),
            raw_kobo_sync_token: String::new(),
            ongoing_sync_point_id: None,
            last_successful_sync_point_id: None,
        }
    }
}
