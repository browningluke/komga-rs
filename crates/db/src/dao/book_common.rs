//! Ports `BookCommonDao.kt`.
use crate::sql::{self, col};
use komga_core::model::ContentRestrictions;
use sea_query::{CommonTableExpression, Condition, Expr, ExprTrait, Func, Query, SelectStatement, WithClause};

pub struct BooksOnDeck {
    /// Has joins with `book`, `media`, `book_metadata`, `series_metadata`, and `read_progress`.
    pub query: SelectStatement,
    /// To sort the query.
    pub most_recent_read_date: Expr,
    /// Selects the most recent of these dates.
    pub most_recent_read_date_query: SelectStatement,
}

fn materialized(name: &'static str, query: SelectStatement) -> CommonTableExpression {
    CommonTableExpression::new()
        .table_name(name)
        .query(query)
        .materialized(true)
        .to_owned()
}

/// On Deck books are the first unread book in a series that has at least one book read, but is not in progress.
/// The caller adds the columns to `query`.
pub fn get_books_on_deck_query(
    user_id: &str,
    restrictions: &ContentRestrictions,
    filter_on_library_ids: Option<&[String]>,
) -> BooksOnDeck {
    // On Deck series
    let series = Query::select()
        .expr_as(col("series", "id"), "id")
        .expr_as(
            col("read_progress_series", "most_recent_read_date"),
            "most_recent_read_date",
        )
        .from("series")
        .inner_join(
            "read_progress_series",
            Condition::all()
                .add(col("series", "id").eq(col("read_progress_series", "series_id")))
                .add(col("read_progress_series", "user_id").eq(user_id)),
        )
        .inner_join(
            "series_metadata",
            col("series", "id").eq(col("series_metadata", "series_id")),
        )
        .and_where(col("read_progress_series", "in_progress_count").eq(0))
        .and_where(col("read_progress_series", "read_count").ne(col("series", "book_count")))
        .cond_where(sql::restrictions(restrictions))
        .and_where_option(filter_on_library_ids.map(|ids| col("series", "library_id").is_in(ids)))
        .take();
    let on_deck_ids = Query::select().column("id").from("cte_series").take();
    // unread books of these series
    let books = Query::select()
        .expr_as(col("book", "id"), "book_id")
        .expr_as(col("book", "series_id"), "series_id")
        .expr_as(col("book_metadata", "number_sort"), "number_sort")
        .from("book")
        .inner_join("book_metadata", col("book", "id").eq(col("book_metadata", "book_id")))
        .left_join(
            "read_progress",
            Condition::all()
                .add(col("book", "id").eq(col("read_progress", "book_id")))
                .add(col("read_progress", "user_id").eq(user_id)),
        )
        // the original checks `completed`, but PostgreSQL then expects a single row, and compares all books with each other
        .and_where(col("read_progress", "book_id").is_null())
        .and_where(col("book", "series_id").in_subquery(on_deck_ids))
        .take();

    let with_series = WithClause::new().cte(materialized("cte_series", series)).to_owned();
    let with_books = with_series.clone().cte(materialized("cte_books", books)).to_owned();

    // finding the first unread book by number_sort is similar to finding the greatest-n-per-group:
    // the first book is the one for which no book exists in the same series with a smaller number
    let is_smaller = col("b1", "number_sort")
        .gt(col("b2", "number_sort"))
        .or(col("b1", "number_sort")
            .eq(col("b2", "number_sort"))
            .and(col("b1", "book_id").gt(col("b2", "book_id"))));
    let query = Query::select()
        .with_cte(with_books)
        .from("cte_series")
        .join_as(
            sea_query::JoinType::InnerJoin,
            "cte_books",
            "b1",
            col("cte_series", "id").eq(col("b1", "series_id")),
        )
        .join_as(
            sea_query::JoinType::LeftJoin,
            "cte_books",
            "b2",
            Condition::all()
                .add(col("b1", "series_id").eq(col("b2", "series_id")))
                .add(is_smaller),
        )
        .inner_join("book", col("b1", "book_id").eq(col("book", "id")))
        .inner_join("media", col("book", "id").eq(col("media", "book_id")))
        .inner_join("book_metadata", col("book", "id").eq(col("book_metadata", "book_id")))
        .inner_join(
            "series_metadata",
            col("book", "series_id").eq(col("series_metadata", "series_id")),
        )
        // On Deck books are unread, so all values are null. The join allows to select the same columns as other queries.
        // The condition on the book is not in the original: without it, SQLite reads the whole table for each row.
        .left_join(
            "read_progress",
            Condition::all()
                .add(col("book", "id").eq(col("read_progress", "book_id")))
                .add(Expr::cust("1 = 0")),
        )
        .and_where(col("b2", "book_id").is_null())
        .take();
    let most_recent_read_date = col("cte_series", "most_recent_read_date");
    BooksOnDeck {
        query,
        most_recent_read_date_query: Query::select()
            .with_cte(with_series)
            .expr(Func::max(most_recent_read_date.clone()))
            .from("cte_series")
            .take(),
        most_recent_read_date,
    }
}
