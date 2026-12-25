//! Ports `TasksDao.kt`. These functions use the tasks database.
use super::{delete_all as delete_all_from, delete_eq};
use crate::connection::{Conn, DbError, Result, Row};
use crate::sql;
use indexmap::IndexMap;
use komga_core::model::now;
use komga_core::task::Task;
use sea_query::{Expr, ExprTrait, Func, Order, Query};
use std::collections::HashMap;

/// Tasks without owner, if no other task of the same group has an owner.
fn is_available() -> Expr {
    let busy_groups = Query::select()
        .column("group_id")
        .from("task")
        .and_where(Expr::col("owner").is_not_null())
        .and_where(Expr::col("group_id").is_not_null())
        .take();
    Expr::col("owner").is_null().and(
        Expr::col("group_id")
            .not_in_subquery(busy_groups)
            .or(Expr::col("group_id").is_null()),
    )
}

pub async fn has_available(c: &mut Conn) -> Result<bool> {
    let query = Query::select()
        .column("id")
        .from("task")
        .and_where(is_available())
        .take();
    c.exists(query).await
}

/// Takes the next task. Needs a transaction, so that a task is only taken once.
pub async fn take_first(c: &mut Conn, owner: &str) -> Result<Option<Task>> {
    let query = Query::select()
        .columns(["class", "payload"])
        .from("task")
        .and_where(is_available())
        .order_by("priority", Order::Desc)
        .order_by("last_modified_date", Order::Asc)
        .limit(1)
        .take();
    let Some(task) = c.fetch_optional(&query).await?.as_ref().and_then(to_domain) else {
        return Ok(None);
    };
    let mut update = sql::update("task", vec![("owner", owner.into())]);
    c.execute(update.and_where(Expr::col("id").eq(task.unique_id())))
        .await?;
    Ok(Some(task))
}

pub async fn find_all(c: &mut Conn) -> Result<Vec<Task>> {
    let query = Query::select().columns(["class", "payload"]).from("task").take();
    Ok(c.fetch_all(&query).await?.iter().filter_map(to_domain).collect())
}

pub async fn find_all_grouped_by_owner(c: &mut Conn) -> Result<HashMap<Option<String>, Vec<Task>>> {
    let query = Query::select()
        .columns(["owner", "class", "payload"])
        .from("task")
        .take();
    let mut tasks: HashMap<Option<String>, Vec<Task>> = HashMap::new();
    for row in c.fetch_all(&query).await? {
        if let Some(task) = to_domain(&row) {
            tasks.entry(row.get("owner")?).or_default().push(task);
        }
    }
    Ok(tasks)
}

pub async fn count(c: &mut Conn) -> Result<i64> {
    c.count(Query::select().column("id").from("task").take()).await
}

pub async fn count_by_simple_type(c: &mut Conn) -> Result<HashMap<String, i64>> {
    let query = Query::select()
        .column("simple_type")
        .expr(Func::count(Expr::col("simple_type")))
        .from("task")
        .group_by_col("simple_type")
        .take();
    let rows = c.fetch_all(&query).await?;
    rows.iter().map(|r| Ok((r.at(0)?, r.at(1)?))).collect()
}

pub async fn save(c: &mut Conn, task: &Task) -> Result<()> {
    save_all(c, std::slice::from_ref(task)).await
}

/// Existing tasks are overwritten, but keep their owner.
pub async fn save_all(c: &mut Conn, tasks: &[Task]) -> Result<()> {
    // the last one wins
    let unique: IndexMap<String, &Task> = tasks.iter().map(|t| (t.unique_id(), t)).collect();
    let mut rows = Vec::with_capacity(unique.len());
    for (id, task) in unique {
        let payload = task.to_json().map_err(|e| DbError::InvalidData(e.to_string()))?;
        rows.push([
            id.into(),
            task.priority.into(),
            task.group_id.clone().into(),
            task.class_name().into(),
            task.kind.simple_type().into(),
            payload.into(),
        ]);
    }
    let columns = ["id", "priority", "group_id", "class", "simple_type", "payload"];
    let update = sql::on_conflict_update(&["id"], &columns[1..])
        .value("last_modified_date", now())
        .to_owned();
    c.insert_all_or("task", columns, rows, Some(update)).await
}

/// Returns the number of tasks which had an owner.
pub async fn disown(c: &mut Conn) -> Result<u64> {
    let mut update = sql::update("task", vec![("owner", Option::<String>::None.into())]);
    c.execute(update.and_where(Expr::col("owner").is_not_null())).await
}

pub async fn delete(c: &mut Conn, task_id: &str) -> Result<()> {
    delete_eq(c, &["task"], "id", task_id).await
}

pub async fn delete_all(c: &mut Conn) -> Result<()> {
    delete_all_from(c, &["task"]).await
}

pub async fn delete_all_without_owner(c: &mut Conn) -> Result<u64> {
    c.execute(sql::delete("task").and_where(Expr::col("owner").is_null()))
        .await
}

/// Tasks which can't be read are ignored.
fn to_domain(row: &Row) -> Option<Task> {
    let class: String = row.get("class").ok()?;
    let payload: String = row.get("payload").ok()?;
    Task::from_json(&class, &payload)
        .inspect_err(|e| tracing::error!("Could not deserialize object of type: {class}: {e}"))
        .ok()
}
