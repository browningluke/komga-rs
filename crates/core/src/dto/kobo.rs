//! Objects of the Kobo API. Ports `interfaces/api/kobo/dto`.
//!
//! The types received from devices expect the exact name of the fields.
use super::zoned_date_time;
use crate::model::{ReadProgress, SyncPointBook, SyncPointReadList};
use chrono::{DateTime, Utc};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

pub const DUMMY_ID: &str = "00000000-0000-0000-0000-000000000001";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct AmountDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub currency_code: Option<String>,
    pub total_amount: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct AuthDto {
    pub access_token: String,
    pub refresh_token: String,
    /// `Bearer`
    pub token_type: String,
    pub tracking_id: String,
    pub user_key: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct BookEntitlementContainerDto {
    pub book_entitlement: BookEntitlementDto,
    pub book_metadata: KoboBookMetadataDto,
    pub reading_state: Option<ReadingStateDto>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct BookEntitlementDto {
    pub accessibility: &'static str,
    pub active_period: PeriodDto,
    #[serde(with = "zoned_date_time")]
    pub created: DateTime<Utc>,
    pub cross_revision_id: String,
    pub id: String,
    pub is_hidden_from_archive: bool,
    pub is_locked: bool,
    /// The book was deleted, or is not available.
    pub is_removed: bool,
    #[serde(with = "zoned_date_time")]
    pub last_modified: DateTime<Utc>,
    pub origin_category: &'static str,
    pub revision_id: String,
    pub status: &'static str,
}

impl BookEntitlementDto {
    pub fn new(book: &SyncPointBook, is_removed: bool) -> Self {
        BookEntitlementDto {
            accessibility: "Full",
            active_period: PeriodDto { from: Utc::now() },
            created: book.created_date.and_utc(),
            cross_revision_id: book.book_id.clone(),
            id: book.book_id.clone(),
            is_hidden_from_archive: false,
            is_locked: false,
            is_removed,
            last_modified: book.file_last_modified.and_utc(),
            origin_category: "Imported",
            revision_id: book.book_id.clone(),
            status: "Active",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct BookmarkDto {
    #[serde(with = "zoned_date_time")]
    pub last_modified: DateTime<Utc>,
    /// Total progression in the book, between 0 and 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_percent: Option<f32>,
    /// Progression in the resource, between 0 and 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_source_progress_percent: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<LocationDto>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct ContributorDto {
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct DownloadUrlDto {
    /// `None`, as text.
    pub drm_type: &'static str,
    pub format: FormatDto,
    pub size: i64,
    /// `Generic`
    pub platform: &'static str,
    pub url: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum FormatDto {
    Epub3Fl,
    Epub,
    Epub3,
    Kepub,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct KoboBookMetadataDto {
    pub categories: Vec<&'static str>,
    pub contributor_roles: Vec<ContributorDto>,
    pub contributors: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover_image_id: Option<String>,
    pub cross_revision_id: String,
    pub current_display_price: AmountDto,
    pub current_love_display_price: AmountDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub download_urls: Vec<DownloadUrlDto>,
    pub entitlement_id: String,
    pub external_ids: Vec<String>,
    pub genre: &'static str,
    pub is_eligible_for_kobo_love: bool,
    pub is_internet_archive: bool,
    pub is_pre_order: bool,
    pub is_social_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub isbn: Option<String>,
    /// Code with 2 letters.
    pub language: String,
    pub phonetic_pronunciations: IndexMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none", with = "zoned_date_time::option")]
    pub publication_date: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub publisher: Option<PublisherDto>,
    pub revision_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub series: Option<KoboSeriesDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sub_title: Option<String>,
    pub title: String,
    pub work_id: String,

    #[serde(skip)]
    pub is_kepub: bool,
    #[serde(skip)]
    pub is_pre_paginated: bool,
    #[serde(skip)]
    pub file_size: i64,
    /// Size of the file for each profile, `default` is the original.
    #[serde(skip)]
    pub extra_file_sizes: IndexMap<String, i64>,
}

impl KoboBookMetadataDto {
    /// For a book which was removed: devices only need its id.
    pub fn removed(book_id: &str) -> Self {
        let id = || book_id.to_string();
        let free = |currency_code| AmountDto {
            currency_code,
            total_amount: 0,
        };
        KoboBookMetadataDto {
            categories: vec![DUMMY_ID],
            contributor_roles: vec![],
            contributors: vec![],
            cover_image_id: Some(id()),
            cross_revision_id: id(),
            current_display_price: free(Some("USD".to_string())),
            current_love_display_price: free(None),
            description: None,
            download_urls: vec![],
            entitlement_id: id(),
            external_ids: vec![],
            genre: DUMMY_ID,
            is_eligible_for_kobo_love: false,
            is_internet_archive: false,
            is_pre_order: false,
            is_social_enabled: true,
            isbn: None,
            language: "en".to_string(),
            phonetic_pronunciations: IndexMap::new(),
            publication_date: None,
            publisher: None,
            revision_id: id(),
            series: None,
            slug: None,
            sub_title: None,
            title: id(),
            work_id: id(),
            is_kepub: false,
            is_pre_paginated: false,
            file_size: 0,
            extra_file_sizes: IndexMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct KoboSeriesDto {
    pub id: String,
    pub name: String,
    pub number: String,
    pub number_float: f32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct LocationDto {
    /// `kobo.x.y` for the type `KoboSpan`.
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default = "kobo_span")]
    pub r#type: Option<String>,
    /// HTML resource of the EPUB.
    pub source: String,
}

fn kobo_span() -> Option<String> {
    Some("KoboSpan".to_string())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct PeriodDto {
    #[serde(with = "zoned_date_time")]
    pub from: DateTime<Utc>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct PublisherDto {
    pub imprint: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ReadingStateDto {
    #[serde(default, with = "zoned_date_time::option")]
    pub created: Option<DateTime<Utc>>,
    pub current_bookmark: BookmarkDto,
    pub entitlement_id: String,
    #[serde(with = "zoned_date_time")]
    pub last_modified: DateTime<Utc>,
    /// Always the same as `last_modified`.
    #[serde(default, with = "zoned_date_time::option")]
    pub priority_timestamp: Option<DateTime<Utc>>,
    pub statistics: StatisticsDto,
    pub status_info: StatusInfoDto,
}

impl ReadingStateDto {
    /// For a book without read progress.
    pub fn empty(book_id: &str, created_date: DateTime<Utc>) -> Self {
        ReadingStateDto {
            created: Some(created_date),
            current_bookmark: BookmarkDto {
                last_modified: created_date,
                progress_percent: None,
                content_source_progress_percent: None,
                location: None,
            },
            entitlement_id: book_id.to_string(),
            last_modified: created_date,
            priority_timestamp: Some(created_date),
            statistics: StatisticsDto {
                last_modified: created_date,
                remaining_time_minutes: None,
                spent_reading_minutes: None,
            },
            status_info: StatusInfoDto {
                last_modified: created_date,
                status: StatusDto::ReadyToRead,
                times_started_reading: Some(0),
                last_time_finished: None,
                last_time_started_reading: None,
            },
        }
    }
}

impl From<&ReadProgress> for ReadingStateDto {
    fn from(p: &ReadProgress) -> Self {
        let last_modified = p.last_modified_date.and_utc();
        let locations = p.locator.as_ref().and_then(|l| l.locations.as_ref());
        ReadingStateDto {
            created: Some(p.created_date.and_utc()),
            current_bookmark: BookmarkDto {
                last_modified,
                progress_percent: locations.and_then(|l| l.total_progression).map(|p| p * 100.0),
                content_source_progress_percent: locations.and_then(|l| l.progression).map(|p| p * 100.0),
                location: p.locator.as_ref().map(|l| LocationDto {
                    value: l.kobo_span.clone(),
                    r#type: kobo_span(),
                    source: l.href.clone(),
                }),
            },
            entitlement_id: p.book_id.clone(),
            last_modified,
            priority_timestamp: Some(last_modified),
            statistics: StatisticsDto {
                last_modified,
                remaining_time_minutes: None,
                spent_reading_minutes: None,
            },
            status_info: StatusInfoDto {
                last_modified,
                status: if p.completed {
                    StatusDto::Finished
                } else {
                    StatusDto::Reading
                },
                times_started_reading: Some(1),
                last_time_finished: None,
                last_time_started_reading: None,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct WrappedReadingStateDto {
    pub reading_state: ReadingStateDto,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ReadingStateStateUpdateDto {
    pub reading_states: Vec<ReadingStateDto>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct RequestResultDto {
    pub request_result: ResultDto,
    pub update_results: Vec<ReadingStateUpdateResultDto>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct ReadingStateUpdateResultDto {
    pub entitlement_id: String,
    pub current_bookmark_result: WrappedResultDto,
    pub statistics_result: WrappedResultDto,
    pub status_info_result: WrappedResultDto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct WrappedResultDto {
    pub result: ResultDto,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct ResourcesDto {
    pub resources: serde_json::Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ResultDto {
    Success,
    Failure,
    Ignored,
}

impl ResultDto {
    pub fn wrapped(self) -> WrappedResultDto {
        WrappedResultDto { result: self }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct StatisticsDto {
    #[serde(with = "zoned_date_time")]
    pub last_modified: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_time_minutes: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spent_reading_minutes: Option<i32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StatusDto {
    ReadyToRead,
    Finished,
    Reading,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct StatusInfoDto {
    #[serde(with = "zoned_date_time")]
    pub last_modified: DateTime<Utc>,
    pub status: StatusDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub times_started_reading: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "zoned_date_time::option")]
    pub last_time_finished: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "zoned_date_time::option")]
    pub last_time_started_reading: Option<DateTime<Utc>>,
}

/// An element of a sync, wrapped in an object with the name of its type.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum SyncResultDto {
    NewEntitlement(Box<BookEntitlementContainerDto>),
    ChangedEntitlement(Box<BookEntitlementContainerDto>),
    ChangedProductMetadata(Box<KoboBookMetadataDto>),
    NewTag(WrappedTagDto),
    ChangedTag(WrappedTagDto),
    DeletedTag(WrappedTagDto),
    ChangedReadingState(Box<WrappedReadingStateDto>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct TagDto {
    pub id: String,
    #[serde(with = "zoned_date_time")]
    pub created: DateTime<Utc>,
    #[serde(with = "zoned_date_time")]
    pub last_modified: DateTime<Utc>,
    pub name: String,
    pub r#type: TagTypeDto,
    pub items: Option<Vec<TagItemDto>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct WrappedTagDto {
    pub tag: TagDto,
}

impl WrappedTagDto {
    pub fn new(read_list: &SyncPointReadList, items: Option<Vec<TagItemDto>>) -> Self {
        WrappedTagDto {
            tag: TagDto {
                id: read_list.read_list_id.clone(),
                created: read_list.created_date.and_utc(),
                last_modified: read_list.last_modified_date.and_utc(),
                name: read_list.read_list_name.clone(),
                r#type: TagTypeDto::UserTag,
                items,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct TagItemDto {
    pub revision_id: String,
    pub r#type: &'static str,
}

impl TagItemDto {
    pub fn new(revision_id: impl Into<String>) -> Self {
        TagItemDto {
            revision_id: revision_id.into(),
            r#type: "ProductRevisionTagItem",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum TagTypeDto {
    SystemTag,
    UserTag,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct TestsDto {
    pub result: String,
    pub test_key: String,
    pub tests: IndexMap<String, String>,
}
