//! Ports `ReadProgressDao.kt`. Each change also updates the counts of `read_progress_series`.
use super::{delete_all as delete_all_from, delete_eq, delete_in};
use crate::connection::{Conn, Result, Row};
use crate::sql::{self, col};
use crate::temp_table::TempTable;
use indexmap::IndexMap;
use komga_core::model::{ReadProgress, now};
use sea_query::{CaseStatement, Expr, ExprTrait, Func, Query};

async fn find_where(c: &mut Conn, condition: Expr) -> Result<Vec<ReadProgress>> {
    let query = sql::select_all("read_progress").and_where(condition).take();
    c.fetch_all(&query).await?.iter().map(to_domain).collect()
}

pub async fn find_all(c: &mut Conn) -> Result<Vec<ReadProgress>> {
    let rows = c.fetch_all(&sql::select_all("read_progress")).await?;
    rows.iter().map(to_domain).collect()
}

pub async fn find_by_book_id_and_user_id_or_null(
    c: &mut Conn,
    book_id: &str,
    user_id: &str,
) -> Result<Option<ReadProgress>> {
    let condition = Expr::col("book_id").eq(book_id).and(Expr::col("user_id").eq(user_id));
    Ok(find_where(c, condition).await?.pop())
}

pub async fn find_all_by_user_id(c: &mut Conn, user_id: &str) -> Result<Vec<ReadProgress>> {
    find_where(c, Expr::col("user_id").eq(user_id)).await
}

pub async fn find_all_by_book_id(c: &mut Conn, book_id: &str) -> Result<Vec<ReadProgress>> {
    find_where(c, Expr::col("book_id").eq(book_id)).await
}

pub async fn find_all_by_book_ids_and_user_id(
    c: &mut Conn,
    book_ids: &[String],
    user_id: &str,
) -> Result<Vec<ReadProgress>> {
    let condition = Expr::col("book_id")
        .is_in(book_ids)
        .and(Expr::col("user_id").eq(user_id));
    find_where(c, condition).await
}

pub async fn save(c: &mut Conn, read_progress: &ReadProgress) -> Result<()> {
    save_all(c, std::slice::from_ref(read_progress)).await
}

pub async fn save_all(c: &mut Conn, read_progresses: &[ReadProgress]) -> Result<()> {
    // the last one wins
    let unique: IndexMap<(&str, &str), &ReadProgress> = read_progresses
        .iter()
        .map(|r| ((r.book_id.as_str(), r.user_id.as_str()), r))
        .collect();
    let now = now();
    let columns = [
        "book_id",
        "user_id",
        "page",
        "completed",
        "read_date",
        "device_id",
        "device_name",
        "locator",
    ];
    let rows = unique.values().map(|r| {
        [
            r.book_id.as_str().into(),
            r.user_id.as_str().into(),
            r.page.into(),
            r.completed.into(),
            r.read_date.into(),
            r.device_id.as_str().into(),
            r.device_name.as_str().into(),
            r.locator.as_ref().and_then(sql::serialize_json_gz).into(),
        ]
    });
    let update = sql::on_conflict_update(&["book_id", "user_id"], &columns[2..])
        .value("last_modified_date", now)
        .to_owned();
    c.insert_all_or("read_progress", columns, rows, Some(update)).await?;

    let mut books_by_user: IndexMap<&str, Vec<&str>> = IndexMap::new();
    for (book_id, user_id) in unique.into_keys() {
        books_by_user.entry(user_id).or_default().push(book_id);
    }
    for (user_id, book_ids) in books_by_user {
        aggregate_series_progress(c, book_ids, Some(user_id)).await?;
    }
    Ok(())
}

pub async fn delete(c: &mut Conn, book_id: &str, user_id: &str) -> Result<()> {
    let mut delete = sql::delete("read_progress");
    delete
        .and_where(Expr::col("book_id").eq(book_id))
        .and_where(Expr::col("user_id").eq(user_id));
    c.execute(&delete).await?;
    aggregate_series_progress(c, [book_id], Some(user_id)).await
}

pub async fn delete_by_user_id(c: &mut Conn, user_id: &str) -> Result<()> {
    delete_eq(c, &["read_progress", "read_progress_series"], "user_id", user_id).await
}

pub async fn delete_by_book_id(c: &mut Conn, book_id: &str) -> Result<()> {
    delete_eq(c, &["read_progress"], "book_id", book_id).await?;
    aggregate_series_progress(c, [book_id], None).await
}

pub async fn delete_by_book_ids(c: &mut Conn, book_ids: &[String]) -> Result<()> {
    delete_by_book_ids_of(c, book_ids, None).await
}

pub async fn delete_by_book_ids_and_user_id(c: &mut Conn, book_ids: &[String], user_id: &str) -> Result<()> {
    delete_by_book_ids_of(c, book_ids, Some(user_id)).await
}

async fn delete_by_book_ids_of(c: &mut Conn, book_ids: &[String], user_id: Option<&str>) -> Result<()> {
    let temp = TempTable::new(c, book_ids).await?;
    let mut delete = sql::delete("read_progress");
    delete
        .and_where(Expr::col("book_id").in_subquery(temp.select()))
        .and_where_option(user_id.map(|u| Expr::col("user_id").eq(u)));
    c.execute(&delete).await?;
    aggregate_books(c, &temp, user_id).await?;
    temp.close(c).await
}

/// Only deletes the counts, the progress of the books must be deleted separately.
pub async fn delete_by_series_ids(c: &mut Conn, series_ids: &[String]) -> Result<()> {
    delete_in(c, &["read_progress_series"], "series_id", series_ids).await
}

pub async fn delete_all(c: &mut Conn) -> Result<()> {
    delete_all_from(c, &["read_progress", "read_progress_series"]).await
}

async fn aggregate_series_progress(
    c: &mut Conn,
    book_ids: impl IntoIterator<Item = &str>,
    user_id: Option<&str>,
) -> Result<()> {
    let temp = TempTable::new(c, book_ids).await?;
    aggregate_books(c, &temp, user_id).await?;
    temp.close(c).await
}

/// Counts again the books which are read or in progress, for the series of the books.
async fn aggregate_books(c: &mut Conn, book_ids: &TempTable, user_id: Option<&str>) -> Result<()> {
    let series_ids = Query::select()
        .column("series_id")
        .from("book")
        .and_where(Expr::col("id").in_subquery(book_ids.select()))
        .take();

    let mut delete = sql::delete("read_progress_series");
    delete
        .and_where(Expr::col("series_id").in_subquery(series_ids.clone()))
        .and_where_option(user_id.map(|u| Expr::col("user_id").eq(u)));
    c.execute(&delete).await?;

    let count_completed = |completed: bool| {
        let case = CaseStatement::new()
            .case(col("read_progress", "completed").eq(completed), Expr::cust("1"))
            .finally(Expr::cust("0"));
        Func::sum(case)
    };
    let counts = Query::select()
        .column(("book", "series_id"))
        .column(("read_progress", "user_id"))
        .expr(count_completed(true))
        .expr(count_completed(false))
        .expr(Func::max(col("read_progress", "read_date")))
        .expr(Expr::cust("current_timestamp"))
        .from("book")
        .inner_join("read_progress", col("book", "id").eq(col("read_progress", "book_id")))
        .and_where(col("book", "series_id").in_subquery(series_ids))
        .and_where_option(user_id.map(|u| col("read_progress", "user_id").eq(u)))
        .group_by_columns([("book", "series_id"), ("read_progress", "user_id")])
        .take();
    let columns = [
        "series_id",
        "user_id",
        "read_count",
        "in_progress_count",
        "most_recent_read_date",
        "last_modified_date",
    ];
    c.execute(&sql::insert_select("read_progress_series", columns, counts))
        .await?;
    Ok(())
}

fn to_domain(r: &Row) -> Result<ReadProgress> {
    Ok(ReadProgress {
        book_id: r.get("book_id")?,
        user_id: r.get("user_id")?,
        page: r.get("page")?,
        completed: r.get("completed")?,
        read_date: r.get("read_date")?,
        device_id: r.get("device_id")?,
        device_name: r.get("device_name")?,
        locator: r.get::<Option<&[u8]>>("locator")?.and_then(sql::deserialize_json_gz),
        created_date: r.get("created_date")?,
        last_modified_date: r.get("last_modified_date")?,
    })
}
