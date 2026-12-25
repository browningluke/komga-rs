//! Ports `TasksDao.kt`. These functions use the tasks database.
use super::{delete_all as delete_all_from, delete_eq};
use crate::connection::{Conn, DbError, Result, Row};
use crate::sql;
use indexmap::IndexMap;
use komga_core::model::{BookMetadataPatchCapability, now};
use komga_core::task::{Task, TaskKind};
use sea_query::{CaseStatement, Expr, ExprTrait, Func, Order, Query};
use std::collections::HashMap;

/// Owner of a task which was added again while it was running, and has to run once more. Like all owners, it's removed
/// when the server starts.
const ADDED_AGAIN: &str = "addedAgain";
/// Owner of a task which can't be read, so that it doesn't block the others.
const UNREADABLE: &str = "unreadable";
/// These run again when they are added while they are running, because they can have missed what changed since they
/// started. The others would have nothing to do, or would change files twice.
const REPEATABLE: [&str; 8] = [
    "ScanLibrary",
    "AnalyzeBook",
    "GenerateBookThumbnail",
    "RefreshBookMetadata",
    "RefreshSeriesMetadata",
    "AggregateSeriesMetadata",
    "RefreshBookLocalArtwork",
    "RefreshSeriesLocalArtwork",
];

/// Tasks without owner, if no other task of the same group has an owner.
fn is_available() -> Expr {
    let busy_groups = Query::select()
        .column("group_id")
        .from("task")
        .and_where(Expr::col("owner").is_not_null())
        .and_where(Expr::col("owner").ne(UNREADABLE))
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

/// Whether a task is waiting or running.
pub async fn exists_by_id(c: &mut Conn, task_id: &str) -> Result<bool> {
    let query = Query::select()
        .column("id")
        .from("task")
        .and_where(Expr::col("id").eq(task_id))
        .take();
    c.exists(query).await
}

/// Takes the next task. Needs a transaction, so that a task is only taken once.
pub async fn take_first(c: &mut Conn, owner: &str) -> Result<Option<Task>> {
    loop {
        let query = Query::select()
            .columns(["id", "class", "payload"])
            .from("task")
            .and_where(is_available())
            .order_by("priority", Order::Desc)
            .order_by("last_modified_date", Order::Asc)
            .limit(1)
            .take();
        let Some(row) = c.fetch_optional(&query).await? else {
            return Ok(None);
        };
        let (id, task): (String, _) = (row.get("id")?, to_domain(&row));
        let owner = if task.is_some() { owner } else { UNREADABLE };
        let mut update = sql::update("task", vec![("owner", owner.into())]);
        c.execute(update.and_where(Expr::col("id").eq(id.as_str()))).await?;
        if task.is_some() {
            return Ok(task);
        }
        let payload: String = row.get("payload")?;
        tracing::error!("Task {id} can't be read by this version, it's skipped until the next start: {payload}");
    }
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

/// Existing tasks are overwritten, but keep their owner. Needs a transaction.
pub async fn save_all(c: &mut Conn, tasks: &[Task]) -> Result<()> {
    // the last one wins
    let unique: IndexMap<String, &Task> = tasks.iter().map(|t| (t.unique_id(), t)).collect();
    let pending = find_pending_capabilities(c, &unique).await?;
    let mut rows = Vec::with_capacity(unique.len());
    for (id, task) in unique {
        let merged = pending.get(&id).and_then(|pending| with_capabilities(task, pending));
        let task = merged.as_ref().unwrap_or(task);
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
    let current = |column: &'static str| sql::col("task", column);
    let is_repeated = current("simple_type").is_in(REPEATABLE);
    let owner = CaseStatement::new()
        .case(current("owner").eq(UNREADABLE), Option::<String>::None)
        .case(current("owner").is_not_null().and(is_repeated), ADDED_AGAIN)
        .finally(current("owner"));
    let update = sql::on_conflict_update(&["id"], &columns[1..])
        .value("last_modified_date", now())
        .value("owner", owner)
        .to_owned();
    c.insert_all_or("task", columns, rows, Some(update)).await
}

/// What the waiting tasks have to refresh, by id. Otherwise a new task for less would replace a task for more.
async fn find_pending_capabilities(
    c: &mut Conn,
    tasks: &IndexMap<String, &Task>,
) -> Result<HashMap<String, Vec<BookMetadataPatchCapability>>> {
    let is_refresh = |t: &Task| matches!(t.kind, TaskKind::RefreshBookMetadata { .. });
    let ids = tasks.iter().filter(|(_, t)| is_refresh(t)).map(|(id, _)| id.as_str());
    let ids: Vec<&str> = ids.collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let is_waiting = Expr::col("owner").is_null().or(Expr::col("owner").eq(ADDED_AGAIN));
    let query = Query::select()
        .columns(["id", "class", "payload"])
        .from("task")
        .and_where(Expr::col("id").is_in(ids))
        .and_where(is_waiting)
        .take();
    let mut pending = HashMap::new();
    for row in c.fetch_all(&query).await? {
        if let Some(TaskKind::RefreshBookMetadata { capabilities, .. }) = to_domain(&row).map(|t| t.kind) {
            pending.insert(row.get("id")?, capabilities);
        }
    }
    Ok(pending)
}

/// The task with more to refresh, or None if it has everything already.
fn with_capabilities(task: &Task, others: &[BookMetadataPatchCapability]) -> Option<Task> {
    let mut task = task.clone();
    let TaskKind::RefreshBookMetadata { capabilities, .. } = &mut task.kind else {
        return None;
    };
    if others.iter().all(|c| capabilities.contains(c)) {
        return None;
    }
    let is_wanted = |c: &BookMetadataPatchCapability| capabilities.contains(c) || others.contains(c);
    *capabilities = BookMetadataPatchCapability::ALL
        .iter()
        .copied()
        .filter(is_wanted)
        .collect();
    Some(task)
}

/// Returns the number of tasks which had an owner.
pub async fn disown(c: &mut Conn) -> Result<u64> {
    let mut update = sql::update("task", vec![("owner", Option::<String>::None.into())]);
    c.execute(update.and_where(Expr::col("owner").is_not_null())).await
}

/// To call when a task is finished. It's available again if it was added in the meantime. Needs a transaction.
pub async fn delete(c: &mut Conn, task_id: &str) -> Result<()> {
    let mut update = sql::update("task", vec![("owner", Option::<String>::None.into())]);
    update
        .and_where(Expr::col("id").eq(task_id))
        .and_where(Expr::col("owner").eq(ADDED_AGAIN));
    match c.execute(&update).await? {
        0 => delete_eq(c, &["task"], "id", task_id).await,
        _ => Ok(()),
    }
}

pub async fn delete_all(c: &mut Conn) -> Result<()> {
    delete_all_from(c, &["task"]).await
}

/// Tasks which are running are kept, but don't run again. Needs a transaction.
pub async fn delete_all_without_owner(c: &mut Conn) -> Result<u64> {
    let mut update = sql::update("task", vec![("owner", "cancelled".into())]);
    c.execute(update.and_where(Expr::col("owner").eq(ADDED_AGAIN))).await?;
    let is_waiting = Expr::col("owner").is_null().or(Expr::col("owner").eq(UNREADABLE));
    c.execute(sql::delete("task").and_where(is_waiting)).await
}

/// Tasks which can't be read are ignored.
fn to_domain(row: &Row) -> Option<Task> {
    let class: String = row.get("class").ok()?;
    let payload: String = row.get("payload").ok()?;
    Task::from_json(&class, &payload)
        .inspect_err(|e| tracing::error!("Could not deserialize object of type: {class}: {e}"))
        .ok()
}
