//! Ports `SeriesMetadataUpdateDto.kt`, `AlternateTitleUpdateDto.kt`, and `TachiyomiReadProgressUpdateDto.kt`.
use super::metadata::{WebLinkUpdateDto, not_blank, set, set_links, set_or_clear, set_or_clear_set};
use crate::web::error::ApiError;
use crate::web::json::{HashSetOrder, Patch};
use crate::web::validation::{Validate, Violations};
use komga_core::model::{AlternateTitle, ReadingDirection, SeriesMetadata, SeriesStatus};
use serde::Deserialize;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SeriesMetadataUpdateDto {
    pub status: Option<SeriesStatus>,
    pub status_lock: Option<bool>,
    pub title: Option<String>,
    pub title_lock: Option<bool>,
    pub title_sort: Option<String>,
    pub title_sort_lock: Option<bool>,
    pub summary: Option<String>,
    pub summary_lock: Option<bool>,
    pub publisher: Option<String>,
    pub publisher_lock: Option<bool>,
    pub reading_direction: Patch<ReadingDirection>,
    pub reading_direction_lock: Option<bool>,
    pub age_rating: Patch<i32>,
    pub age_rating_lock: Option<bool>,
    pub language: Option<String>,
    pub language_lock: Option<bool>,
    pub genres: Patch<HashSetOrder>,
    pub genres_lock: Option<bool>,
    pub tags: Patch<HashSetOrder>,
    pub tags_lock: Option<bool>,
    pub total_book_count: Patch<i32>,
    pub total_book_count_lock: Option<bool>,
    pub sharing_labels: Patch<HashSetOrder>,
    pub sharing_labels_lock: Option<bool>,
    pub links: Patch<Vec<WebLinkUpdateDto>>,
    pub links_lock: Option<bool>,
    pub alternate_titles: Patch<Vec<AlternateTitleUpdateDto>>,
    pub alternate_titles_lock: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AlternateTitleUpdateDto {
    pub label: Option<String>,
    pub title: Option<String>,
}

impl Validate for SeriesMetadataUpdateDto {
    fn validate(&self, violations: &mut Violations) {
        violations.null_or_not_blank("title", self.title.as_deref());
        violations.null_or_not_blank("titleSort", self.title_sort.as_deref());
        violations.positive_or_zero("ageRating", self.age_rating.as_ref().copied().map(i64::from));
        violations.null_or_blank_or_bcp47("language", self.language.as_deref());
        let total_book_count = self.total_book_count.as_ref().copied();
        violations.positive("totalBookCount", total_book_count.map(i64::from));
        WebLinkUpdateDto::validate_all(&self.links, violations);
        for (i, title) in self.alternate_titles.as_ref().into_iter().flatten().enumerate() {
            not_blank(violations, &format!("alternateTitles[{i}].label"), title.label.as_ref());
            not_blank(violations, &format!("alternateTitles[{i}].title"), title.title.as_ref());
        }
    }
}

impl SeriesMetadataUpdateDto {
    /// Ports the first part of `updateSeriesMetadata` in `SeriesController.kt`.
    pub fn patch(self, mut metadata: SeriesMetadata) -> Result<SeriesMetadata, ApiError> {
        let m = &mut metadata;
        set(&mut m.status, self.status);
        set(&mut m.status_lock, self.status_lock);
        set(&mut m.title, self.title);
        set(&mut m.title_lock, self.title_lock);
        set(&mut m.title_sort, self.title_sort);
        set(&mut m.title_sort_lock, self.title_sort_lock);
        set(&mut m.summary, self.summary);
        set(&mut m.summary_lock, self.summary_lock);
        set(&mut m.language, self.language);
        set(&mut m.language_lock, self.language_lock);
        m.reading_direction = self.reading_direction.or(m.reading_direction);
        set(&mut m.reading_direction_lock, self.reading_direction_lock);
        set(&mut m.publisher, self.publisher);
        set(&mut m.publisher_lock, self.publisher_lock);
        m.age_rating = self.age_rating.or(m.age_rating);
        set(&mut m.age_rating_lock, self.age_rating_lock);
        set_or_clear_set(&mut m.genres, self.genres);
        set(&mut m.genres_lock, self.genres_lock);
        set_or_clear_set(&mut m.tags, self.tags);
        set(&mut m.tags_lock, self.tags_lock);
        m.total_book_count = self.total_book_count.or(m.total_book_count);
        set(&mut m.total_book_count_lock, self.total_book_count_lock);
        set_or_clear_set(&mut m.sharing_labels, self.sharing_labels);
        set(&mut m.sharing_labels_lock, self.sharing_labels_lock);
        set_links(&mut m.links, self.links)?;
        set(&mut m.links_lock, self.links_lock);
        set_or_clear(&mut m.alternate_titles, self.alternate_titles, |titles| {
            let to_domain = |t: AlternateTitleUpdateDto| AlternateTitle {
                label: t.label.unwrap_or_default(),
                title: t.title.unwrap_or_default(),
            };
            titles.into_iter().map(to_domain).collect()
        });
        set(&mut m.alternate_titles_lock, self.alternate_titles_lock);
        Ok(metadata.normalize())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TachiyomiReadProgressUpdateDto {
    pub last_book_read: i32,
}

impl Validate for TachiyomiReadProgressUpdateDto {
    fn validate(&self, violations: &mut Violations) {
        violations.positive_or_zero("lastBookRead", Some(self.last_book_read.into()));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TachiyomiReadProgressUpdateV2Dto {
    pub last_book_number_sort_read: f32,
}
