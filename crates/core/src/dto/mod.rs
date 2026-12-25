//! Objects of the API. Ports `interfaces/api/rest/dto` and `interfaces/api/kobo/dto`.
//!
//! The order of the fields is the order in the JSON. Dates are UTC.
mod book;
mod collection;
pub mod kobo;
mod read_progress;
mod series;

pub use book::*;
pub use collection::*;
pub use read_progress::*;
pub use series::*;

use crate::model::{AlternateTitle, Author, NotableEntity, WebLink};
use serde::Serialize;

// these have the same fields as the entities
pub type AuthorDto = Author;
pub type NotableEntityDto = NotableEntity;
pub type WebLinkDto = WebLink;
pub type AlternateTitleDto = AlternateTitle;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct GroupCountDto {
    pub group: String,
    pub count: i64,
}

/// `yyyy-MM-dd'T'HH:mm:ss'Z'`
pub mod date_time {
    use chrono::NaiveDateTime;
    use serde::Serializer;

    pub fn serialize<S: Serializer>(date: &NaiveDateTime, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&date.format("%Y-%m-%dT%H:%M:%SZ"))
    }
}

/// Same as `ZonedDateTime` in UTC: the fraction of the seconds only has the digits it needs.
pub mod zoned_date_time {
    use chrono::{DateTime, Timelike, Utc};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(date: &DateTime<Utc>, s: S) -> Result<S::Ok, S::Error> {
        let seconds = date.format("%Y-%m-%dT%H:%M:%S");
        match date.nanosecond() {
            0 => s.collect_str(&format_args!("{seconds}Z")),
            nanos => {
                let nanos = format!("{nanos:09}");
                s.collect_str(&format_args!("{seconds}.{}Z", nanos.trim_end_matches('0')))
            }
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<DateTime<Utc>, D::Error> {
        DateTime::deserialize(d)
    }

    /// Same, for optional dates.
    pub mod option {
        use super::*;

        pub fn serialize<S: Serializer>(date: &Option<DateTime<Utc>>, s: S) -> Result<S::Ok, S::Error> {
            match date {
                Some(date) => super::serialize(date, s),
                None => s.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<DateTime<Utc>>, D::Error> {
            Option::deserialize(d)
        }
    }
}

#[cfg(test)]
mod tests;
