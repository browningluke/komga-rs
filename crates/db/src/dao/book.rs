//! Ports `BookDao.kt`.
use super::{count_by_library, delete_all as delete_all_from, delete_eq, delete_in};
use crate::book_search_helper;
use crate::connection::{Conn, Result, Row};
use crate::required_join::join_books;
use crate::sql::{self, col};
use crate::temp_table::TempTable;
use komga_core::model::{Book, now};
use komga_core::page::{Page, Pageable};
use komga_core::search::{BookCondition, SearchContext};
use sea_query::{Asterisk, Condition, Expr, ExprTrait, Func, JoinType, Order, Query, SelectStatement};
use std::collections::HashMap;

async fn fetch(c: &mut Conn, query: &SelectStatement) -> Result<Vec<Book>> {
    c.fetch_all(query).await?.iter().map(to_domain).collect()
}

async fn find_where(c: &mut Conn, condition: Expr) -> Result<Vec<Book>> {
    fetch(c, &sql::select_all("book").and_where(condition).take()).await
}

/// A single column of the books.
fn select(column: &'static str, condition: Expr) -> SelectStatement {
    Query::select()
        .column(("book", column))
        .from("book")
        .and_where(condition)
        .take()
}

pub async fn find_by_id_or_null(c: &mut Conn, book_id: &str) -> Result<Option<Book>> {
    Ok(find_where(c, Expr::col("id").eq(book_id)).await?.pop())
}

pub async fn find_not_deleted_by_library_id_and_url_or_null(
    c: &mut Conn,
    library_id: &str,
    url: &str,
) -> Result<Option<Book>> {
    let query = sql::select_all("book")
        .and_where(Expr::col("library_id").eq(library_id))
        .and_where(Expr::col("url").eq(url))
        .and_where(Expr::col("deleted_date").is_null())
        .order_by("last_modified_date", Order::Desc)
        .limit(1)
        .take();
    c.fetch_optional(&query).await?.as_ref().map(to_domain).transpose()
}

pub async fn find_all_by_series_id(c: &mut Conn, series_id: &str) -> Result<Vec<Book>> {
    find_where(c, Expr::col("series_id").eq(series_id)).await
}

pub async fn find_all_by_series_ids(c: &mut Conn, series_ids: &[String]) -> Result<Vec<Book>> {
    let temp = TempTable::new(c.dialect(), series_ids);
    let books = find_where(c, Expr::col("series_id").in_subquery(temp.select())).await?;
    Ok(books)
}

pub async fn find_all_not_deleted_by_library_id_and_url_not_in(
    c: &mut Conn,
    library_id: &str,
    urls: &[String],
) -> Result<Vec<Book>> {
    let temp = TempTable::new(c.dialect(), urls);
    let condition = Expr::col("library_id")
        .eq(library_id)
        .and(Expr::col("deleted_date").is_null())
        .and(Expr::col("url").not_in_subquery(temp.select()));
    let books = find_where(c, condition).await?;
    Ok(books)
}

pub async fn find_all_deleted_by_file_size(c: &mut Conn, file_size: i64) -> Result<Vec<Book>> {
    let deleted = Expr::col("deleted_date").is_not_null();
    find_where(c, deleted.and(Expr::col("file_size").eq(file_size))).await
}

pub async fn find_all(c: &mut Conn) -> Result<Vec<Book>> {
    fetch(c, &sql::select_all("book")).await
}

/// Books which match a condition, and that the user can see.
pub async fn find_all_by_condition(
    c: &mut Conn,
    search_condition: Option<&BookCondition>,
    context: &SearchContext,
    pageable: &Pageable,
) -> Result<Page<Book>> {
    let (condition, joins) = book_search_helper::to_condition(search_condition, context, c.dialect());
    let mut query = Query::select().column(("book", Asterisk)).from("book").take();
    join_books(&mut query, &joins, JoinType::InnerJoin);
    query.cond_where(condition);
    let sorted = sql::sort_by(&mut query, &pageable.sort, |p| {
        Some(match p {
            "createdDate" => col("book", "created_date"),
            "seriesId" => col("book", "series_id"),
            "number" => col("book", "number"),
            _ => return None,
        })
    });
    sql::tie_breaker(&mut query, c.dialect(), col("book", "id"));
    c.fetch_page(query, pageable, sorted, to_domain).await
}

pub async fn get_library_id_or_null(c: &mut Conn, book_id: &str) -> Result<Option<String>> {
    let query = select("library_id", Expr::col("id").eq(book_id));
    Ok(c.fetch_column(&query).await?.pop())
}

pub async fn get_series_id_or_null(c: &mut Conn, book_id: &str) -> Result<Option<String>> {
    let query = select("series_id", Expr::col("id").eq(book_id));
    Ok(c.fetch_column(&query).await?.pop())
}

/// Ids of the books of a series, sorted by number.
fn select_ids_in_series(series_id: &str, order: Order) -> SelectStatement {
    select("id", col("book", "series_id").eq(series_id))
        .left_join("book_metadata", col("book", "id").eq(col("book_metadata", "book_id")))
        .order_by(("book_metadata", "number_sort"), order)
        .limit(1)
        .take()
}

pub async fn find_first_id_in_series_or_null(c: &mut Conn, series_id: &str) -> Result<Option<String>> {
    let query = select_ids_in_series(series_id, Order::Asc);
    Ok(c.fetch_column(&query).await?.pop())
}

pub async fn find_last_id_in_series_or_null(c: &mut Conn, series_id: &str) -> Result<Option<String>> {
    let query = select_ids_in_series(series_id, Order::Desc);
    Ok(c.fetch_column(&query).await?.pop())
}

pub async fn find_first_unread_id_in_series_or_null(
    c: &mut Conn,
    series_id: &str,
    user_id: &str,
) -> Result<Option<String>> {
    let completed = || col("read_progress", "completed");
    let query = select_ids_in_series(series_id, Order::Asc)
        .left_join(
            "read_progress",
            Condition::all()
                .add(col("book", "id").eq(col("read_progress", "book_id")))
                .add(col("read_progress", "user_id").eq(user_id)),
        )
        .and_where(completed().is_null().or(completed().eq(false)))
        .take();
    Ok(c.fetch_column(&query).await?.pop())
}

pub async fn find_all_ids_by_series_id(c: &mut Conn, series_id: &str) -> Result<Vec<String>> {
    c.fetch_column(&select("id", Expr::col("series_id").eq(series_id)))
        .await
}

pub async fn find_all_ids_by_library_id(c: &mut Conn, library_id: &str) -> Result<Vec<String>> {
    c.fetch_column(&select("id", Expr::col("library_id").eq(library_id)))
        .await
}

pub async fn exists_by_id(c: &mut Conn, book_id: &str) -> Result<bool> {
    c.exists(select("id", Expr::col("id").eq(book_id))).await
}

fn select_with_media(library_id: &str) -> SelectStatement {
    Query::select()
        .column(("book", Asterisk))
        .from("book")
        .left_join("media", col("book", "id").eq(col("media", "book_id")))
        .and_where(col("book", "library_id").eq(library_id))
        .take()
}

pub async fn find_all_by_library_id_and_media_types(
    c: &mut Conn,
    library_id: &str,
    media_types: &[&str],
) -> Result<Vec<Book>> {
    let query = select_with_media(library_id)
        .and_where(col("media", "media_type").is_in(media_types.iter().copied()))
        .take();
    fetch(c, &query).await
}

pub async fn find_all_by_library_id_and_mismatched_extension(
    c: &mut Conn,
    library_id: &str,
    media_type: &str,
    extension: &str,
) -> Result<Vec<Book>> {
    let query = select_with_media(library_id)
        .and_where(col("media", "media_type").eq(media_type))
        .and_where(col("book", "url").not_like(format!("%.{extension}")))
        .take();
    fetch(c, &query).await
}

pub async fn find_all_by_library_id_and_with_empty_hash(c: &mut Conn, library_id: &str) -> Result<Vec<Book>> {
    let condition = Expr::col("library_id")
        .eq(library_id)
        .and(Expr::col("file_hash").eq(""));
    find_where(c, condition).await
}

pub async fn find_all_by_library_id_and_with_empty_hash_koreader(c: &mut Conn, library_id: &str) -> Result<Vec<Book>> {
    let empty = Expr::col("file_hash_koreader").eq("");
    find_where(c, Expr::col("library_id").eq(library_id).and(empty)).await
}

pub async fn find_all_by_hash_koreader(c: &mut Conn, hash_koreader: &str) -> Result<Vec<Book>> {
    find_where(c, Expr::col("file_hash_koreader").eq(hash_koreader)).await
}

pub async fn insert(c: &mut Conn, book: &Book) -> Result<()> {
    insert_all(c, std::slice::from_ref(book)).await
}

pub async fn insert_all(c: &mut Conn, books: &[Book]) -> Result<()> {
    let columns = [
        "id",
        "name",
        "url",
        "number",
        "file_last_modified",
        "file_size",
        "file_hash",
        "file_hash_koreader",
        "library_id",
        "series_id",
        "deleted_date",
        "oneshot",
    ];
    let rows = books.iter().map(|b| {
        [
            b.id.as_str().into(),
            b.name.as_str().into(),
            b.url.as_str().into(),
            b.number.into(),
            b.file_last_modified.into(),
            b.file_size.into(),
            b.file_hash.as_str().into(),
            b.file_hash_koreader.as_str().into(),
            b.library_id.as_str().into(),
            b.series_id.as_str().into(),
            b.deleted_date.into(),
            b.oneshot.into(),
        ]
    });
    c.insert_all("book", columns, rows).await
}

pub async fn update(c: &mut Conn, book: &Book) -> Result<()> {
    let values = vec![
        ("name", book.name.as_str().into()),
        ("url", book.url.as_str().into()),
        ("number", book.number.into()),
        ("file_last_modified", book.file_last_modified.into()),
        ("file_size", book.file_size.into()),
        ("file_hash", book.file_hash.as_str().into()),
        ("file_hash_koreader", book.file_hash_koreader.as_str().into()),
        ("library_id", book.library_id.as_str().into()),
        ("series_id", book.series_id.as_str().into()),
        ("deleted_date", book.deleted_date.into()),
        ("last_modified_date", now().into()),
        ("oneshot", book.oneshot.into()),
    ];
    c.execute(sql::update("book", values).and_where(Expr::col("id").eq(book.id.as_str())))
        .await?;
    Ok(())
}

pub async fn update_all(c: &mut Conn, books: &[Book]) -> Result<()> {
    for book in books {
        update(c, book).await?;
    }
    Ok(())
}

pub async fn delete(c: &mut Conn, book_id: &str) -> Result<()> {
    delete_eq(c, &["book"], "id", book_id).await
}

pub async fn delete_by_ids(c: &mut Conn, book_ids: &[String]) -> Result<()> {
    delete_in(c, &["book"], "id", book_ids).await
}

pub async fn delete_all(c: &mut Conn) -> Result<()> {
    delete_all_from(c, &["book"]).await
}

pub async fn count(c: &mut Conn) -> Result<i64> {
    c.count(sql::select_all("book")).await
}

pub async fn count_grouped_by_library_id(c: &mut Conn) -> Result<HashMap<String, i64>> {
    count_by_library(c, "book", "id").await
}

pub async fn get_filesize_grouped_by_library_id(c: &mut Conn) -> Result<HashMap<String, i64>> {
    // PostgreSQL returns a decimal for the sum of bigint
    let query = Query::select()
        .column("library_id")
        .expr(Expr::from(Func::sum(Expr::col("file_size"))).cast_as("bigint"))
        .from("book")
        .group_by_col("library_id")
        .take();
    let rows = c.fetch_all(&query).await?;
    rows.iter().map(|r| Ok((r.at(0)?, r.at(1)?))).collect()
}

pub(crate) fn to_domain(r: &Row) -> Result<Book> {
    Ok(Book {
        id: r.get("id")?,
        name: r.get("name")?,
        url: r.get("url")?,
        file_last_modified: r.get("file_last_modified")?,
        file_size: r.get("file_size")?,
        file_hash: r.get("file_hash")?,
        file_hash_koreader: r.get("file_hash_koreader")?,
        number: r.get("number")?,
        series_id: r.get("series_id")?,
        library_id: r.get("library_id")?,
        deleted_date: r.get("deleted_date")?,
        oneshot: r.get("oneshot")?,
        created_date: r.get("created_date")?,
        last_modified_date: r.get("last_modified_date")?,
    })
}
