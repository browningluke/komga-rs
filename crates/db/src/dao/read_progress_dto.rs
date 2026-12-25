//! Ports `ReadProgressDtoDao.kt`. The original counts with separate queries, here a single one is enough.
use crate::connection::{Conn, Result};
use crate::required_join::{RequiredJoin, RequiredJoins, join_books, rlb_alias};
use crate::sql::col;
use komga_core::dto::{TachiyomiReadProgressDto, TachiyomiReadProgressV2Dto};
use sea_query::{Expr, ExprTrait, JoinType, Order, Query, SelectStatement};

struct BooksCount {
    total: i32,
    unread: i32,
    read: i32,
    in_progress: i32,
}

fn count(completed: &[Option<bool>]) -> BooksCount {
    let count = |value| completed.iter().filter(|c| **c == value).count() as i32;
    BooksCount {
        total: completed.len() as i32,
        unread: count(None),
        read: count(Some(true)),
        in_progress: count(Some(false)),
    }
}

/// Number of books read without interruption since the first one.
fn read_continuously(completed: &[Option<bool>]) -> usize {
    completed.iter().take_while(|c| **c == Some(true)).count()
}

fn select(field: Expr, joins: RequiredJoins) -> SelectStatement {
    let mut q = Query::select()
        .expr(col("read_progress", "completed"))
        .expr(field)
        .from("book")
        .take();
    join_books(&mut q, &joins, JoinType::LeftJoin);
    q
}

pub async fn find_progress_v2_by_series(
    c: &mut Conn,
    series_id: &str,
    user_id: &str,
) -> Result<TachiyomiReadProgressV2Dto> {
    let joins = [
        RequiredJoin::ReadProgress(user_id.to_string()),
        RequiredJoin::BookMetadata,
    ];
    let query = select(col("book_metadata", "number_sort"), joins.into())
        .and_where(col("book", "series_id").eq(series_id))
        .order_by(("book_metadata", "number_sort"), Order::Asc)
        .take();
    let rows = c.fetch_all(&query).await?;
    let completed = rows.iter().map(|r| r.at(0)).collect::<Result<Vec<Option<bool>>>>()?;
    let numbers = rows.iter().map(|r| r.at(1)).collect::<Result<Vec<Option<f32>>>>()?;
    let last_read = read_continuously(&completed).checked_sub(1).and_then(|i| numbers[i]);
    let count = count(&completed);
    Ok(TachiyomiReadProgressV2Dto {
        books_count: count.total,
        books_read_count: count.read,
        books_unread_count: count.unread,
        books_in_progress_count: count.in_progress,
        last_read_continuous_number_sort: last_read.unwrap_or(0.0),
        max_number_sort: numbers.into_iter().flatten().reduce(f32::max).unwrap_or(0.0),
    })
}

pub async fn find_progress_by_read_list(
    c: &mut Conn,
    read_list_id: &str,
    user_id: &str,
) -> Result<TachiyomiReadProgressDto> {
    let number = Expr::col((rlb_alias(read_list_id), "number"));
    let joins = [
        RequiredJoin::ReadProgress(user_id.to_string()),
        RequiredJoin::ReadList(read_list_id.to_string()),
    ];
    let query = select(number.clone(), joins.into())
        .and_where(number.clone().is_not_null())
        .order_by_expr(number, Order::Asc)
        .take();
    let completed: Vec<Option<bool>> = c.fetch_column(&query).await?;
    let count = count(&completed);
    Ok(TachiyomiReadProgressDto {
        books_count: count.total,
        books_read_count: count.read,
        books_unread_count: count.unread,
        books_in_progress_count: count.in_progress,
        last_read_continuous_index: read_continuously(&completed) as i32,
    })
}
