//! Search conditions, as received by the API. Ports `SearchCondition.kt`, `SearchOperator.kt`, and `SearchContext.kt`.
use crate::model::{
    ContentRestrictions, KomgaUser, MediaProfile, MediaStatus, ReadStatus, SeriesStatus, ThumbnailType,
};
use chrono::{DateTime, FixedOffset};
use regex::Regex;
use serde::de::Error;
use serde::{Deserialize, Deserializer, Serialize};
use std::str::FromStr;
use std::sync::LazyLock;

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

/// Numbers which are read like Jackson does: also from text, and without decimals for integers.
pub trait LenientNumber: FromStr {
    fn from_f64(value: f64) -> Self;
}

impl LenientNumber for f32 {
    fn from_f64(value: f64) -> Self {
        value as f32
    }
}

impl LenientNumber for i32 {
    fn from_f64(value: f64) -> Self {
        value as i32
    }
}

fn number<'de, D: Deserializer<'de>, T: LenientNumber>(deserializer: D) -> Result<T, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Value {
        Number(f64),
        Text(String),
    }
    match Value::deserialize(deserializer)? {
        Value::Number(value) => Ok(T::from_f64(value)),
        Value::Text(text) => {
            let invalid = || D::Error::custom(format!("not a valid number: \"{text}\""));
            text.trim().parse().map_err(|_| invalid())
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(bound(deserialize = "T: LenientNumber"))]
#[serde(tag = "operator", rename_all = "camelCase")]
pub enum Numeric<T> {
    Is {
        #[serde(deserialize_with = "number")]
        value: T,
    },
    IsNot {
        #[serde(deserialize_with = "number")]
        value: T,
    },
    GreaterThan {
        #[serde(deserialize_with = "number")]
        value: T,
    },
    LessThan {
        #[serde(deserialize_with = "number")]
        value: T,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(bound(deserialize = "T: LenientNumber"))]
#[serde(tag = "operator", rename_all = "camelCase")]
pub enum NumericNullable<T> {
    Is {
        #[serde(deserialize_with = "number")]
        value: T,
    },
    IsNot {
        #[serde(deserialize_with = "number")]
        value: T,
    },
    GreaterThan {
        #[serde(deserialize_with = "number")]
        value: T,
    },
    LessThan {
        #[serde(deserialize_with = "number")]
        value: T,
    },
    IsNull,
    IsNotNull,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operator", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DateOp {
    Before { date_time: DateTime<FixedOffset> },
    After { date_time: DateTime<FixedOffset> },
    IsInTheLast { duration: IsoDuration },
    IsNotInTheLast { duration: IsoDuration },
    IsNull,
    IsNotNull,
}

/// ISO 8601 duration, like `P30D`, with the syntax of `java.time.Duration`: days, hours, minutes, and seconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct IsoDuration {
    text: String,
    /// Full days.
    pub days: i64,
}

impl TryFrom<String> for IsoDuration {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        static DURATION: LazyLock<Regex> = LazyLock::new(|| {
            let time = r"(?:([-+]?[0-9]+)H)?(?:([-+]?[0-9]+)M)?(?:([-+]?[0-9]+)(?:[.,][0-9]{0,9})?S)?";
            Regex::new(&format!(r"(?i)^([-+]?)P(?:([-+]?[0-9]+)D)?(T{time})?$")).expect("constant")
        });
        let invalid = || format!("invalid duration: {text}");
        let captures = DURATION.captures(&text).ok_or_else(invalid)?;
        let is_empty = |i| captures.get(i).is_none_or(|m| m.as_str().eq_ignore_ascii_case("t"));
        if (captures.get(2).is_none() && is_empty(3)) || (captures.get(3).is_some() && is_empty(3)) {
            return Err(invalid());
        }
        let mut seconds = 0i64;
        for (i, unit) in [(2, 86400), (4, 3600), (5, 60), (6, 1)] {
            if let Some(n) = captures.get(i) {
                let n: i64 = n.as_str().parse().map_err(|_| invalid())?;
                let part = n.checked_mul(unit).ok_or_else(invalid)?;
                seconds = seconds.checked_add(part).ok_or_else(invalid)?;
            }
        }
        let sign = if &captures[1] == "-" { -1 } else { 1 };
        let days = seconds / 86400 * sign;
        Ok(IsoDuration { text, days })
    }
}

impl From<IsoDuration> for String {
    fn from(d: IsoDuration) -> Self {
        d.text
    }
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
    fn durations() {
        let days = |s: &str| IsoDuration::try_from(s.to_string()).ok().map(|d| d.days);
        for (text, expected) in [
            ("P30D", Some(30)),
            ("p1dt23h", Some(1)),
            ("PT720H", Some(30)),
            ("P1DT24H0M0.5S", Some(2)),
            ("-P2D", Some(-2)),
            ("P-2D", Some(-2)),
            ("P", None),
            ("PT", None),
            ("P1DT", None),
            ("P1M", None),
            ("30", None),
            ("P99999999999999999999D", None),
        ] {
            assert_eq!(days(text), expected, "{text}");
        }
    }

    #[test]
    fn numbers_are_read_like_jackson_does() {
        let sort = |value: &str| {
            let json = format!(r#"{{"operator":"is","value":{value}}}"#);
            serde_json::from_str::<Numeric<f32>>(&json).ok()
        };
        for value in ["2", "2.0", "\"2\"", "\" 2.0 \""] {
            assert_eq!(sort(value), Some(Numeric::Is { value: 2.0 }), "{value}");
        }
        assert!(sort("null").is_none() && sort("\"x\"").is_none());
        let rating = |value: &str| {
            let json = format!(r#"{{"operator":"greaterThan","value":{value}}}"#);
            serde_json::from_str::<NumericNullable<i32>>(&json).ok()
        };
        for value in ["1", "1.5", "\"1\""] {
            assert_eq!(
                rating(value),
                Some(NumericNullable::GreaterThan { value: 1 }),
                "{value}"
            );
        }
        assert!(rating("\"1.5\"").is_none());
    }

    #[test]
    fn json_is_the_same_as_upstream() {
        let json = r#"{"condition":{"allOf":[{"anyOf":[{"title":{"operator":"beginsWith","value":"a"}},{"tag":{"operator":"isNull"}}]},{"releaseDate":{"operator":"isInTheLast","duration":"P30D"}},{"deleted":{"operator":"isFalse"}},{"poster":{"operator":"is","value":{"type":"GENERATED"}}},{"numberSort":{"operator":"greaterThan","value":2.5}}]},"fullTextSearch":"x"}"#;
        let search: BookSearch = serde_json::from_str(json).unwrap();
        assert_eq!(serde_json::to_string(&search).unwrap(), json);
    }
}
