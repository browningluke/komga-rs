//! Ports `HistoricalEventDao.kt` and `HistoricalEventDtoDao.kt`.
use super::{children, take_children};
use crate::connection::{Conn, Result};
use crate::sql;
use indexmap::IndexMap;
use komga_core::model::HistoricalEvent;
use komga_core::page::{Page, Pageable};
use sea_query::Expr;

pub async fn insert(c: &mut Conn, event: &HistoricalEvent) -> Result<()> {
    c.execute(&sql::insert(
        "historical_event",
        vec![
            ("id", event.id.as_str().into()),
            ("type", event.kind.as_str().into()),
            ("book_id", event.book_id.clone().into()),
            ("series_id", event.series_id.clone().into()),
            ("timestamp", event.timestamp.into()),
        ],
    ))
    .await?;
    let rows = event
        .properties
        .iter()
        .map(|(k, v)| [event.id.as_str().into(), k.as_str().into(), v.as_str().into()]);
    c.insert_all("historical_event_properties", ["id", "key", "value"], rows)
        .await
}

pub async fn find_all(c: &mut Conn, pageable: &Pageable) -> Result<Page<HistoricalEvent>> {
    let mut query = sql::select_all("historical_event");
    let sorted = sql::sort_by(&mut query, &pageable.sort, |p| {
        Some(Expr::col(match p {
            "type" => "type",
            "bookId" => "book_id",
            "seriesId" => "series_id",
            "timestamp" => "timestamp",
            _ => return None,
        }))
    });
    sql::tie_breaker(&mut query, c.dialect(), Expr::col("id"));
    let mut page = c
        .fetch_page(query, pageable, sorted, |r| {
            Ok(HistoricalEvent {
                id: r.get("id")?,
                kind: r.get("type")?,
                book_id: r.get("book_id")?,
                series_id: r.get("series_id")?,
                properties: IndexMap::new(),
                timestamp: r.get("timestamp")?,
            })
        })
        .await?;
    for events in page.content.chunks_mut(1000) {
        let ids: Vec<String> = events.iter().map(|e| e.id.clone()).collect();
        let mut properties = children(c, "historical_event_properties", "id", &ids).await?;
        for event in events {
            event.properties = take_children(&mut properties, &event.id, |r| Ok((r.get("key")?, r.get("value")?)))?;
        }
    }
    Ok(page)
}
