use super::now;
use crate::named_enum;
use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};

named_enum!(ReadStatus { Unread = "UNREAD", Read = "READ", InProgress = "IN_PROGRESS" });

/// Locator of the Readium architecture. Empty values are not serialized.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct R2Locator {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub href: String,
    #[serde(rename = "type", default, skip_serializing_if = "String::is_empty")]
    pub media_type: String,
    #[serde(default, skip_serializing_if = "none_or_empty")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locations: Option<R2Location>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<R2Text>,
    /// Maps the locator to a koboSpan. Specific to Komga.
    #[serde(default, skip_serializing_if = "none_or_empty")]
    pub kobo_span: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct R2Location {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fragments: Vec<String>,
    /// Progression in the resource, between 0 and 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progression: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<i32>,
    /// Progression in the publication, between 0 and 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_progression: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct R2Text {
    #[serde(default, skip_serializing_if = "none_or_empty")]
    pub after: Option<String>,
    #[serde(default, skip_serializing_if = "none_or_empty")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "none_or_empty")]
    pub highlight: Option<String>,
}

fn none_or_empty(s: &Option<String>) -> bool {
    s.as_deref().is_none_or(str::is_empty)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct R2Device {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct R2Progression {
    #[serde(serialize_with = "utc")]
    pub modified: chrono::DateTime<chrono::FixedOffset>,
    pub device: R2Device,
    pub locator: R2Locator,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReadProgress {
    pub book_id: String,
    pub user_id: String,
    pub page: i32,
    pub completed: bool,
    /// UTC.
    pub read_date: NaiveDateTime,
    pub device_id: String,
    pub device_name: String,
    pub locator: Option<R2Locator>,
    pub created_date: NaiveDateTime,
    pub last_modified_date: NaiveDateTime,
}

impl ReadProgress {
    pub fn new(book_id: impl Into<String>, user_id: impl Into<String>, page: i32, completed: bool) -> Self {
        let now = now();
        ReadProgress {
            book_id: book_id.into(),
            user_id: user_id.into(),
            page,
            completed,
            read_date: now,
            device_id: String::new(),
            device_name: String::new(),
            locator: None,
            created_date: now,
            last_modified_date: now,
        }
    }
}

fn utc<S: serde::Serializer>(date: &chrono::DateTime<chrono::FixedOffset>, s: S) -> Result<S::Ok, S::Error> {
    crate::dto::zoned_date_time::serialize(&date.to_utc(), s)
}

impl From<ReadProgress> for R2Progression {
    /// The original can't read a locator which was stored without an address or a type, like the ones of comics.
    fn from(p: ReadProgress) -> Self {
        let is_complete = |l: &R2Locator| !l.href.is_empty() && !l.media_type.is_empty();
        R2Progression {
            modified: p.read_date.and_utc().fixed_offset(),
            device: R2Device {
                id: p.device_id,
                name: p.device_name,
            },
            locator: p.locator.filter(is_complete).unwrap_or_default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progression_of_a_read_progress() {
        let json = |locator: R2Locator| {
            let progress = ReadProgress {
                read_date: "2024-03-01T10:20:30.5".parse().unwrap(),
                locator: Some(locator),
                ..ReadProgress::new("book", "user", 1, false)
            };
            serde_json::to_string(&R2Progression::from(progress)).unwrap()
        };
        let start = r#"{"modified":"2024-03-01T10:20:30.5Z","device":{"id":"","name":""},"locator":"#;
        let complete = R2Locator {
            href: "a.html".into(),
            media_type: "text/html".into(),
            ..Default::default()
        };
        assert_eq!(
            json(complete.clone()),
            format!(r#"{start}{{"href":"a.html","type":"text/html"}}}}"#)
        );
        let without_address = R2Locator {
            href: String::new(),
            ..complete
        };
        assert_eq!(json(without_address), format!("{start}{{}}}}"));
    }
}
