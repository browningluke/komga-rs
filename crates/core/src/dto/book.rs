use super::{AuthorDto, NotableEntityDto, WebLinkDto, date_time};
use crate::model::MediaType;
use chrono::{NaiveDate, NaiveDateTime};
use indexmap::IndexSet;
use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BookDto {
    pub id: String,
    pub series_id: String,
    pub series_title: String,
    pub library_id: String,
    pub name: String,
    pub url: String,
    pub number: i32,
    #[serde(with = "date_time")]
    pub created: NaiveDateTime,
    #[serde(with = "date_time")]
    pub last_modified: NaiveDateTime,
    #[serde(with = "date_time")]
    pub file_last_modified: NaiveDateTime,
    pub size_bytes: i64,
    /// See [`format_size`].
    pub size: String,
    pub media: MediaDto,
    pub metadata: BookMetadataDto,
    pub read_progress: Option<ReadProgressDto>,
    pub deleted: bool,
    pub file_hash: String,
    pub oneshot: bool,
}

impl BookDto {
    /// Only administrators can see the full path.
    pub fn restrict_url(mut self, restrict: bool) -> Self {
        if restrict && let Some(i) = self.url.rfind(['/', '\\']) {
            self.url.drain(..=i);
        }
        self
    }
}

/// Same as `BinaryByteUnit.format`: `71.4 KiB`.
pub fn format_size(bytes: i64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut count = bytes as f64;
    let mut unit = 0;
    while count >= 1024.0 && unit < UNITS.len() - 1 {
        count /= 1024.0;
        unit += 1;
    }
    let mut number = format!("{count:.1}");
    if number.ends_with(".0") {
        number.truncate(number.len() - 2);
    }
    let mut i = number.find('.').unwrap_or(number.len());
    while i > 3 {
        i -= 3;
        number.insert(i, ',');
    }
    format!("{number} {}", UNITS[unit])
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaDto {
    pub status: String,
    pub media_type: String,
    pub pages_count: i32,
    pub comment: String,
    pub epub_divina_compatible: bool,
    pub epub_is_kepub: bool,
}

impl MediaDto {
    pub fn media_profile(&self) -> &'static str {
        MediaType::from_media_type(&self.media_type).map_or("", |t| t.profile().as_str())
    }
}

impl Serialize for MediaDto {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut o = s.serialize_struct("MediaDto", 7)?;
        o.serialize_field("status", &self.status)?;
        o.serialize_field("mediaType", &self.media_type)?;
        o.serialize_field("pagesCount", &self.pages_count)?;
        o.serialize_field("comment", &self.comment)?;
        o.serialize_field("epubDivinaCompatible", &self.epub_divina_compatible)?;
        o.serialize_field("epubIsKepub", &self.epub_is_kepub)?;
        o.serialize_field("mediaProfile", self.media_profile())?;
        o.end()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BookMetadataDto {
    pub title: String,
    pub title_lock: bool,
    pub summary: String,
    pub summary_lock: bool,
    pub number: String,
    pub number_lock: bool,
    pub number_sort: f32,
    pub number_sort_lock: bool,
    pub release_date: Option<NaiveDate>,
    pub release_date_lock: bool,
    pub authors: Vec<AuthorDto>,
    pub authors_lock: bool,
    pub notable_entities: Vec<NotableEntityDto>,
    pub notable_entities_lock: bool,
    pub tags: IndexSet<String>,
    pub tags_lock: bool,
    pub isbn: String,
    pub isbn_lock: bool,
    pub links: Vec<WebLinkDto>,
    pub links_lock: bool,
    #[serde(with = "date_time")]
    pub created: NaiveDateTime,
    #[serde(with = "date_time")]
    pub last_modified: NaiveDateTime,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadProgressDto {
    pub page: i32,
    pub completed: bool,
    #[serde(with = "date_time")]
    pub read_date: NaiveDateTime,
    #[serde(with = "date_time")]
    pub created: NaiveDateTime,
    #[serde(with = "date_time")]
    pub last_modified: NaiveDateTime,
    pub device_id: String,
    pub device_name: String,
}
