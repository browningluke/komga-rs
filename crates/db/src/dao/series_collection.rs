//! Ports `SeriesCollectionDao.kt`.
use super::{delete_all as delete_all_from, delete_eq, delete_in};
use crate::connection::{Conn, Result, Row};
use crate::sql::{self, col, unicode_3};
use crate::temp_table::TempTable;
use komga_core::model::{SeriesCollection, now};
use komga_core::page::{Page, Pageable};
use komga_core::search::SearchContext;
use sea_query::{Expr, ExprTrait, Order, Query, SelectStatement};
use std::collections::HashMap;

/// Joins the series of collections.
fn join_content(q: &mut SelectStatement, context: &SearchContext) {
    q.left_join("series", col("collection_series", "series_id").eq(col("series", "id")));
    if context.restrictions.is_restricted() {
        let on = col("collection_series", "series_id").eq(col("series_metadata", "series_id"));
        q.left_join("series_metadata", on);
        q.cond_where(sql::restrictions(&context.restrictions));
    }
    let library_ids = context.library_ids.as_ref();
    q.and_where_option(library_ids.map(|ids| col("series", "library_id").is_in(ids)));
}

/// Ids of the collections with at least one series that the user can see. `None` when there is nothing to filter.
///
/// Like in the original, empty collections are returned when the only restriction is an age to exclude.
fn select_visible(context: &SearchContext, belongs_to_library_ids: Option<&[String]>) -> Option<SelectStatement> {
    if belongs_to_library_ids.is_none() && context.library_ids.is_none() && !context.restrictions.is_restricted() {
        return None;
    }
    let mut q = Query::select().column(("collection", "id")).from("collection").take();
    q.left_join(
        "collection_series",
        col("collection", "id").eq(col("collection_series", "collection_id")),
    );
    join_content(&mut q, context);
    q.and_where_option(belongs_to_library_ids.map(|ids| col("series", "library_id").is_in(ids)));
    Some(q)
}

/// The original groups by all columns, which sorts by id.
fn select_base(context: &SearchContext, belongs_to_library_ids: Option<&[String]>) -> SelectStatement {
    let visible = select_visible(context, belongs_to_library_ids);
    sql::select_all("collection")
        .and_where_option(visible.map(|v| col("collection", "id").in_subquery(v)))
        .take()
}

fn by_id(q: &mut SelectStatement) -> &mut SelectStatement {
    q.order_by(("collection", "id"), Order::Asc)
}

/// Series that the user can't see are removed.
pub async fn find_by_id_or_null(
    c: &mut Conn,
    collection_id: &str,
    context: &SearchContext,
) -> Result<Option<SeriesCollection>> {
    let query = select_base(context, None)
        .and_where(col("collection", "id").eq(collection_id))
        .take();
    let rows = c.fetch_all(&query).await?;
    Ok(to_domain(c, &rows, context).await?.pop())
}

/// Collections with at least one series in the libraries of `belongs_to_library_ids`. Series that the user can't see are
/// removed.
///
/// `collection_ids` are the results of the full text search: `None` without a search, and sorted by relevance otherwise.
pub async fn find_all(
    c: &mut Conn,
    context: &SearchContext,
    pageable: &Pageable,
    belongs_to_library_ids: Option<&[String]>,
    collection_ids: Option<Vec<String>>,
) -> Result<Page<SeriesCollection>> {
    let dialect = c.dialect();
    let id = || col("collection", "id");
    let found = collection_ids.map(|ids| (!ids.is_empty(), TempTable::new(dialect, ids)));
    let mut query = select_base(context, belongs_to_library_ids);
    query.and_where_option(found.as_ref().map(|(_, ids)| id().in_subquery(ids.select())));
    let count = query.clone().clear_selects().expr(sql::count_all()).take();
    let mut sorted = false;
    for s in &pageable.sort {
        let order = if s.ascending { Order::Asc } else { Order::Desc };
        match (s.property.as_str(), &found) {
            ("relevance", Some((true, ids))) => sql::order_by_relevance(&mut query, ids, id(), order),
            ("name", _) => sql::order_by(&mut query, unicode_3(col("collection", "name"), dialect), order),
            ("createdDate", _) => sql::order_by(&mut query, col("collection", "created_date"), order),
            ("lastModifiedDate", _) => sql::order_by(&mut query, col("collection", "last_modified_date"), order),
            _ => continue,
        }
        sorted = true;
    }
    by_id(&mut query);
    let (rows, total) = c.fetch_page_rows(query, &count, pageable).await?;
    let collections = to_domain(c, &rows, context).await?;
    let total = total.unwrap_or(collections.len() as u64);
    Ok(Page::new(collections, pageable, total, sorted))
}

/// Collections which contain a series, if the user can see it. Series that the user can't see are removed.
pub async fn find_all_containing_series_id(
    c: &mut Conn,
    contains_series_id: &str,
    context: &SearchContext,
) -> Result<Vec<SeriesCollection>> {
    // like in the original, the library of the series itself is not checked
    let of_series = SearchContext {
        library_ids: None,
        ..context.clone()
    };
    let mut containing = Query::select()
        .column(("collection_series", "collection_id"))
        .from("collection_series")
        .take();
    join_content(&mut containing, &of_series);
    containing.and_where(col("collection_series", "series_id").eq(contains_series_id));
    let mut query = select_base(context, None);
    query.and_where(col("collection", "id").in_subquery(containing));
    let rows = c.fetch_all(by_id(&mut query)).await?;
    to_domain(c, &rows, context).await
}

pub async fn find_all_empty(c: &mut Conn) -> Result<Vec<SeriesCollection>> {
    let with_series = Query::select().column("collection_id").from("collection_series").take();
    let query = sql::select_all("collection")
        .and_where(Expr::col("id").not_in_subquery(with_series))
        .take();
    let rows = c.fetch_all(&query).await?;
    to_domain(c, &rows, &SearchContext::empty()).await
}

fn has_name(name: &str) -> SelectStatement {
    sql::select_all("collection")
        .and_where(sql::equal_ignore_case(col("collection", "name"), name))
        .take()
}

pub async fn find_by_name_or_null(c: &mut Conn, name: &str) -> Result<Option<SeriesCollection>> {
    let rows = c.fetch_all(by_id(&mut has_name(name)).limit(1)).await?;
    Ok(to_domain(c, &rows, &SearchContext::empty()).await?.pop())
}

pub async fn insert(c: &mut Conn, collection: &SeriesCollection) -> Result<()> {
    let mut values = fields(collection);
    values.push(("id", collection.id.as_str().into()));
    c.execute(&sql::insert("collection", values)).await?;
    insert_series(c, collection).await
}

pub async fn update(c: &mut Conn, collection: &SeriesCollection) -> Result<()> {
    let mut values = fields(collection);
    values.push(("last_modified_date", now().into()));
    c.execute(sql::update("collection", values).and_where(Expr::col("id").eq(collection.id.as_str())))
        .await?;
    delete_eq(c, &["collection_series"], "collection_id", &collection.id).await?;
    insert_series(c, collection).await
}

fn fields(s: &SeriesCollection) -> sql::Fields {
    vec![
        ("name", s.name.as_str().into()),
        ("ordered", s.ordered.into()),
        ("series_count", (s.series_ids.len() as i32).into()),
    ]
}

async fn insert_series(c: &mut Conn, collection: &SeriesCollection) -> Result<()> {
    let series = collection.series_ids.iter().enumerate();
    let rows = series.map(|(i, id)| [collection.id.as_str().into(), id.as_str().into(), (i as i32).into()]);
    c.insert_all("collection_series", ["collection_id", "series_id", "number"], rows)
        .await
}

pub async fn remove_series_from_all(c: &mut Conn, series_id: &str) -> Result<()> {
    delete_eq(c, &["collection_series"], "series_id", series_id).await
}

pub async fn remove_all_series_from_all(c: &mut Conn, series_ids: &[String]) -> Result<()> {
    delete_in(c, &["collection_series"], "series_id", series_ids).await
}

pub async fn delete(c: &mut Conn, collection_id: &str) -> Result<()> {
    delete_eq(c, &["collection_series"], "collection_id", collection_id).await?;
    delete_eq(c, &["collection"], "id", collection_id).await
}

pub async fn delete_by_ids(c: &mut Conn, collection_ids: &[String]) -> Result<()> {
    delete_in(c, &["collection_series"], "collection_id", collection_ids).await?;
    delete_in(c, &["collection"], "id", collection_ids).await
}

pub async fn delete_all(c: &mut Conn) -> Result<()> {
    delete_all_from(c, &["collection_series", "collection"]).await
}

pub async fn exists_by_name(c: &mut Conn, name: &str) -> Result<bool> {
    c.exists(has_name(name)).await
}

pub async fn count(c: &mut Conn) -> Result<i64> {
    c.count(sql::select_all("collection")).await
}

/// Loads the series that the user can see.
async fn to_domain(c: &mut Conn, rows: &[Row], context: &SearchContext) -> Result<Vec<SeriesCollection>> {
    let mut collections = Vec::with_capacity(rows.len());
    for rows in rows.chunks(super::CHILDREN_CHUNK) {
        let ids = rows.iter().map(|r| r.get("id")).collect::<Result<Vec<String>>>()?;
        let mut query = sql::select_all("collection_series")
            .and_where(col("collection_series", "collection_id").is_in(ids))
            .order_by(("collection_series", "number"), Order::Asc)
            .take();
        if context.library_ids.is_some() || context.restrictions.is_restricted() {
            join_content(&mut query, context);
        }
        let mut series: HashMap<String, Vec<String>> = HashMap::new();
        for r in c.fetch_all(&query).await? {
            let series_ids = series.entry(r.get("collection_id")?).or_default();
            series_ids.push(r.get("series_id")?);
        }
        for r in rows {
            let id: String = r.get("id")?;
            let series_ids = series.remove(&id).unwrap_or_default();
            collections.push(SeriesCollection {
                name: r.get("name")?,
                ordered: r.get("ordered")?,
                created_date: r.get("created_date")?,
                last_modified_date: r.as_read(r.get("last_modified_date")?),
                filtered: r.get::<i32>("series_count")? != series_ids.len() as i32,
                series_ids,
                id,
            });
        }
    }
    Ok(collections)
}
