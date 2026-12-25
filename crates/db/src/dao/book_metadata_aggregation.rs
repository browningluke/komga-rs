//! Ports `BookMetadataAggregationDao.kt`.
use super::book_metadata::{author, notable_entity};
use super::{children, delete_eq, delete_in, take_children};
use crate::connection::{Conn, Result};
use crate::sql::{self, Fields};
use komga_core::model::{BookMetadataAggregation, now};
use sea_query::{Expr, ExprTrait};

const CHILDREN: [&str; 3] = [
    "book_metadata_aggregation_author",
    "book_metadata_aggregation_notable_entities",
    "book_metadata_aggregation_tag",
];
const TABLE: &str = "book_metadata_aggregation";

pub async fn find_by_id(c: &mut Conn, series_id: &str) -> Result<BookMetadataAggregation> {
    let metadata = find_by_id_or_null(c, series_id).await?;
    metadata.ok_or(sqlx::Error::RowNotFound.into())
}

pub async fn find_by_id_or_null(c: &mut Conn, series_id: &str) -> Result<Option<BookMetadataAggregation>> {
    let query = sql::select_all(TABLE)
        .and_where(Expr::col("series_id").eq(series_id))
        .take();
    let Some(r) = c.fetch_optional(&query).await? else {
        return Ok(None);
    };
    let ids = [series_id.to_string()];
    let [authors, entities, tags] = CHILDREN;
    let mut authors = children(c, authors, "series_id", &ids).await?;
    let mut entities = children(c, entities, "series_id", &ids).await?;
    let mut tags = children(c, tags, "series_id", &ids).await?;
    Ok(Some(BookMetadataAggregation {
        series_id: r.get("series_id")?,
        authors: take_children(&mut authors, series_id, author)?,
        notable_entities: take_children(&mut entities, series_id, notable_entity)?,
        tags: take_children(&mut tags, series_id, |r| r.get("tag"))?,
        release_date: r.get("release_date")?,
        summary: r.get("summary")?,
        summary_number: r.get("summary_number")?,
        created_date: r.get("created_date")?,
        last_modified_date: r.get("last_modified_date")?,
    }))
}

fn fields(m: &BookMetadataAggregation) -> Fields {
    vec![
        ("release_date", m.release_date.into()),
        ("summary", m.summary.as_str().into()),
        ("summary_number", m.summary_number.as_str().into()),
    ]
}

pub async fn insert(c: &mut Conn, metadata: &BookMetadataAggregation) -> Result<()> {
    let mut values = fields(metadata);
    values.push(("series_id", metadata.series_id.as_str().into()));
    c.execute(&sql::insert(TABLE, values)).await?;
    insert_children(c, metadata).await
}

pub async fn update(c: &mut Conn, metadata: &BookMetadataAggregation) -> Result<()> {
    let mut values = fields(metadata);
    values.push(("last_modified_date", now().into()));
    c.execute(sql::update(TABLE, values).and_where(Expr::col("series_id").eq(metadata.series_id.as_str())))
        .await?;
    delete_eq(c, &CHILDREN, "series_id", &metadata.series_id).await?;
    insert_children(c, metadata).await
}

async fn insert_children(c: &mut Conn, m: &BookMetadataAggregation) -> Result<()> {
    let id = m.series_id.as_str();
    let [authors, entities, tags] = CHILDREN;
    let rows = m
        .authors
        .iter()
        .map(|a| [id.into(), a.name.as_str().into(), a.role.as_str().into()]);
    c.insert_all(authors, ["series_id", "name", "role"], rows).await?;
    let rows = m
        .notable_entities
        .iter()
        .map(|e| [id.into(), e.kind.as_str().into(), e.name.as_str().into()]);
    c.insert_all(entities, ["series_id", "kind", "name"], rows).await?;
    let rows = m.tags.iter().map(|t| [id.into(), t.as_str().into()]);
    c.insert_all(tags, ["series_id", "tag"], rows).await
}

pub async fn delete(c: &mut Conn, series_id: &str) -> Result<()> {
    delete_eq(c, &CHILDREN, "series_id", series_id).await?;
    delete_eq(c, &[TABLE], "series_id", series_id).await
}

pub async fn delete_by_series_ids(c: &mut Conn, series_ids: &[String]) -> Result<()> {
    let [authors, entities, tags] = CHILDREN;
    delete_in(c, &[authors, entities, tags, TABLE], "series_id", series_ids).await
}

pub async fn count(c: &mut Conn) -> Result<i64> {
    c.count(sql::select_all(TABLE)).await
}
