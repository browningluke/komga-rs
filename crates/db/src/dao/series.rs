//! Ports `SeriesDao.kt`.
use super::{count_by_library, delete_all as delete_all_from, delete_eq, delete_in};
use crate::connection::{Conn, Dialect, Result, Row};
use crate::required_join::join_series;
use crate::series_search_helper;
use crate::sql::{self, Fields, col};
use crate::temp_table::TempTable;
use komga_core::model::{Series, now};
use komga_core::page::{Page, Pageable};
use komga_core::search::{SearchContext, SeriesCondition};
use sea_query::{Asterisk, Expr, ExprTrait, JoinType, Order, Query, SelectStatement};
use std::collections::HashMap;

async fn fetch(c: &mut Conn, query: &SelectStatement) -> Result<Vec<Series>> {
    c.fetch_all(query).await?.iter().map(to_domain).collect()
}

pub async fn find_all(c: &mut Conn) -> Result<Vec<Series>> {
    fetch(c, &sql::select_all("series")).await
}

pub async fn find_by_id_or_null(c: &mut Conn, series_id: &str) -> Result<Option<Series>> {
    let query = sql::select_all("series")
        .and_where(Expr::col("id").eq(series_id))
        .take();
    c.fetch_optional(&query).await?.as_ref().map(to_domain).transpose()
}

pub async fn find_all_by_library_id(c: &mut Conn, library_id: &str) -> Result<Vec<Series>> {
    let query = sql::select_all("series")
        .and_where(Expr::col("library_id").eq(library_id))
        .take();
    fetch(c, &query).await
}

pub async fn find_all_not_deleted_by_library_id_and_url_not_in(
    c: &mut Conn,
    library_id: &str,
    urls: &[String],
) -> Result<Vec<Series>> {
    let temp = TempTable::new(c.dialect(), urls);
    let query = sql::select_all("series")
        .and_where(Expr::col("library_id").eq(library_id))
        .and_where(Expr::col("deleted_date").is_null())
        .and_where(Expr::col("url").not_in_subquery(temp.select()))
        .take();
    let series = fetch(c, &query).await?;
    Ok(series)
}

pub async fn find_not_deleted_by_library_id_and_url_or_null(
    c: &mut Conn,
    library_id: &str,
    url: &str,
) -> Result<Option<Series>> {
    let query = sql::select_all("series")
        .and_where(Expr::col("library_id").eq(library_id))
        .and_where(Expr::col("url").eq(url))
        .and_where(Expr::col("deleted_date").is_null())
        .order_by("last_modified_date", Order::Desc)
        .limit(1)
        .take();
    c.fetch_optional(&query).await?.as_ref().map(to_domain).transpose()
}

pub async fn find_all_by_title_containing(c: &mut Conn, title: &str) -> Result<Vec<Series>> {
    let matches = sql::contains_ignore_case(col("series_metadata", "title"), title, c.dialect());
    let query = Query::select()
        .distinct()
        .column(("series", Asterisk))
        .from("series")
        .left_join(
            "series_metadata",
            col("series", "id").eq(col("series_metadata", "series_id")),
        )
        .and_where(matches)
        .take();
    fetch(c, &query).await
}

/// Series which match a condition, and that the user can see. Like in the original, the requested sort is ignored.
pub async fn find_all_by_condition(
    c: &mut Conn,
    search_condition: Option<&SeriesCondition>,
    context: &SearchContext,
    pageable: &Pageable,
) -> Result<Page<Series>> {
    let (condition, joins) = series_search_helper::to_condition(search_condition, context, c.dialect());
    let mut query = Query::select().column(("series", Asterisk)).from("series").take();
    join_series(&mut query, &joins, JoinType::InnerJoin);
    query.cond_where(condition);
    sql::tie_breaker(&mut query, c.dialect(), col("series", "id"));
    c.fetch_page(query, pageable, false, to_domain).await
}

pub async fn get_library_id(c: &mut Conn, series_id: &str) -> Result<Option<String>> {
    let query = Query::select()
        .column("library_id")
        .from("series")
        .and_where(Expr::col("id").eq(series_id))
        .take();
    Ok(c.fetch_column(&query).await?.pop())
}

pub async fn find_all_ids_by_library_id(c: &mut Conn, library_id: &str) -> Result<Vec<String>> {
    let query = Query::select()
        .column("id")
        .from("series")
        .and_where(Expr::col("library_id").eq(library_id))
        .take();
    c.fetch_column(&query).await
}

fn fields(s: &Series, dialect: Dialect) -> Fields {
    vec![
        ("name", s.name.as_str().into()),
        ("url", s.url.as_str().into()),
        ("file_last_modified", sql::file_date(s.file_last_modified, dialect)),
        ("library_id", s.library_id.as_str().into()),
        ("deleted_date", s.deleted_date.into()),
        ("oneshot", s.oneshot.into()),
    ]
}

/// The number of books is only set by [`update`].
pub async fn insert(c: &mut Conn, series: &Series) -> Result<()> {
    let mut values = fields(series, c.dialect());
    values.push(("id", series.id.as_str().into()));
    c.execute(&sql::insert("series", values)).await?;
    Ok(())
}

pub async fn update(c: &mut Conn, series: &Series, update_modified_time: bool) -> Result<()> {
    let mut values = fields(series, c.dialect());
    values.push(("book_count", series.book_count.into()));
    if update_modified_time {
        values.push(("last_modified_date", now().into()));
    }
    c.execute(sql::update("series", values).and_where(Expr::col("id").eq(series.id.as_str())))
        .await?;
    Ok(())
}

pub async fn delete(c: &mut Conn, series_id: &str) -> Result<()> {
    delete_eq(c, &["series"], "id", series_id).await
}

pub async fn delete_by_ids(c: &mut Conn, series_ids: &[String]) -> Result<()> {
    delete_in(c, &["series"], "id", series_ids).await
}

pub async fn delete_all(c: &mut Conn) -> Result<()> {
    delete_all_from(c, &["series"]).await
}

pub async fn count(c: &mut Conn) -> Result<i64> {
    c.count(sql::select_all("series")).await
}

pub async fn count_grouped_by_library_id(c: &mut Conn) -> Result<HashMap<String, i64>> {
    count_by_library(c, "series", "id").await
}

pub(crate) fn to_domain(r: &Row) -> Result<Series> {
    Ok(Series {
        id: r.get("id")?,
        name: r.get("name")?,
        url: r.get("url")?,
        file_last_modified: r.get("file_last_modified")?,
        library_id: r.get("library_id")?,
        book_count: r.get("book_count")?,
        deleted_date: r.get("deleted_date")?,
        oneshot: r.get("oneshot")?,
        created_date: r.get("created_date")?,
        last_modified_date: r.get("last_modified_date")?,
    })
}
