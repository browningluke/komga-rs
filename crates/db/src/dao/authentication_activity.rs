//! Ports `AuthenticationActivityDao.kt`.
use crate::connection::{Conn, Dialect, Result, Row};
use crate::sql;
use chrono::NaiveDateTime;
use komga_core::model::{AuthenticationActivity, KomgaUser};
use komga_core::page::{Page, Pageable};
use sea_query::{Expr, ExprTrait, Order};

fn of_user(user: &KomgaUser) -> Expr {
    Expr::col("user_id")
        .eq(user.id.as_str())
        .or(Expr::col("email").eq(user.email.as_str()))
}

pub async fn find_all(c: &mut Conn, pageable: &Pageable) -> Result<Page<AuthenticationActivity>> {
    find_where(c, None, pageable).await
}

pub async fn find_all_by_user(
    c: &mut Conn,
    user: &KomgaUser,
    pageable: &Pageable,
) -> Result<Page<AuthenticationActivity>> {
    find_where(c, Some(of_user(user)), pageable).await
}

pub async fn find_most_recent_by_user(
    c: &mut Conn,
    user: &KomgaUser,
    api_key_id: Option<&str>,
) -> Result<Option<AuthenticationActivity>> {
    let query = sql::select_all("authentication_activity")
        .and_where(of_user(user))
        .and_where_option(api_key_id.map(|a| Expr::col("api_key_id").eq(a)))
        .order_by("date_time", Order::Desc)
        .limit(1)
        .take();
    c.fetch_optional(&query).await?.as_ref().map(to_domain).transpose()
}

async fn find_where(
    c: &mut Conn,
    condition: Option<Expr>,
    pageable: &Pageable,
) -> Result<Page<AuthenticationActivity>> {
    let mut query = sql::select_all("authentication_activity")
        .and_where_option(condition)
        .take();
    let sorted = sql::sort_by(&mut query, &pageable.sort, |p| {
        Some(Expr::col(match p {
            "dateTime" => "date_time",
            "email" => "email",
            "success" => "success",
            "ip" => "ip",
            "error" => "error",
            "userId" => "user_id",
            "userAgent" => "user_agent",
            _ => return None,
        }))
    });
    // there is no id
    if c.dialect() == Dialect::Postgres {
        query.order_by("date_time", Order::Desc);
    }
    c.fetch_page(query, pageable, sorted, to_domain).await
}

/// The date is set by the database.
pub async fn insert(c: &mut Conn, activity: &AuthenticationActivity) -> Result<()> {
    c.execute(&sql::insert(
        "authentication_activity",
        vec![
            ("user_id", activity.user_id.clone().into()),
            ("email", activity.email.clone().into()),
            ("api_key_id", activity.api_key_id.clone().into()),
            ("api_key_comment", activity.api_key_comment.clone().into()),
            ("ip", activity.ip.clone().into()),
            ("user_agent", activity.user_agent.clone().into()),
            ("success", activity.success.into()),
            ("error", activity.error.clone().into()),
            ("source", activity.source.clone().into()),
        ],
    ))
    .await?;
    Ok(())
}

pub async fn delete_by_user(c: &mut Conn, user: &KomgaUser) -> Result<()> {
    c.execute(sql::delete("authentication_activity").and_where(of_user(user)))
        .await?;
    Ok(())
}

pub async fn delete_older_than(c: &mut Conn, date_time: NaiveDateTime) -> Result<()> {
    c.execute(sql::delete("authentication_activity").and_where(Expr::col("date_time").lt(date_time)))
        .await?;
    Ok(())
}

fn to_domain(r: &Row) -> Result<AuthenticationActivity> {
    Ok(AuthenticationActivity {
        user_id: r.get("user_id")?,
        email: r.get("email")?,
        api_key_id: r.get("api_key_id")?,
        api_key_comment: r.get("api_key_comment")?,
        ip: r.get("ip")?,
        user_agent: r.get("user_agent")?,
        success: r.get("success")?,
        error: r.get("error")?,
        date_time: r.get("date_time")?,
        source: r.get("source")?,
    })
}
