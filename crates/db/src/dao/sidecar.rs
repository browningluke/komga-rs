//! Ports `SidecarDao.kt`.
use super::{count_by_library, delete_eq};
use crate::connection::{Conn, Result, Row};
use crate::sql;
use crate::temp_table::TempTable;
use komga_core::model::{Sidecar, SidecarStored};
use sea_query::{Expr, ExprTrait};
use std::collections::HashMap;

pub async fn find_all(c: &mut Conn) -> Result<Vec<SidecarStored>> {
    let rows = c.fetch_all(&sql::select_all("sidecar")).await?;
    rows.iter().map(to_domain).collect()
}

pub async fn save(c: &mut Conn, library_id: &str, sidecar: &Sidecar) -> Result<()> {
    let insert = sql::insert(
        "sidecar",
        vec![
            ("url", sidecar.url.as_str().into()),
            ("parent_url", sidecar.parent_url.as_str().into()),
            ("last_modified_time", sidecar.last_modified_time.into()),
            ("library_id", library_id.into()),
        ],
    )
    .on_conflict(sql::on_conflict_update(
        &["url"],
        &["parent_url", "last_modified_time", "library_id"],
    ))
    .take();
    c.execute(&insert).await?;
    Ok(())
}

pub async fn delete_by_library_id_and_urls(c: &mut Conn, library_id: &str, urls: &[String]) -> Result<()> {
    let temp = TempTable::new(c, urls).await?;
    let mut delete = sql::delete("sidecar");
    delete
        .and_where(Expr::col("library_id").eq(library_id))
        .and_where(Expr::col("url").in_subquery(temp.select()));
    c.execute(&delete).await?;
    temp.close(c).await
}

pub async fn delete_by_library_id(c: &mut Conn, library_id: &str) -> Result<()> {
    delete_eq(c, &["sidecar"], "library_id", library_id).await
}

pub async fn count_grouped_by_library_id(c: &mut Conn) -> Result<HashMap<String, i64>> {
    count_by_library(c, "sidecar", "url").await
}

fn to_domain(r: &Row) -> Result<SidecarStored> {
    Ok(SidecarStored {
        url: r.get("url")?,
        parent_url: r.get("parent_url")?,
        last_modified_time: r.get("last_modified_time")?,
        library_id: r.get("library_id")?,
    })
}
