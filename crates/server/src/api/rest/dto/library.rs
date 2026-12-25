//! Ports `LibraryDto.kt`, `LibraryCreationDto.kt`, and `LibraryUpdateDto.kt`. The enums of `ScanIntervalDto.kt` and
//! `SeriesCoverDto.kt` are the ones of the entity.
use super::metadata::{set, set_or_clear};
use crate::api::rest::file_system::normalize;
use crate::web::error::ApiError;
use crate::web::json::{HashSetOrder, Patch};
use crate::web::validation::{Validate, Violations};
use komga_core::model::{Library, ScanInterval, SeriesCover};
use komga_core::url::{path_to_url, url_to_file_path};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Ports `filePathToUrl`. Looks at the disk, because the URL of a directory ends with a slash.
pub fn file_path_to_url(path: &str) -> Result<String, ApiError> {
    if path.contains('\0') {
        return Err(ApiError::internal("Nul character not allowed"));
    }
    let path = match path.starts_with('/') {
        true => normalize(path),
        false => {
            let current = std::env::current_dir().map_err(ApiError::internal)?;
            normalize(&format!("{}/{path}", current.to_string_lossy()))
        }
    };
    let path = Path::new(&path);
    Ok(path_to_url(path, path.is_dir()))
}

fn not_blank(text: Option<String>) -> Option<String> {
    text.filter(|t| !t.trim().is_empty())
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryDto {
    pub id: String,
    pub name: String,
    pub root: String,
    pub import_comic_info_book: bool,
    pub import_comic_info_series: bool,
    pub import_comic_info_collection: bool,
    pub import_comic_info_read_list: bool,
    pub import_comic_info_series_append_volume: bool,
    pub import_epub_book: bool,
    pub import_epub_series: bool,
    pub import_mylar_series: bool,
    pub import_local_artwork: bool,
    pub import_barcode_isbn: bool,
    pub scan_force_modified_time: bool,
    pub scan_interval: ScanInterval,
    pub scan_on_startup: bool,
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
    pub unavailable: bool,
}

impl LibraryDto {
    /// Only administrators can see the root.
    pub fn new(library: Library, include_root: bool) -> Self {
        LibraryDto {
            id: library.id,
            name: library.name,
            root: match include_root {
                true => url_to_file_path(&library.root),
                false => String::new(),
            },
            import_comic_info_book: library.import_comicinfo_book,
            import_comic_info_series: library.import_comicinfo_series,
            import_comic_info_collection: library.import_comicinfo_collection,
            import_comic_info_read_list: library.import_comicinfo_readlist,
            import_comic_info_series_append_volume: library.import_comicinfo_series_append_volume,
            import_epub_book: library.import_epub_book,
            import_epub_series: library.import_epub_series,
            import_mylar_series: library.import_mylar_series,
            import_local_artwork: library.import_local_artwork,
            import_barcode_isbn: library.import_barcode_isbn,
            scan_force_modified_time: library.scan_force_modified_time,
            scan_interval: library.scan_interval,
            scan_on_startup: library.scan_on_startup,
            scan_cbx: library.scan_cbx,
            scan_pdf: library.scan_pdf,
            scan_epub: library.scan_epub,
            scan_directory_exclusions: library.scan_directory_exclusions,
            repair_extensions: library.repair_extensions,
            convert_to_cbz: library.convert_to_cbz,
            empty_trash_after_scan: library.empty_trash_after_scan,
            series_cover: library.series_cover,
            hash_files: library.hash_files,
            hash_pages: library.hash_pages,
            hash_koreader: library.hash_koreader,
            analyze_dimensions: library.analyze_dimensions,
            oneshots_directory: library.oneshots_directory,
            unavailable: library.unavailable_date.is_some(),
        }
    }
}

fn yes() -> bool {
    true
}

fn scan_interval() -> ScanInterval {
    ScanInterval::Every6h
}

fn series_cover() -> SeriesCover {
    SeriesCover::First
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryCreationDto {
    pub name: String,
    pub root: String,
    #[serde(default = "yes")]
    pub import_comic_info_book: bool,
    #[serde(default = "yes")]
    pub import_comic_info_series: bool,
    #[serde(default = "yes")]
    pub import_comic_info_collection: bool,
    #[serde(default = "yes")]
    pub import_comic_info_read_list: bool,
    #[serde(default = "yes")]
    pub import_comic_info_series_append_volume: bool,
    #[serde(default = "yes")]
    pub import_epub_book: bool,
    #[serde(default = "yes")]
    pub import_epub_series: bool,
    #[serde(default = "yes")]
    pub import_mylar_series: bool,
    #[serde(default = "yes")]
    pub import_local_artwork: bool,
    #[serde(default = "yes")]
    pub import_barcode_isbn: bool,
    #[serde(default)]
    pub scan_force_modified_time: bool,
    #[serde(default = "scan_interval")]
    pub scan_interval: ScanInterval,
    #[serde(default)]
    pub scan_on_startup: bool,
    #[serde(default = "yes")]
    pub scan_cbx: bool,
    #[serde(default = "yes")]
    pub scan_pdf: bool,
    #[serde(default = "yes")]
    pub scan_epub: bool,
    #[serde(default)]
    pub scan_directory_exclusions: HashSetOrder,
    #[serde(default)]
    pub repair_extensions: bool,
    #[serde(default)]
    pub convert_to_cbz: bool,
    #[serde(default)]
    pub empty_trash_after_scan: bool,
    #[serde(default = "series_cover")]
    pub series_cover: SeriesCover,
    #[serde(default = "yes")]
    pub hash_files: bool,
    #[serde(default)]
    pub hash_pages: bool,
    #[serde(default)]
    pub hash_koreader: bool,
    #[serde(default = "yes")]
    pub analyze_dimensions: bool,
    pub oneshots_directory: Option<String>,
}

impl Validate for LibraryCreationDto {
    fn validate(&self, violations: &mut Violations) {
        violations.not_blank("name", &self.name);
        violations.not_blank("root", &self.root);
    }
}

impl LibraryCreationDto {
    pub fn into_domain(self) -> Result<Library, ApiError> {
        Ok(Library {
            import_comicinfo_book: self.import_comic_info_book,
            import_comicinfo_series: self.import_comic_info_series,
            import_comicinfo_collection: self.import_comic_info_collection,
            import_comicinfo_readlist: self.import_comic_info_read_list,
            import_comicinfo_series_append_volume: self.import_comic_info_series_append_volume,
            import_epub_book: self.import_epub_book,
            import_epub_series: self.import_epub_series,
            import_mylar_series: self.import_mylar_series,
            import_local_artwork: self.import_local_artwork,
            import_barcode_isbn: self.import_barcode_isbn,
            scan_force_modified_time: self.scan_force_modified_time,
            scan_interval: self.scan_interval,
            scan_on_startup: self.scan_on_startup,
            scan_cbx: self.scan_cbx,
            scan_pdf: self.scan_pdf,
            scan_epub: self.scan_epub,
            scan_directory_exclusions: self.scan_directory_exclusions.0.into_iter().collect(),
            repair_extensions: self.repair_extensions,
            convert_to_cbz: self.convert_to_cbz,
            empty_trash_after_scan: self.empty_trash_after_scan,
            series_cover: self.series_cover,
            hash_files: self.hash_files,
            hash_pages: self.hash_pages,
            hash_koreader: self.hash_koreader,
            analyze_dimensions: self.analyze_dimensions,
            oneshots_directory: not_blank(self.oneshots_directory),
            ..Library::new(self.name, file_path_to_url(&self.root)?)
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LibraryUpdateDto {
    pub name: Option<String>,
    pub root: Option<String>,
    pub import_comic_info_book: Option<bool>,
    pub import_comic_info_series: Option<bool>,
    pub import_comic_info_collection: Option<bool>,
    pub import_comic_info_read_list: Option<bool>,
    pub import_comic_info_series_append_volume: Option<bool>,
    pub import_epub_book: Option<bool>,
    pub import_epub_series: Option<bool>,
    pub import_mylar_series: Option<bool>,
    pub import_local_artwork: Option<bool>,
    pub import_barcode_isbn: Option<bool>,
    pub scan_force_modified_time: Option<bool>,
    pub scan_interval: Option<ScanInterval>,
    pub scan_on_startup: Option<bool>,
    pub scan_cbx: Option<bool>,
    pub scan_pdf: Option<bool>,
    pub scan_epub: Option<bool>,
    pub scan_directory_exclusions: Patch<HashSetOrder>,
    pub repair_extensions: Option<bool>,
    pub convert_to_cbz: Option<bool>,
    pub empty_trash_after_scan: Option<bool>,
    pub series_cover: Option<SeriesCover>,
    pub hash_files: Option<bool>,
    pub hash_pages: Option<bool>,
    pub hash_koreader: Option<bool>,
    pub analyze_dimensions: Option<bool>,
    pub oneshots_directory: Patch<String>,
}

impl Validate for LibraryUpdateDto {
    fn validate(&self, violations: &mut Violations) {
        violations.null_or_not_blank("name", self.name.as_deref());
        violations.null_or_not_blank("root", self.root.as_deref());
    }
}

impl LibraryUpdateDto {
    /// Ports the first part of `updateLibraryById` in `LibraryController.kt`.
    pub fn patch(self, mut library: Library) -> Result<Library, ApiError> {
        let l = &mut library;
        set(&mut l.name, self.name);
        if let Some(root) = &self.root {
            l.root = file_path_to_url(root)?;
        }
        set(&mut l.import_comicinfo_book, self.import_comic_info_book);
        set(&mut l.import_comicinfo_series, self.import_comic_info_series);
        set(&mut l.import_comicinfo_collection, self.import_comic_info_collection);
        set(&mut l.import_comicinfo_readlist, self.import_comic_info_read_list);
        set(
            &mut l.import_comicinfo_series_append_volume,
            self.import_comic_info_series_append_volume,
        );
        set(&mut l.import_epub_book, self.import_epub_book);
        set(&mut l.import_epub_series, self.import_epub_series);
        set(&mut l.import_mylar_series, self.import_mylar_series);
        set(&mut l.import_local_artwork, self.import_local_artwork);
        set(&mut l.import_barcode_isbn, self.import_barcode_isbn);
        set(&mut l.scan_force_modified_time, self.scan_force_modified_time);
        set(&mut l.scan_interval, self.scan_interval);
        set(&mut l.scan_on_startup, self.scan_on_startup);
        set(&mut l.scan_cbx, self.scan_cbx);
        set(&mut l.scan_pdf, self.scan_pdf);
        set(&mut l.scan_epub, self.scan_epub);
        set_or_clear(
            &mut l.scan_directory_exclusions,
            self.scan_directory_exclusions,
            |HashSetOrder(set)| set.into_iter().collect(),
        );
        set(&mut l.repair_extensions, self.repair_extensions);
        set(&mut l.convert_to_cbz, self.convert_to_cbz);
        set(&mut l.empty_trash_after_scan, self.empty_trash_after_scan);
        set(&mut l.series_cover, self.series_cover);
        set(&mut l.hash_files, self.hash_files);
        set(&mut l.hash_pages, self.hash_pages);
        set(&mut l.hash_koreader, self.hash_koreader);
        set(&mut l.analyze_dimensions, self.analyze_dimensions);
        l.oneshots_directory = not_blank(self.oneshots_directory.or(l.oneshots_directory.take()));
        Ok(library)
    }
}
