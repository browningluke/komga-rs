use super::{Book, BookPageNumbered, Series, local_now};
use crate::tsid;
use chrono::NaiveDateTime;
use indexmap::IndexMap;
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct HistoricalEvent {
    pub id: String,
    pub kind: String,
    pub book_id: Option<String>,
    pub series_id: Option<String>,
    pub properties: IndexMap<String, String>,
    /// In the timezone of the server.
    pub timestamp: NaiveDateTime,
}

fn text(path: impl AsRef<Path>) -> String {
    path.as_ref().to_string_lossy().into_owned()
}

impl HistoricalEvent {
    fn new(kind: &str, book_id: Option<&str>, series_id: &str, properties: &[(&str, String)]) -> Self {
        HistoricalEvent {
            id: tsid::new_id(),
            kind: kind.to_string(),
            book_id: book_id.map(str::to_string),
            series_id: Some(series_id.to_string()),
            properties: properties.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
            timestamp: local_now(),
        }
    }

    pub fn book_file_deleted(book: &Book, reason: &str) -> Self {
        let properties = [("reason", reason.to_string()), ("name", text(book.path()))];
        Self::new("BookFileDeleted", Some(&book.id), &book.series_id, &properties)
    }

    pub fn series_folder_deleted(series_id: &str, series_path: &Path, reason: &str) -> Self {
        let properties = [("reason", reason.to_string()), ("name", text(series_path))];
        Self::new("SeriesFolderDeleted", None, series_id, &properties)
    }

    pub fn book_converted(book: &Book, previous: &Book) -> Self {
        let properties = [("name", text(book.path())), ("former file", text(previous.path()))];
        Self::new("BookConverted", Some(&book.id), &book.series_id, &properties)
    }

    pub fn book_imported(book: &Book, series: &Series, source: &Path, upgrade: bool) -> Self {
        let upgrade = if upgrade { "Yes" } else { "No" };
        let properties = [
            ("name", text(book.path())),
            ("source", text(source)),
            ("upgrade", upgrade.to_string()),
        ];
        Self::new("BookImported", Some(&book.id), &series.id, &properties)
    }

    pub fn duplicate_page_deleted(book: &Book, page: &BookPageNumbered) -> Self {
        let size = page.page.file_size.map_or("null".to_string(), |s| s.to_string());
        let properties = [
            ("name", text(book.path())),
            ("page number", page.page_number.to_string()),
            ("page file name", page.page.file_name.clone()),
            ("page file hash", page.page.file_hash.clone()),
            ("page file size", size),
            ("page media type", page.page.media_type.clone()),
        ];
        Self::new("DuplicatePageDeleted", Some(&book.id), &book.series_id, &properties)
    }
}
