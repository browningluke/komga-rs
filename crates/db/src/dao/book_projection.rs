//! Ports `BookProjectionDao.kt`.
use super::{delete_eq, delete_in};
use crate::connection::{Conn, Result};
use crate::sql;
use komga_core::model::{BookProjection, now};
use sea_query::OnConflict;

/// Like the original, only the date is updated when the projection exists already.
pub async fn save(c: &mut Conn, projection: &BookProjection) -> Result<()> {
    let insert = sql::insert(
        "book_projection",
        vec![
            ("book_id", projection.book_id.as_str().into()),
            ("profile", projection.profile.as_str().into()),
            ("file_size", projection.file_size.into()),
        ],
    )
    .on_conflict(
        OnConflict::columns(["book_id", "profile"])
            .value("last_modified_date", now())
            .to_owned(),
    )
    .take();
    c.execute(&insert).await?;
    Ok(())
}

pub async fn delete(c: &mut Conn, book_id: &str) -> Result<()> {
    delete_eq(c, &["book_projection"], "book_id", book_id).await
}

pub async fn delete_by_book_ids(c: &mut Conn, book_ids: &[String]) -> Result<()> {
    delete_in(c, &["book_projection"], "book_id", book_ids).await
}
