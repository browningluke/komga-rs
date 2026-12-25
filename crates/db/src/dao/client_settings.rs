//! Ports `ClientSettingsDtoDao.kt`.
use super::{delete_all as delete_all_from, delete_eq};
use crate::connection::{Conn, Result};
use crate::sql;
use indexmap::IndexMap;
use sea_query::{Expr, ExprTrait};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientSettingDto {
    pub value: String,
    /// Only for global settings.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_unauthorized: Option<bool>,
}

pub async fn find_all_global(c: &mut Conn, only_unauthorized: bool) -> Result<IndexMap<String, ClientSettingDto>> {
    let query = sql::select_all("client_settings_global")
        .and_where_option(only_unauthorized.then(|| Expr::col("allow_unauthorized").eq(true)))
        .take();
    let rows = c.fetch_all(&query).await?;
    rows.iter()
        .map(|r| {
            let setting = ClientSettingDto {
                value: r.get("value")?,
                allow_unauthorized: r.get("allow_unauthorized")?,
            };
            Ok((r.get("key")?, setting))
        })
        .collect()
}

pub async fn find_all_user(c: &mut Conn, user_id: &str) -> Result<IndexMap<String, ClientSettingDto>> {
    let query = sql::select_all("client_settings_user")
        .and_where(Expr::col("user_id").eq(user_id))
        .take();
    let rows = c.fetch_all(&query).await?;
    rows.iter()
        .map(|r| {
            let setting = ClientSettingDto {
                value: r.get("value")?,
                allow_unauthorized: None,
            };
            Ok((r.get("key")?, setting))
        })
        .collect()
}

/// Like the original, `allow_unauthorized` is ignored when the setting exists already.
pub async fn save_global(c: &mut Conn, key: &str, value: &str, allow_unauthorized: bool) -> Result<()> {
    let insert = sql::insert(
        "client_settings_global",
        vec![
            ("key", key.into()),
            ("value", value.into()),
            ("allow_unauthorized", allow_unauthorized.into()),
        ],
    )
    .on_conflict(sql::on_conflict_update(&["key"], &["value"]))
    .take();
    c.execute(&insert).await?;
    Ok(())
}

pub async fn save_for_user(c: &mut Conn, user_id: &str, key: &str, value: &str) -> Result<()> {
    let insert = sql::insert(
        "client_settings_user",
        vec![
            ("user_id", user_id.into()),
            ("key", key.into()),
            ("value", value.into()),
        ],
    )
    .on_conflict(sql::on_conflict_update(&["key", "user_id"], &["value"]))
    .take();
    c.execute(&insert).await?;
    Ok(())
}

pub async fn delete_all(c: &mut Conn) -> Result<()> {
    delete_all_from(c, &["client_settings_global", "client_settings_user"]).await
}

pub async fn delete_global_by_keys(c: &mut Conn, keys: &[String]) -> Result<()> {
    c.execute(sql::delete("client_settings_global").and_where(Expr::col("key").is_in(keys)))
        .await?;
    Ok(())
}

pub async fn delete_by_user_id_and_keys(c: &mut Conn, user_id: &str, keys: &[String]) -> Result<()> {
    let mut delete = sql::delete("client_settings_user");
    delete
        .and_where(Expr::col("key").is_in(keys))
        .and_where(Expr::col("user_id").eq(user_id));
    c.execute(&delete).await?;
    Ok(())
}

pub async fn delete_by_user_id(c: &mut Conn, user_id: &str) -> Result<()> {
    delete_eq(c, &["client_settings_user"], "user_id", user_id).await
}
