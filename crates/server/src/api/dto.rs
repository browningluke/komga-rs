//! Ports `Constants.kt`, `OpdsLinkRel.kt`, and `WepPub.kt` of the package `interfaces.api.dto`.
use crate::web::json::zoned_date_time;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Serialize, Serializer};
use serde_json::{Map, Value};

pub const MEDIATYPE_OPDS_JSON_VALUE: &str = "application/opds+json";
pub const MEDIATYPE_OPDS_PUBLICATION_JSON_VALUE: &str = "application/opds-publication+json";
pub const MEDIATYPE_OPDS_AUTHENTICATION_JSON_VALUE: &str = "application/opds-authentication+json";
pub const MEDIATYPE_DIVINA_JSON_VALUE: &str = "application/divina+json";
pub const MEDIATYPE_WEBPUB_JSON_VALUE: &str = "application/webpub+json";
pub const MEDIATYPE_POSITION_LIST_JSON_VALUE: &str = "application/vnd.readium.position-list+json";
pub const MEDIATYPE_PROGRESSION_JSON_VALUE: &str = "application/vnd.readium.progression+json";

pub const PROFILE_DIVINA: &str = "https://readium.org/webpub-manifest/profiles/divina";
pub const PROFILE_EPUB: &str = "https://readium.org/webpub-manifest/profiles/epub";
pub const PROFILE_PDF: &str = "https://readium.org/webpub-manifest/profiles/pdf";

pub const REL_PROGRESSION_API: &str = "http://www.cantook.com/api/progression";

/// Ports `OpdsLinkRel.kt`.
pub mod opds_link_rel {
    pub const SEARCH: &str = "search";
    pub const COVER: &str = "cover";
    pub const SELF: &str = "self";
    pub const START: &str = "start";
    pub const PREVIOUS: &str = "previous";
    pub const NEXT: &str = "next";
    pub const SUBSECTION: &str = "subsection";
    pub const SORT_NEW: &str = "http://opds-spec.org/sort/new";
    pub const SORT_POPULAR: &str = "http://opds-spec.org/sort/popular";
    pub const ACQUISITION: &str = "http://opds-spec.org/acquisition";
    pub const AUTH: &str = "http://opds-spec.org/auth/document";
}

/// Same as `JsonInclude.Include.NON_EMPTY` for a text.
fn none_or_empty(text: &Option<String>) -> bool {
    text.as_deref().is_none_or(str::is_empty)
}

/// Empty values are not serialized.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct WPLinkDto {
    #[serde(skip_serializing_if = "none_or_empty")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rel: Option<&'static str>,
    #[serde(skip_serializing_if = "none_or_empty")]
    pub href: Option<String>,
    #[serde(rename = "type", skip_serializing_if = "none_or_empty")]
    pub media_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub templated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<i32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub alternate: Vec<WPLinkDto>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<WPLinkDto>,
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub properties: Map<String, Value>,
}

/// Unlike in the other objects, empty lists are serialized.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WPPublicationDto {
    /// For the `Content-Type` header.
    #[serde(skip)]
    pub media_type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<&'static str>,
    pub metadata: WPMetadataDto,
    pub links: Vec<WPLinkDto>,
    pub images: Vec<WPLinkDto>,
    pub reading_order: Vec<WPLinkDto>,
    pub resources: Vec<WPLinkDto>,
    // only for EPUB
    pub toc: Vec<WPLinkDto>,
    pub landmarks: Vec<WPLinkDto>,
    pub page_list: Vec<WPLinkDto>,
}

/// Empty values are not serialized.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WPMetadataDto {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "none_or_empty")]
    pub identifier: Option<String>,
    #[serde(rename = "type", skip_serializing_if = "none_or_empty")]
    pub kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conforms_to: Option<&'static str>,
    #[serde(skip_serializing_if = "none_or_empty")]
    pub sort_as: Option<String>,
    #[serde(skip_serializing_if = "none_or_empty")]
    pub subtitle: Option<String>,
    #[serde(serialize_with = "local_date", skip_serializing_if = "Option::is_none")]
    pub modified: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published: Option<NaiveDate>,
    #[serde(skip_serializing_if = "none_or_empty")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub author: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub translator: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub editor: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub artist: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub illustrator: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub letterer: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub penciler: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub colorist: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inker: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub contributor: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub publisher: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subject: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reading_progression: Option<WPReadingProgressionDto>,
    #[serde(skip_serializing_if = "none_or_empty")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number_of_pages: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub belongs_to: Option<WPBelongsToDto>,
    // only for EPUB
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub rendition: Map<String, Value>,
}

fn local_date<S: Serializer>(value: &Option<DateTime<Utc>>, serializer: S) -> Result<S::Ok, S::Error> {
    match value {
        Some(value) => zoned_date_time::local::serialize(value, serializer),
        None => serializer.serialize_none(),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct WPBelongsToDto {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub series: Vec<WPContributorDto>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub collection: Vec<WPContributorDto>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct WPContributorDto {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<f32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<WPLinkDto>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WPReadingProgressionDto {
    Rtl,
    Ltr,
    Ttb,
    Btt,
    Auto,
}
