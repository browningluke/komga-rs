use super::now;
use crate::tsid;
use chrono::{NaiveDate, NaiveDateTime};
use indexmap::IndexSet;
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq)]
pub struct SeriesCollection {
    pub id: String,
    pub name: String,
    /// Ordered manually.
    pub ordered: bool,
    pub series_ids: Vec<String>,
    pub created_date: NaiveDateTime,
    pub last_modified_date: NaiveDateTime,
    /// Some series are not visible, and were removed.
    pub filtered: bool,
}

impl SeriesCollection {
    pub fn new(name: impl Into<String>) -> Self {
        let now = now();
        SeriesCollection {
            id: tsid::new_id(),
            name: name.into(),
            ordered: false,
            series_ids: vec![],
            created_date: now,
            last_modified_date: now,
            filtered: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReadList {
    pub id: String,
    pub name: String,
    pub summary: String,
    /// Ordered manually.
    pub ordered: bool,
    pub book_ids: BTreeMap<i32, String>,
    pub created_date: NaiveDateTime,
    pub last_modified_date: NaiveDateTime,
    /// Some books are not visible, and were removed.
    pub filtered: bool,
}

impl ReadList {
    pub fn new(name: impl Into<String>) -> Self {
        let now = now();
        ReadList {
            id: tsid::new_id(),
            name: name.into(),
            summary: String::new(),
            ordered: true,
            book_ids: BTreeMap::new(),
            created_date: now,
            last_modified_date: now,
            filtered: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReadListRequest {
    pub name: String,
    pub books: Vec<ReadListRequestBook>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadListRequestBook {
    pub series: IndexSet<String>,
    pub number: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReadListRequestMatch {
    pub name: String,
    pub name_error_code: String,
    pub requests: Vec<ReadListRequestBookMatches>,
    pub error_code: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReadListRequestBookMatches {
    pub request: ReadListRequestBook,
    pub matches: Vec<(ReadListRequestBookMatchSeries, Vec<ReadListRequestBookMatchBook>)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ReadListRequestBookMatchSeries {
    pub id: String,
    pub title: String,
    pub release_date: Option<NaiveDate>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReadListRequestBookMatchBook {
    pub id: String,
    pub number: String,
    pub title: String,
}
