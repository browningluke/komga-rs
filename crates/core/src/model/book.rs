use super::{Media, now};
use crate::{named_enum, tsid, url};
use chrono::NaiveDateTime;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct Book {
    pub id: String,
    pub name: String,
    pub url: String,
    /// In the timezone of the server.
    pub file_last_modified: NaiveDateTime,
    pub file_size: i64,
    pub file_hash: String,
    pub file_hash_koreader: String,
    pub number: i32,
    pub series_id: String,
    pub library_id: String,
    pub deleted_date: Option<NaiveDateTime>,
    pub oneshot: bool,
    pub created_date: NaiveDateTime,
    pub last_modified_date: NaiveDateTime,
}

impl Book {
    pub fn new(name: impl Into<String>, url: impl Into<String>, file_last_modified: NaiveDateTime) -> Self {
        let now = now();
        Book {
            id: tsid::new_id(),
            name: name.into(),
            url: url.into(),
            file_last_modified,
            file_size: 0,
            file_hash: String::new(),
            file_hash_koreader: String::new(),
            number: 0,
            series_id: String::new(),
            library_id: String::new(),
            deleted_date: None,
            oneshot: false,
            created_date: now,
            last_modified_date: now,
        }
    }

    pub fn path(&self) -> PathBuf {
        url::url_to_path(&self.url).unwrap_or_default()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct BookWithMedia {
    pub book: Book,
    pub media: Media,
}

named_enum!(BookAction { RefreshMetadata = "REFRESH_METADATA", GenerateThumbnail = "GENERATE_THUMBNAIL" });
named_enum!(CopyMode { Move = "MOVE", Copy = "COPY", Hardlink = "HARDLINK" });

#[derive(Clone, Debug, PartialEq)]
pub struct TransientBook {
    pub book: Book,
    pub media: Media,
    pub number: Option<f32>,
    pub series_id: Option<String>,
}

/// Size of a book once converted to another profile.
#[derive(Clone, Debug, PartialEq)]
pub struct BookProjection {
    pub book_id: String,
    pub profile: String,
    pub file_size: i64,
    pub created_date: NaiveDateTime,
    pub last_modified_date: NaiveDateTime,
}

pub const KEPUB_DEFAULT: &str = "kepub_default";
