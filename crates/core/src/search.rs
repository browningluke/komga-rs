//! Search conditions, as received by the API. Ports `SearchCondition.kt`, `SearchOperator.kt`, and `SearchContext.kt`.
use crate::model::{
    ContentRestrictions, KomgaUser, MediaProfile, MediaStatus, ReadStatus, SeriesStatus, ThumbnailType,
};
use chrono::{DateTime, FixedOffset};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operator", rename_all = "camelCase")]
pub enum Equality<T> {
    Is { value: T },
    IsNot { value: T },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operator", rename_all = "camelCase")]
pub enum EqualityNullable<T> {
    Is { value: T },
    IsNot { value: T },
    IsNull,
    IsNotNull,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operator", rename_all = "camelCase")]
pub enum StringOp {
    Is { value: String },
    IsNot { value: String },
    Contains { value: String },
    DoesNotContain { value: String },
    BeginsWith { value: String },
    DoesNotBeginWith { value: String },
    EndsWith { value: String },
    DoesNotEndWith { value: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operator", rename_all = "camelCase")]
pub enum Numeric<T> {
    Is { value: T },
    IsNot { value: T },
    GreaterThan { value: T },
    LessThan { value: T },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operator", rename_all = "camelCase")]
pub enum NumericNullable<T> {
    Is { value: T },
    IsNot { value: T },
    GreaterThan { value: T },
    LessThan { value: T },
    IsNull,
    IsNotNull,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operator", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DateOp {
    Before {
        date_time: DateTime<FixedOffset>,
    },
    After {
        date_time: DateTime<FixedOffset>,
    },
    /// ISO 8601 duration, like `P30D`.
    IsInTheLast {
        duration: String,
    },
    IsNotInTheLast {
        duration: String,
    },
    IsNull,
    IsNotNull,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operator", rename_all = "camelCase")]
pub enum BooleanOp {
    IsTrue,
    IsFalse,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AuthorMatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NotableEntityMatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PosterMatch {
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ThumbnailType>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BookCondition {
    AnyOf(Vec<BookCondition>),
    AllOf(Vec<BookCondition>),
    LibraryId(Equality<String>),
    ReadListId(Equality<String>),
    SeriesId(Equality<String>),
    Deleted(BooleanOp),
    OneShot(BooleanOp),
    Title(StringOp),
    ReleaseDate(DateOp),
    NumberSort(Numeric<f32>),
    Tag(EqualityNullable<String>),
    ReadStatus(Equality<ReadStatus>),
    MediaStatus(Equality<MediaStatus>),
    MediaProfile(Equality<MediaProfile>),
    Author(Equality<AuthorMatch>),
    NotableEntity(Equality<NotableEntityMatch>),
    Poster(Equality<PosterMatch>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SeriesCondition {
    AnyOf(Vec<SeriesCondition>),
    AllOf(Vec<SeriesCondition>),
    LibraryId(Equality<String>),
    CollectionId(Equality<String>),
    Deleted(BooleanOp),
    Complete(BooleanOp),
    OneShot(BooleanOp),
    Title(StringOp),
    TitleSort(StringOp),
    ReleaseDate(DateOp),
    Tag(EqualityNullable<String>),
    SharingLabel(EqualityNullable<String>),
    Publisher(Equality<String>),
    Language(Equality<String>),
    Genre(EqualityNullable<String>),
    AgeRating(NumericNullable<i32>),
    ReadStatus(Equality<ReadStatus>),
    SeriesStatus(Equality<SeriesStatus>),
    Author(Equality<AuthorMatch>),
    NotableEntity(Equality<NotableEntityMatch>),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct BookSearch {
    pub condition: Option<BookCondition>,
    pub full_text_search: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchField {
    Title,
    TitleSort,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SeriesSearch {
    pub condition: Option<SeriesCondition>,
    pub full_text_search: Option<String>,
    /// Deprecated upstream, only for the `search_regex` parameter.
    #[serde(skip)]
    pub regex_search: Option<(String, SearchField)>,
}

/// What the current user is allowed to see.
#[derive(Clone, Debug, Default)]
pub struct SearchContext {
    pub user_id: Option<String>,
    pub restrictions: ContentRestrictions,
    pub library_ids: Option<Vec<String>>,
}

impl SearchContext {
    pub fn new(user: &KomgaUser) -> Self {
        SearchContext {
            user_id: Some(user.id.clone()),
            restrictions: user.restrictions.clone(),
            library_ids: user.authorized_library_ids(None),
        }
    }

    pub fn empty() -> Self {
        Self::default()
    }

    pub fn anonymous() -> Self {
        SearchContext {
            user_id: Some("UNUSED".to_string()),
            ..Self::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_is_the_same_as_upstream() {
        let json = r#"{"condition":{"allOf":[{"anyOf":[{"title":{"operator":"beginsWith","value":"a"}},{"tag":{"operator":"isNull"}}]},{"releaseDate":{"operator":"isInTheLast","duration":"P30D"}},{"deleted":{"operator":"isFalse"}},{"poster":{"operator":"is","value":{"type":"GENERATED"}}},{"numberSort":{"operator":"greaterThan","value":2.5}}]},"fullTextSearch":"x"}"#;
        let search: BookSearch = serde_json::from_str(json).unwrap();
        assert_eq!(serde_json::to_string(&search).unwrap(), json);
    }
}
