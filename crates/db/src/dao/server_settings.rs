//! Ports `ServerSettingsDao.kt`.
use super::{delete_all as delete_all_from, delete_eq};
use crate::connection::{Conn, Result};
use crate::sql;
use sea_query::{Expr, ExprTrait, Query};

pub async fn get_setting_by_key(c: &mut Conn, key: &str) -> Result<Option<String>> {
    let query = Query::select()
        .column("value")
        .from("server_settings")
        .and_where(Expr::col("key").eq(key))
        .take();
    Ok(c.fetch_column::<Option<String>>(&query).await?.pop().flatten())
}

/// The first values are written as `0` and `1` by the migrations, and later as `true` and `false`.
pub async fn get_boolean_by_key(c: &mut Conn, key: &str) -> Result<Option<bool>> {
    let value = get_setting_by_key(c, key).await?;
    Ok(value.and_then(|v| match v.to_lowercase().as_str() {
        "1" | "true" | "t" | "yes" | "y" | "on" | "enabled" => Some(true),
        "0" | "false" | "f" | "no" | "n" | "off" | "disabled" => Some(false),
        _ => None,
    }))
}

pub async fn get_int_by_key(c: &mut Conn, key: &str) -> Result<Option<i32>> {
    Ok(get_setting_by_key(c, key).await?.and_then(|v| v.trim().parse().ok()))
}

/// Numbers and booleans are stored as text.
pub async fn save_setting(c: &mut Conn, key: &str, value: impl ToString) -> Result<()> {
    let insert = sql::insert(
        "server_settings",
        vec![("key", key.into()), ("value", value.to_string().into())],
    )
    .on_conflict(sql::on_conflict_update(&["key"], &["value"]))
    .take();
    c.execute(&insert).await?;
    Ok(())
}

pub async fn delete_setting(c: &mut Conn, key: &str) -> Result<()> {
    delete_eq(c, &["server_settings"], "key", key).await
}

pub async fn delete_all(c: &mut Conn) -> Result<()> {
    delete_all_from(c, &["server_settings"]).await
}
