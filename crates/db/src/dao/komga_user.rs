//! Ports `KomgaUserDao.kt`.
use super::{delete_all as delete_all_from, delete_eq};
use crate::connection::{Conn, Result, Row};
use crate::sql::{self, Fields, col};
use indexmap::{IndexMap, IndexSet};
use komga_core::model::{AgeRestriction, AllowExclude, ApiKey, ContentRestrictions, KomgaUser, now};
use sea_query::{Asterisk, Expr, ExprTrait, OnConflict, Order, Query, SelectStatement};

const CHILDREN: [&str; 5] = [
    "user_api_key",
    "announcements_read",
    "user_sharing",
    "user_library_sharing",
    "user_role",
];

fn select_base() -> SelectStatement {
    Query::select()
        .column(("user", Asterisk))
        .column(("user_library_sharing", "library_id"))
        .from("user")
        .left_join(
            "user_library_sharing",
            col("user", "id").eq(col("user_library_sharing", "user_id")),
        )
        .take()
}

async fn fetch(c: &mut Conn, query: &SelectStatement) -> Result<Vec<KomgaUser>> {
    let mut users: IndexMap<String, (Row, IndexSet<String>)> = IndexMap::new();
    for row in c.fetch_all(query).await? {
        let library_id: Option<String> = row.get("library_id")?;
        let (_, libraries) = users.entry(row.get("id")?).or_insert_with(|| (row, IndexSet::new()));
        libraries.extend(library_id);
    }
    let mut result = Vec::with_capacity(users.len());
    for (id, (row, shared_libraries_ids)) in users {
        let sharing = sql::select_all("user_sharing")
            .and_where(Expr::col("user_id").eq(id.as_str()))
            .take();
        let (mut allow, mut exclude) = (vec![], vec![]);
        for r in c.fetch_all(&sharing).await? {
            if r.get("allow")? { &mut allow } else { &mut exclude }.push(r.get::<String>("label")?);
        }
        let roles = Query::select()
            .column("role")
            .from("user_role")
            .and_where(Expr::col("user_id").eq(id.as_str()))
            .take();
        let roles: Vec<String> = c.fetch_column(&roles).await?;
        let age: Option<i32> = row.get("age_restriction")?;
        let age_restriction = age
            .zip(row.get("age_restriction_allow_only")?)
            .map(|(age, allow_only)| {
                let restriction = if allow_only {
                    AllowExclude::AllowOnly
                } else {
                    AllowExclude::Exclude
                };
                AgeRestriction { age, restriction }
            });
        result.push(KomgaUser {
            id,
            email: row.get("email")?,
            password: row.get("password")?,
            // unknown roles are ignored
            roles: roles.iter().filter_map(|r| r.parse().ok()).collect(),
            shared_libraries_ids,
            shared_all_libraries: row.get("shared_all_libraries")?,
            restrictions: ContentRestrictions::new(age_restriction, allow, exclude),
            created_date: row.get("created_date")?,
            last_modified_date: row.get("last_modified_date")?,
        });
    }
    Ok(result)
}

pub async fn count(c: &mut Conn) -> Result<i64> {
    c.count(sql::select_all("user")).await
}

pub async fn find_all(c: &mut Conn) -> Result<Vec<KomgaUser>> {
    let mut query = select_base();
    // updated rows would change position with PostgreSQL
    query
        .order_by(("user", "created_date"), Order::Asc)
        .order_by(("user", "id"), Order::Asc);
    fetch(c, &query).await
}

pub async fn find_by_id_or_null(c: &mut Conn, id: &str) -> Result<Option<KomgaUser>> {
    let query = select_base().and_where(col("user", "id").eq(id)).take();
    Ok(fetch(c, &query).await?.pop())
}

pub async fn find_by_email_ignore_case_or_null(c: &mut Conn, email: &str) -> Result<Option<KomgaUser>> {
    let query = select_base()
        .and_where(sql::equal_ignore_case(col("user", "email"), email))
        .take();
    Ok(fetch(c, &query).await?.into_iter().next())
}

pub async fn exists_by_email_ignore_case(c: &mut Conn, email: &str) -> Result<bool> {
    let query = sql::select_all("user")
        .and_where(sql::equal_ignore_case(Expr::col("email"), email))
        .take();
    c.exists(query).await
}

fn fields(u: &KomgaUser) -> Fields {
    let age_restriction = u.restrictions.age_restriction;
    vec![
        ("email", u.email.as_str().into()),
        ("password", u.password.as_str().into()),
        ("shared_all_libraries", u.shared_all_libraries.into()),
        ("age_restriction", age_restriction.map(|a| a.age).into()),
        (
            "age_restriction_allow_only",
            age_restriction.map(|a| a.restriction == AllowExclude::AllowOnly).into(),
        ),
    ]
}

pub async fn insert(c: &mut Conn, user: &KomgaUser) -> Result<()> {
    let mut values = fields(user);
    values.push(("id", user.id.as_str().into()));
    c.execute(&sql::insert("user", values)).await?;
    insert_children(c, user).await
}

pub async fn update(c: &mut Conn, user: &KomgaUser) -> Result<()> {
    let mut values = fields(user);
    values.push(("last_modified_date", now().into()));
    c.execute(sql::update("user", values).and_where(Expr::col("id").eq(user.id.as_str())))
        .await?;
    // API keys and announcements are kept
    delete_eq(c, &CHILDREN[2..], "user_id", &user.id).await?;
    insert_children(c, user).await
}

async fn insert_children(c: &mut Conn, user: &KomgaUser) -> Result<()> {
    let id = user.id.as_str();
    let rows = user.roles.iter().map(|r| [id.into(), r.as_str().into()]);
    c.insert_all("user_role", ["user_id", "role"], rows).await?;
    let rows = user.shared_libraries_ids.iter().map(|l| [id.into(), l.as_str().into()]);
    c.insert_all("user_library_sharing", ["user_id", "library_id"], rows)
        .await?;
    let allow = user.restrictions.labels_allow.iter().map(|l| (true, l));
    let exclude = user.restrictions.labels_exclude.iter().map(|l| (false, l));
    let rows = allow
        .chain(exclude)
        .map(|(a, l)| [id.into(), a.into(), l.as_str().into()]);
    c.insert_all("user_sharing", ["user_id", "allow", "label"], rows).await
}

pub async fn delete(c: &mut Conn, user_id: &str) -> Result<()> {
    delete_eq(c, &CHILDREN, "user_id", user_id).await?;
    delete_eq(c, &["user"], "id", user_id).await
}

pub async fn delete_all(c: &mut Conn) -> Result<()> {
    delete_all_from(c, &CHILDREN).await?;
    delete_all_from(c, &["user"]).await
}

pub async fn save_announcement_ids_read(c: &mut Conn, user_id: &str, announcement_ids: &[String]) -> Result<()> {
    let rows = announcement_ids.iter().map(|a| [user_id.into(), a.as_str().into()]);
    let ignore = OnConflict::new().do_nothing().to_owned();
    c.insert_all_or("announcements_read", ["user_id", "announcement_id"], rows, Some(ignore))
        .await
}

pub async fn find_announcement_ids_read_by_user_id(c: &mut Conn, user_id: &str) -> Result<IndexSet<String>> {
    let query = Query::select()
        .column("announcement_id")
        .from("announcements_read")
        .and_where(Expr::col("user_id").eq(user_id))
        .take();
    Ok(c.fetch_column(&query).await?.into_iter().collect())
}

pub async fn find_api_key_by_user_id(c: &mut Conn, user_id: &str) -> Result<Vec<ApiKey>> {
    let query = sql::select_all("user_api_key")
        .and_where(Expr::col("user_id").eq(user_id))
        .take();
    c.fetch_all(&query).await?.iter().map(api_key_to_domain).collect()
}

/// `api_key` is the hash.
pub async fn find_by_api_key_or_null(c: &mut Conn, api_key: &str) -> Result<Option<(KomgaUser, ApiKey)>> {
    let query = sql::select_all("user_api_key")
        .and_where(Expr::col("api_key").eq(api_key))
        .take();
    let Some(row) = c.fetch_optional(&query).await? else {
        return Ok(None);
    };
    let key = api_key_to_domain(&row)?;
    let user = find_by_id_or_null(c, &key.user_id).await?;
    Ok(user.map(|u| (u, key)))
}

pub async fn insert_api_key(c: &mut Conn, api_key: &ApiKey) -> Result<()> {
    c.execute(&sql::insert(
        "user_api_key",
        vec![
            ("id", api_key.id.as_str().into()),
            ("user_id", api_key.user_id.as_str().into()),
            ("api_key", api_key.key.as_str().into()),
            ("comment", api_key.comment.as_str().into()),
        ],
    ))
    .await?;
    Ok(())
}

pub async fn delete_api_key_by_id_and_user_id(c: &mut Conn, api_key_id: &str, user_id: &str) -> Result<()> {
    let mut delete = sql::delete("user_api_key");
    delete
        .and_where(Expr::col("id").eq(api_key_id))
        .and_where(Expr::col("user_id").eq(user_id));
    c.execute(&delete).await?;
    Ok(())
}

pub async fn delete_api_key_by_user_id(c: &mut Conn, user_id: &str) -> Result<()> {
    delete_eq(c, &["user_api_key"], "user_id", user_id).await
}

pub async fn exists_api_key_by_id_and_user_id(c: &mut Conn, api_key_id: &str, user_id: &str) -> Result<bool> {
    let query = sql::select_all("user_api_key")
        .and_where(Expr::col("id").eq(api_key_id))
        .and_where(Expr::col("user_id").eq(user_id))
        .take();
    c.exists(query).await
}

pub async fn exists_api_key_by_comment_and_user_id(c: &mut Conn, comment: &str, user_id: &str) -> Result<bool> {
    let query = sql::select_all("user_api_key")
        .and_where(sql::equal_ignore_case(Expr::col("comment"), comment))
        .and_where(Expr::col("user_id").eq(user_id))
        .take();
    c.exists(query).await
}

fn api_key_to_domain(r: &Row) -> Result<ApiKey> {
    Ok(ApiKey {
        id: r.get("id")?,
        user_id: r.get("user_id")?,
        key: r.get("api_key")?,
        comment: r.get("comment")?,
        created_date: r.get("created_date")?,
        last_modified_date: r.get("last_modified_date")?,
    })
}
