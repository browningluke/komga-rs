use super::{AlternateTitleDto, AuthorDto, NotableEntityDto, WebLinkDto, date_time};
use chrono::{NaiveDate, NaiveDateTime};
use indexmap::IndexSet;
use serde::Serialize;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesDto {
    pub id: String,
    pub library_id: String,
    pub name: String,
    pub url: String,
    #[serde(with = "date_time")]
    pub created: NaiveDateTime,
    #[serde(with = "date_time")]
    pub last_modified: NaiveDateTime,
    /// Unlike for books, this is in the timezone of the server.
    #[serde(with = "date_time")]
    pub file_last_modified: NaiveDateTime,
    pub books_count: i32,
    pub books_read_count: i32,
    pub books_unread_count: i32,
    pub books_in_progress_count: i32,
    pub metadata: SeriesMetadataDto,
    pub books_metadata: BookMetadataAggregationDto,
    pub deleted: bool,
    pub oneshot: bool,
}

impl SeriesDto {
    /// Only administrators can see the path.
    pub fn restrict_url(mut self, restrict: bool) -> Self {
        if restrict {
            self.url.clear();
        }
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesMetadataDto {
    pub status: String,
    pub status_lock: bool,
    pub title: String,
    pub title_lock: bool,
    pub title_sort: String,
    pub title_sort_lock: bool,
    pub summary: String,
    pub summary_lock: bool,
    pub reading_direction: String,
    pub reading_direction_lock: bool,
    pub publisher: String,
    pub publisher_lock: bool,
    pub age_rating: Option<i32>,
    pub age_rating_lock: bool,
    pub language: String,
    pub language_lock: bool,
    pub genres: IndexSet<String>,
    pub genres_lock: bool,
    pub tags: IndexSet<String>,
    pub tags_lock: bool,
    pub total_book_count: Option<i32>,
    pub total_book_count_lock: bool,
    pub sharing_labels: IndexSet<String>,
    pub sharing_labels_lock: bool,
    pub links: Vec<WebLinkDto>,
    pub links_lock: bool,
    pub alternate_titles: Vec<AlternateTitleDto>,
    pub alternate_titles_lock: bool,
    #[serde(with = "date_time")]
    pub created: NaiveDateTime,
    #[serde(with = "date_time")]
    pub last_modified: NaiveDateTime,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BookMetadataAggregationDto {
    pub authors: Vec<AuthorDto>,
    pub notable_entities: Vec<NotableEntityDto>,
    pub tags: IndexSet<String>,
    pub release_date: Option<NaiveDate>,
    pub summary: String,
    pub summary_number: String,
    #[serde(with = "date_time")]
    pub created: NaiveDateTime,
    #[serde(with = "date_time")]
    pub last_modified: NaiveDateTime,
}
