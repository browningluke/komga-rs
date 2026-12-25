//! Ports `SeriesMetadataDao.kt`.
use super::book_metadata::web_link;
use super::{children, delete_eq, delete_in, take_children};
use crate::connection::{Conn, Result, Row};
use crate::sql::{self, Fields};
use komga_core::model::{AlternateTitle, SeriesMetadata, now};
use sea_query::{Expr, ExprTrait};

const CHILDREN: [&str; 5] = [
    "series_metadata_genre",
    "series_metadata_tag",
    "series_metadata_sharing",
    "series_metadata_link",
    "series_metadata_alternate_title",
];
const TABLE: &str = "series_metadata";

pub async fn find_by_id(c: &mut Conn, series_id: &str) -> Result<SeriesMetadata> {
    let metadata = find_by_id_or_null(c, series_id).await?;
    metadata.ok_or(sqlx::Error::RowNotFound.into())
}

pub async fn find_by_id_or_null(c: &mut Conn, series_id: &str) -> Result<Option<SeriesMetadata>> {
    let query = sql::select_all(TABLE)
        .and_where(Expr::col("series_id").eq(series_id))
        .take();
    let Some(row) = c.fetch_optional(&query).await? else {
        return Ok(None);
    };
    let ids = [series_id.to_string()];
    let [genres, tags, sharing, links, titles] = CHILDREN;
    let mut m = to_domain(&row)?;
    m.genres = take_children(&mut children(c, genres, "series_id", &ids).await?, series_id, |r| {
        r.get("genre")
    })?;
    m.tags = take_children(&mut children(c, tags, "series_id", &ids).await?, series_id, |r| {
        r.get("tag")
    })?;
    m.sharing_labels = take_children(&mut children(c, sharing, "series_id", &ids).await?, series_id, |r| {
        r.get("label")
    })?;
    m.links = take_children(&mut children(c, links, "series_id", &ids).await?, series_id, web_link)?;
    m.alternate_titles = take_children(&mut children(c, titles, "series_id", &ids).await?, series_id, |r| {
        Ok(AlternateTitle {
            label: r.get("label")?,
            title: r.get("title")?,
        })
    })?;
    Ok(Some(m.normalize()))
}

fn fields(m: &SeriesMetadata) -> Fields {
    vec![
        ("status", m.status.as_str().into()),
        ("title", m.title.as_str().into()),
        ("title_sort", m.title_sort.as_str().into()),
        ("summary", m.summary.as_str().into()),
        ("reading_direction", m.reading_direction.map(|r| r.as_str()).into()),
        ("publisher", m.publisher.as_str().into()),
        ("age_rating", m.age_rating.into()),
        ("language", m.language.as_str().into()),
        ("status_lock", m.status_lock.into()),
        ("title_lock", m.title_lock.into()),
        ("title_sort_lock", m.title_sort_lock.into()),
        ("summary_lock", m.summary_lock.into()),
        ("reading_direction_lock", m.reading_direction_lock.into()),
        ("publisher_lock", m.publisher_lock.into()),
        ("age_rating_lock", m.age_rating_lock.into()),
        ("language_lock", m.language_lock.into()),
        ("genres_lock", m.genres_lock.into()),
        ("tags_lock", m.tags_lock.into()),
        ("total_book_count", m.total_book_count.into()),
        ("total_book_count_lock", m.total_book_count_lock.into()),
        ("sharing_labels_lock", m.sharing_labels_lock.into()),
        ("links_lock", m.links_lock.into()),
        ("alternate_titles_lock", m.alternate_titles_lock.into()),
    ]
}

pub async fn insert(c: &mut Conn, metadata: &SeriesMetadata) -> Result<()> {
    let mut values = fields(metadata);
    values.push(("series_id", metadata.series_id.as_str().into()));
    c.execute(&sql::insert(TABLE, values)).await?;
    insert_children(c, metadata).await
}

pub async fn update(c: &mut Conn, metadata: &SeriesMetadata) -> Result<()> {
    let mut values = fields(metadata);
    values.push(("last_modified_date", now().into()));
    c.execute(sql::update(TABLE, values).and_where(Expr::col("series_id").eq(metadata.series_id.as_str())))
        .await?;
    delete_eq(c, &CHILDREN, "series_id", &metadata.series_id).await?;
    insert_children(c, metadata).await
}

async fn insert_children(c: &mut Conn, m: &SeriesMetadata) -> Result<()> {
    let id = m.series_id.as_str();
    let [genres, tags, sharing, links, titles] = CHILDREN;
    for (table, column, values) in [
        (genres, "genre", &m.genres),
        (tags, "tag", &m.tags),
        (sharing, "label", &m.sharing_labels),
    ] {
        let rows = values.iter().map(|v| [id.into(), v.as_str().into()]);
        c.insert_all(table, ["series_id", column], rows).await?;
    }
    let rows = m
        .links
        .iter()
        .map(|l| [id.into(), l.label.as_str().into(), l.url.as_str().into()]);
    c.insert_all(links, ["series_id", "label", "url"], rows).await?;
    let rows = m
        .alternate_titles
        .iter()
        .map(|t| [id.into(), t.label.as_str().into(), t.title.as_str().into()]);
    c.insert_all(titles, ["series_id", "label", "title"], rows).await
}

pub async fn delete(c: &mut Conn, series_id: &str) -> Result<()> {
    delete_eq(c, &CHILDREN, "series_id", series_id).await?;
    delete_eq(c, &[TABLE], "series_id", series_id).await
}

pub async fn delete_by_series_ids(c: &mut Conn, series_ids: &[String]) -> Result<()> {
    let [genres, tags, sharing, links, titles] = CHILDREN;
    let tables = [genres, tags, sharing, links, titles, TABLE];
    delete_in(c, &tables, "series_id", series_ids).await
}

pub async fn count(c: &mut Conn) -> Result<i64> {
    c.count(sql::select_all(TABLE)).await
}

/// Without the values from other tables.
fn to_domain(r: &Row) -> Result<SeriesMetadata> {
    Ok(SeriesMetadata {
        series_id: r.get("series_id")?,
        status: r.parse("status")?,
        title: r.get("title")?,
        title_sort: r.get("title_sort")?,
        summary: r.get("summary")?,
        reading_direction: r.parse_opt("reading_direction")?,
        publisher: r.get("publisher")?,
        age_rating: r.get("age_rating")?,
        language: r.get("language")?,
        genres: Default::default(),
        tags: Default::default(),
        total_book_count: r.get("total_book_count")?,
        sharing_labels: Default::default(),
        links: vec![],
        alternate_titles: vec![],
        status_lock: r.get("status_lock")?,
        title_lock: r.get("title_lock")?,
        title_sort_lock: r.get("title_sort_lock")?,
        summary_lock: r.get("summary_lock")?,
        reading_direction_lock: r.get("reading_direction_lock")?,
        publisher_lock: r.get("publisher_lock")?,
        age_rating_lock: r.get("age_rating_lock")?,
        language_lock: r.get("language_lock")?,
        genres_lock: r.get("genres_lock")?,
        tags_lock: r.get("tags_lock")?,
        total_book_count_lock: r.get("total_book_count_lock")?,
        sharing_labels_lock: r.get("sharing_labels_lock")?,
        links_lock: r.get("links_lock")?,
        alternate_titles_lock: r.get("alternate_titles_lock")?,
        created_date: r.get("created_date")?,
        last_modified_date: r.get("last_modified_date")?,
    })
}
