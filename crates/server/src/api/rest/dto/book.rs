//! Ports `BookMetadataUpdateDto.kt`, `BookImportBatchDto.kt`, `PageDto.kt`, `R2Positions.kt`, and
//! `ReadProgressUpdateDto.kt`.
use super::metadata::{WebLinkUpdateDto, not_blank, set, set_links, set_or_clear, set_or_clear_set};
use crate::web::error::ApiError;
use crate::web::json::{HashSetOrder, Patch, local_date};
use crate::web::validation::{Validate, Violations};
use chrono::NaiveDate;
use komga_core::dto::format_size;
use komga_core::model::{Author, BookMetadata, BookPage, CopyMode, NotableEntity, R2Locator};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BookMetadataUpdateDto {
    pub title: Option<String>,
    pub title_lock: Option<bool>,
    pub summary: Patch<String>,
    pub summary_lock: Option<bool>,
    pub number: Option<String>,
    pub number_lock: Option<bool>,
    pub number_sort: Option<f32>,
    pub number_sort_lock: Option<bool>,
    #[serde(deserialize_with = "local_date")]
    pub release_date: Patch<NaiveDate>,
    pub release_date_lock: Option<bool>,
    pub authors: Patch<Vec<AuthorUpdateDto>>,
    pub authors_lock: Option<bool>,
    pub notable_entities: Patch<Vec<NotableEntityUpdateDto>>,
    pub notable_entities_lock: Option<bool>,
    pub tags: Patch<HashSetOrder>,
    pub tags_lock: Option<bool>,
    pub isbn: Patch<String>,
    pub isbn_lock: Option<bool>,
    pub links: Patch<Vec<WebLinkUpdateDto>>,
    pub links_lock: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct AuthorUpdateDto {
    pub name: Option<String>,
    pub role: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct NotableEntityUpdateDto {
    pub kind: Option<String>,
    pub name: Option<String>,
}

impl Validate for BookMetadataUpdateDto {
    fn validate(&self, violations: &mut Violations) {
        violations.null_or_not_blank("title", self.title.as_deref());
        violations.null_or_not_blank("number", self.number.as_deref());
        for (i, author) in self.authors.as_ref().into_iter().flatten().enumerate() {
            not_blank(violations, &format!("authors[{i}].name"), author.name.as_ref());
            not_blank(violations, &format!("authors[{i}].role"), author.role.as_ref());
        }
        for (i, entity) in self.notable_entities.as_ref().into_iter().flatten().enumerate() {
            not_blank(violations, &format!("notableEntities[{i}].kind"), entity.kind.as_ref());
            not_blank(violations, &format!("notableEntities[{i}].name"), entity.name.as_ref());
        }
        violations.null_or_blank_or_isbn("isbn", self.isbn.as_ref().map(String::as_str));
        WebLinkUpdateDto::validate_all(&self.links, violations);
    }
}

impl BookMetadataUpdateDto {
    /// Ports `BookMetadata.patch`.
    pub fn patch(self, mut metadata: BookMetadata) -> Result<BookMetadata, ApiError> {
        let m = &mut metadata;
        set(&mut m.title, self.title);
        set(&mut m.title_lock, self.title_lock);
        set_or_clear(&mut m.summary, self.summary, |summary| summary);
        set(&mut m.summary_lock, self.summary_lock);
        set(&mut m.number, self.number);
        set(&mut m.number_lock, self.number_lock);
        set(&mut m.number_sort, self.number_sort);
        set(&mut m.number_sort_lock, self.number_sort_lock);
        m.release_date = self.release_date.or(m.release_date);
        set(&mut m.release_date_lock, self.release_date_lock);
        set_or_clear(&mut m.authors, self.authors, |authors| {
            let to_domain = |a: AuthorUpdateDto| Author::new(&a.name.unwrap_or_default(), &a.role.unwrap_or_default());
            authors.into_iter().map(to_domain).collect()
        });
        set(&mut m.authors_lock, self.authors_lock);
        set_or_clear(&mut m.notable_entities, self.notable_entities, |entities| {
            let to_domain = |e: NotableEntityUpdateDto| {
                NotableEntity::new(&e.kind.unwrap_or_default(), &e.name.unwrap_or_default())
            };
            entities.into_iter().map(to_domain).collect()
        });
        set(&mut m.notable_entities_lock, self.notable_entities_lock);
        set_or_clear_set(&mut m.tags, self.tags);
        set(&mut m.tags_lock, self.tags_lock);
        set_or_clear(&mut m.isbn, self.isbn, |isbn| {
            isbn.chars().filter(char::is_ascii_digit).collect()
        });
        set(&mut m.isbn_lock, self.isbn_lock);
        set_links(&mut m.links, self.links)?;
        set(&mut m.links_lock, self.links_lock);
        Ok(metadata.normalize())
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BookImportBatchDto {
    #[serde(default)]
    pub books: Vec<BookImportDto>,
    pub copy_mode: CopyMode,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BookImportDto {
    pub source_file: String,
    pub series_id: String,
    pub upgrade_book_id: Option<String>,
    pub destination_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageDto {
    pub number: usize,
    pub file_name: String,
    pub media_type: String,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub size_bytes: Option<i64>,
    pub size: String,
}

impl PageDto {
    /// Pages are numbered from 1.
    pub fn from_pages(pages: impl IntoIterator<Item = BookPage>) -> Vec<Self> {
        let to_dto = |(index, page): (usize, BookPage)| PageDto {
            number: index + 1,
            file_name: page.file_name,
            media_type: page.media_type,
            width: page.dimension.map(|d| d.width),
            height: page.dimension.map(|d| d.height),
            size_bytes: page.file_size,
            size: page.file_size.map(format_size).unwrap_or_default(),
        };
        pages.into_iter().enumerate().map(to_dto).collect()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct R2Positions {
    pub total: usize,
    pub positions: Vec<R2Locator>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ReadProgressUpdateDto {
    pub page: Option<i32>,
    pub completed: Option<bool>,
}

impl Validate for ReadProgressUpdateDto {
    fn validate(&self, violations: &mut Violations) {
        violations.positive("page", self.page.map(i64::from));
        if self.page.is_none() && self.completed != Some(true) {
            violations.add_for_object();
        }
    }
}
