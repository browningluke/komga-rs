//! Ports `Opds2Dto.kt`. Empty values are not serialized. Properties which the original never sets are left out.
use crate::api::dto::{WPLinkDto, WPPublicationDto};
use crate::web::json::zoned_date_time;
use chrono::{DateTime, Utc};
use komga_core::page::Page;
use serde::{Serialize, Serializer};

#[derive(Serialize)]
pub struct FeedDto {
    pub metadata: FeedMetadataDto,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<WPLinkDto>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub navigation: Vec<WPLinkDto>,
    /// These only have links.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub facets: Vec<FeedGroupDto>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<FeedGroupDto>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub publications: Vec<WPPublicationDto>,
}

#[derive(Default, Serialize)]
pub struct FeedGroupDto {
    pub metadata: FeedMetadataDto,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<WPLinkDto>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub navigation: Vec<WPLinkDto>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub publications: Vec<WPPublicationDto>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedMetadataDto {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(serialize_with = "local_date", skip_serializing_if = "Option::is_none")]
    pub modified: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items_per_page: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_page: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number_of_items: Option<u64>,
}

fn local_date<S: Serializer>(value: &Option<DateTime<Utc>>, serializer: S) -> Result<S::Ok, S::Error> {
    match value {
        Some(value) => zoned_date_time::local::serialize(value, serializer),
        None => serializer.serialize_none(),
    }
}

impl FeedMetadataDto {
    pub fn new(title: impl Into<String>) -> Self {
        FeedMetadataDto {
            title: title.into(),
            ..Self::default()
        }
    }

    pub fn with_page<T>(self, page: &Page<T>) -> Self {
        let position = page.pageable.page;
        FeedMetadataDto {
            items_per_page: position.map(|(_, size)| size),
            current_page: position.map(|(number, _)| number.saturating_add(1)),
            number_of_items: Some(page.total),
            ..self
        }
    }
}
