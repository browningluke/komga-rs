use super::{Book, now};
use crate::{named_enum, tsid, url};
use chrono::NaiveDateTime;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub id: String,
    pub name: String,
    pub url: String,
    /// In the timezone of the server.
    pub file_last_modified: NaiveDateTime,
    pub library_id: String,
    pub book_count: i32,
    pub deleted_date: Option<NaiveDateTime>,
    pub oneshot: bool,
    pub created_date: NaiveDateTime,
    pub last_modified_date: NaiveDateTime,
}

impl Series {
    pub fn new(name: impl Into<String>, url: impl Into<String>, file_last_modified: NaiveDateTime) -> Self {
        let now = now();
        Series {
            id: tsid::new_id(),
            name: name.into(),
            url: url.into(),
            file_last_modified,
            library_id: String::new(),
            book_count: 0,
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

named_enum!(SidecarType { Artwork = "ARTWORK", Metadata = "METADATA" });
named_enum!(SidecarSource { Series = "SERIES", Book = "BOOK" });

#[derive(Clone, Debug, PartialEq)]
pub struct Sidecar {
    pub url: String,
    pub parent_url: String,
    pub last_modified_time: NaiveDateTime,
    pub kind: SidecarType,
    pub source: SidecarSource,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SidecarStored {
    pub url: String,
    pub parent_url: String,
    pub last_modified_time: NaiveDateTime,
    pub library_id: String,
}

#[derive(Clone, Debug, Default)]
pub struct ScanResult {
    pub series: Vec<(Series, Vec<Book>)>,
    pub sidecars: Vec<Sidecar>,
    /// Addresses of files and directories which could not be read, without a slash at the end.
    pub unreadable: Vec<String>,
}
