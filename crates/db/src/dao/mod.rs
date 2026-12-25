//! Data access, one module per Kotlin DAO. Ports `infrastructure/jooq/main` and `infrastructure/jooq/tasks`.
//!
//! Functions which write in multiple tables need a transaction, see [`Db::begin`](crate::Db::begin).
//! Dates are UTC, see [`komga_core::model`].
pub mod authentication_activity;
pub mod book;
pub mod book_common;
pub mod book_dto;
pub mod book_metadata;
pub mod book_metadata_aggregation;
pub mod book_projection;
pub mod client_settings;
pub mod historical_event;
pub mod kobo_dto;
pub mod komga_user;
pub mod library;
pub mod media;
pub mod page_hash;
pub mod read_list;
pub mod read_list_request;
pub mod read_progress;
pub mod read_progress_dto;
pub mod referential;
pub mod series;
pub mod series_collection;
pub mod series_dto;
pub mod series_metadata;
pub mod server_settings;
pub mod session;
pub mod sidecar;
pub mod sync_point;
pub mod tasks;
pub mod thumbnail;

use crate::connection::{Conn, Result, Row};
use crate::sql::{self, col};
use crate::temp_table::TempTable;
use sea_query::{Expr, ExprTrait, Func, Query};
use std::collections::HashMap;

/// Deletes the rows of each table where the column has one of the values.
async fn delete_in(c: &mut Conn, tables: &[&'static str], column: &'static str, values: &[String]) -> Result<()> {
    let temp = TempTable::new(c.dialect(), values);
    for table in tables {
        c.execute(sql::delete(table).and_where(Expr::col(column).in_subquery(temp.select())))
            .await?;
    }
    Ok(())
}

/// Deletes the rows of each table where the column has the value.
async fn delete_eq(c: &mut Conn, tables: &[&'static str], column: &'static str, value: &str) -> Result<()> {
    for table in tables {
        c.execute(sql::delete(table).and_where(Expr::col(column).eq(value)))
            .await?;
    }
    Ok(())
}

async fn delete_all(c: &mut Conn, tables: &[&'static str]) -> Result<()> {
    for table in tables {
        c.execute(&sql::delete(table)).await?;
    }
    Ok(())
}

/// Number of parents whose children are loaded together.
const CHILDREN_CHUNK: usize = 1000;

/// Rows of a child table, grouped by parent.
async fn children(
    c: &mut Conn,
    table: &'static str,
    parent: &'static str,
    ids: &[String],
) -> Result<HashMap<String, Vec<Row>>> {
    let mut children: HashMap<String, Vec<Row>> = HashMap::new();
    let query = sql::select_all(table).and_where(Expr::col(parent).is_in(ids)).take();
    for row in c.fetch_all(&query).await? {
        children.entry(row.get(parent)?).or_default().push(row);
    }
    Ok(children)
}

/// Takes the rows of a parent, and converts them.
fn take_children<T, B: FromIterator<T>>(
    children: &mut HashMap<String, Vec<Row>>,
    id: &str,
    map: impl FnMut(&Row) -> Result<T>,
) -> Result<B> {
    children.remove(id).unwrap_or_default().iter().map(map).collect()
}

async fn count_by_library(c: &mut Conn, table: &'static str, counted: &'static str) -> Result<HashMap<String, i64>> {
    let query = Query::select()
        .column("library_id")
        .expr(Func::count(col(table, counted)))
        .from(table)
        .group_by_col("library_id")
        .take();
    let rows = c.fetch_all(&query).await?;
    rows.iter().map(|r| Ok((r.at(0)?, r.at(1)?))).collect()
}
