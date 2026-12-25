//! Ports `ReadListCreationDto.kt`, `ReadListUpdateDto.kt`, and `ReadListRequestMatchDto.kt`.
use crate::web::validation::{Validate, Violations};
use chrono::NaiveDate;
use indexmap::IndexSet;
use komga_core::model::{ReadListRequestBookMatches, ReadListRequestMatch};
use serde::{Deserialize, Serialize};

fn default_ordered() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadListCreationDto {
    pub name: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default = "default_ordered")]
    pub ordered: bool,
    pub book_ids: Vec<String>,
}

impl Validate for ReadListCreationDto {
    fn validate(&self, violations: &mut Violations) {
        violations.not_blank("name", &self.name);
        violations.not_empty("bookIds", &self.book_ids);
        violations.unique_elements("bookIds", &self.book_ids);
    }
}

/// Null is the same as absent.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReadListUpdateDto {
    pub name: Option<String>,
    pub summary: Option<String>,
    pub book_ids: Option<Vec<String>>,
    pub ordered: Option<bool>,
}

impl Validate for ReadListUpdateDto {
    fn validate(&self, violations: &mut Violations) {
        violations.null_or_not_blank("name", self.name.as_deref());
        violations.null_or_not_empty("bookIds", self.book_ids.as_deref());
        violations.unique_elements("bookIds", self.book_ids.as_deref().unwrap_or_default());
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadListRequestMatchDto {
    pub read_list_match: ReadListMatchDto,
    pub requests: Vec<ReadListRequestBookMatchesDto>,
    pub error_code: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadListMatchDto {
    pub name: String,
    pub error_code: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReadListRequestBookMatchesDto {
    pub request: ReadListRequestBookDto,
    pub matches: Vec<ReadListRequestBookMatchDto>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReadListRequestBookDto {
    pub series: IndexSet<String>,
    pub number: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReadListRequestBookMatchDto {
    pub series: ReadListRequestBookMatchSeriesDto,
    pub books: Vec<ReadListRequestBookMatchBookDto>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadListRequestBookMatchSeriesDto {
    pub series_id: String,
    pub title: String,
    pub release_date: Option<NaiveDate>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadListRequestBookMatchBookDto {
    pub book_id: String,
    pub number: String,
    pub title: String,
}

impl From<ReadListRequestMatch> for ReadListRequestMatchDto {
    fn from(m: ReadListRequestMatch) -> Self {
        ReadListRequestMatchDto {
            read_list_match: ReadListMatchDto {
                name: m.name,
                error_code: m.name_error_code,
            },
            requests: m.requests.into_iter().map(Into::into).collect(),
            // like the original, which doesn't copy the one of the match
            error_code: String::new(),
        }
    }
}

impl From<ReadListRequestBookMatches> for ReadListRequestBookMatchesDto {
    fn from(m: ReadListRequestBookMatches) -> Self {
        let matches = m.matches.into_iter().map(|(series, books)| {
            let books = books.into_iter().map(|book| ReadListRequestBookMatchBookDto {
                book_id: book.id,
                number: book.number,
                title: book.title,
            });
            ReadListRequestBookMatchDto {
                series: ReadListRequestBookMatchSeriesDto {
                    series_id: series.id,
                    title: series.title,
                    release_date: series.release_date,
                },
                books: books.collect(),
            }
        });
        ReadListRequestBookMatchesDto {
            request: ReadListRequestBookDto {
                series: m.request.series,
                number: m.request.number,
            },
            matches: matches.collect(),
        }
    }
}
