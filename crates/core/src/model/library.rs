use super::now;
use crate::{named_enum, tsid, url};
use chrono::NaiveDateTime;
use std::path::PathBuf;

named_enum!(SeriesCover {
    First = "FIRST",
    FirstUnreadOrFirst = "FIRST_UNREAD_OR_FIRST",
    FirstUnreadOrLast = "FIRST_UNREAD_OR_LAST",
    Last = "LAST",
});

named_enum!(ScanInterval {
    Disabled = "DISABLED",
    Hourly = "HOURLY",
    Every6h = "EVERY_6H",
    Every12h = "EVERY_12H",
    Daily = "DAILY",
    Weekly = "WEEKLY",
});

#[derive(Clone, Debug, PartialEq)]
pub struct Library {
    pub id: String,
    pub name: String,
    /// URL of the root directory.
    pub root: String,
    pub import_comicinfo_book: bool,
    pub import_comicinfo_series: bool,
    pub import_comicinfo_collection: bool,
    pub import_comicinfo_readlist: bool,
    pub import_comicinfo_series_append_volume: bool,
    pub import_epub_book: bool,
    pub import_epub_series: bool,
    pub import_mylar_series: bool,
    pub import_local_artwork: bool,
    pub import_barcode_isbn: bool,
    pub scan_force_modified_time: bool,
    pub scan_on_startup: bool,
    pub scan_interval: ScanInterval,
    pub scan_cbx: bool,
    pub scan_pdf: bool,
    pub scan_epub: bool,
    pub scan_directory_exclusions: Vec<String>,
    pub repair_extensions: bool,
    pub convert_to_cbz: bool,
    pub empty_trash_after_scan: bool,
    pub series_cover: SeriesCover,
    pub hash_files: bool,
    pub hash_pages: bool,
    pub hash_koreader: bool,
    pub analyze_dimensions: bool,
    pub oneshots_directory: Option<String>,
    pub unavailable_date: Option<NaiveDateTime>,
    pub created_date: NaiveDateTime,
    pub last_modified_date: NaiveDateTime,
}

impl Library {
    pub fn new(name: impl Into<String>, root: impl Into<String>) -> Self {
        let now = now();
        Library {
            id: tsid::new_id(),
            name: name.into(),
            root: root.into(),
            import_comicinfo_book: true,
            import_comicinfo_series: true,
            import_comicinfo_collection: true,
            import_comicinfo_readlist: true,
            import_comicinfo_series_append_volume: true,
            import_epub_book: true,
            import_epub_series: true,
            import_mylar_series: true,
            import_local_artwork: true,
            import_barcode_isbn: true,
            scan_force_modified_time: false,
            scan_on_startup: false,
            scan_interval: ScanInterval::Every6h,
            scan_cbx: true,
            scan_pdf: true,
            scan_epub: true,
            scan_directory_exclusions: vec![],
            repair_extensions: false,
            convert_to_cbz: false,
            empty_trash_after_scan: false,
            series_cover: SeriesCover::First,
            hash_files: true,
            hash_pages: false,
            hash_koreader: false,
            analyze_dimensions: true,
            oneshots_directory: None,
            unavailable_date: None,
            created_date: now,
            last_modified_date: now,
        }
    }

    pub fn path(&self) -> PathBuf {
        url::url_to_path(&self.root).unwrap_or_default()
    }
}
