use super::date_time;
use crate::model::{ReadList, SeriesCollection};
use chrono::NaiveDateTime;
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionDto {
    pub id: String,
    pub name: String,
    pub ordered: bool,
    pub series_ids: Vec<String>,
    #[serde(with = "date_time")]
    pub created_date: NaiveDateTime,
    #[serde(with = "date_time")]
    pub last_modified_date: NaiveDateTime,
    pub filtered: bool,
}

impl From<SeriesCollection> for CollectionDto {
    fn from(c: SeriesCollection) -> Self {
        CollectionDto {
            id: c.id,
            name: c.name,
            ordered: c.ordered,
            series_ids: c.series_ids,
            created_date: c.created_date,
            last_modified_date: c.last_modified_date,
            filtered: c.filtered,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadListDto {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub ordered: bool,
    pub book_ids: Vec<String>,
    #[serde(with = "date_time")]
    pub created_date: NaiveDateTime,
    #[serde(with = "date_time")]
    pub last_modified_date: NaiveDateTime,
    pub filtered: bool,
}

impl From<ReadList> for ReadListDto {
    fn from(r: ReadList) -> Self {
        ReadListDto {
            id: r.id,
            name: r.name,
            summary: r.summary,
            ordered: r.ordered,
            book_ids: r.book_ids.into_values().collect(),
            created_date: r.created_date,
            last_modified_date: r.last_modified_date,
            filtered: r.filtered,
        }
    }
}
