//! Sessions of the web server, in their own database. See [`crate::migrate::migrate_sessions`].
use crate::connection::{Conn, Result};
use crate::sql;
use chrono::NaiveDateTime;
use sea_query::{Expr, ExprTrait};

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    /// A hash of the id which clients have.
    pub id: String,
    /// `None` before login.
    pub user_id: Option<String>,
    pub created_date: NaiveDateTime,
    pub last_access_date: NaiveDateTime,
    pub expiry_date: NaiveDateTime,
    /// A JSON object.
    pub attributes: String,
}

pub async fn find_by_id_or_null(c: &mut Conn, id: &str) -> Result<Option<Session>> {
    let query = sql::select_all("session").and_where(Expr::col("id").eq(id)).take();
    let Some(r) = c.fetch_optional(&query).await? else {
        return Ok(None);
    };
    Ok(Some(Session {
        id: r.get("id")?,
        user_id: r.get("user_id")?,
        created_date: r.get("created_date")?,
        last_access_date: r.get("last_access_date")?,
        expiry_date: r.get("expiry_date")?,
        attributes: r.get("attributes")?,
    }))
}

pub async fn insert(c: &mut Conn, session: &Session) -> Result<()> {
    let values = vec![
        ("id", session.id.as_str().into()),
        ("user_id", session.user_id.clone().into()),
        ("created_date", session.created_date.into()),
        ("last_access_date", session.last_access_date.into()),
        ("expiry_date", session.expiry_date.into()),
        ("attributes", session.attributes.as_str().into()),
    ];
    c.execute(&sql::insert("session", values)).await?;
    Ok(())
}

pub async fn update_last_access(
    c: &mut Conn,
    id: &str,
    last_access: NaiveDateTime,
    expiry: NaiveDateTime,
) -> Result<()> {
    let values = vec![("last_access_date", last_access.into()), ("expiry_date", expiry.into())];
    c.execute(sql::update("session", values).and_where(Expr::col("id").eq(id)))
        .await?;
    Ok(())
}

/// Returns false if the attributes are not `expected` anymore.
pub async fn update_attributes(c: &mut Conn, id: &str, expected: &str, attributes: &str) -> Result<bool> {
    let mut update = sql::update("session", vec![("attributes", attributes.into())]);
    update
        .and_where(Expr::col("id").eq(id))
        .and_where(Expr::col("attributes").eq(expected));
    Ok(c.execute(&update).await? > 0)
}

/// Returns the number of sessions.
pub async fn update_attributes_by_user_id(c: &mut Conn, user_id: &str, attributes: &str) -> Result<u64> {
    let mut update = sql::update("session", vec![("attributes", attributes.into())]);
    c.execute(update.and_where(Expr::col("user_id").eq(user_id))).await
}

pub async fn delete(c: &mut Conn, id: &str) -> Result<()> {
    c.execute(sql::delete("session").and_where(Expr::col("id").eq(id)))
        .await?;
    Ok(())
}

/// Deletes the sessions of a user, except one. Returns the number of deleted sessions.
pub async fn delete_others_by_user_id(c: &mut Conn, user_id: &str, kept_id: Option<&str>) -> Result<u64> {
    let mut delete = sql::delete("session");
    delete.and_where(Expr::col("user_id").eq(user_id));
    if let Some(id) = kept_id {
        delete.and_where(Expr::col("id").ne(id));
    }
    c.execute(&delete).await
}

/// Returns the number of deleted sessions.
pub async fn delete_expired(c: &mut Conn, now: NaiveDateTime) -> Result<u64> {
    c.execute(sql::delete("session").and_where(Expr::col("expiry_date").lt(now)))
        .await
}
