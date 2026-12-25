//! Ports `RequiredJoin.kt`.
use crate::sql::col;
use indexmap::IndexSet;
use sea_query::{Alias, Condition, DynIden, Expr, ExprTrait, IntoIden, JoinType, SelectStatement};

/// A table which needs to be joined for a condition to work.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RequiredJoin {
    BookMetadata,
    Media,
    /// Progress of a user. It is `read_progress` for books, and `read_progress_series` for series.
    ReadProgress(String),
    /// Books of a read list, with the alias [`rlb_alias`].
    ReadList(String),
    /// Series of a collection, with the alias [`cs_alias`].
    Collection(String),
    BookMetadataAggregation,
    SeriesMetadata,
}

pub type RequiredJoins = IndexSet<RequiredJoin>;

pub fn rlb_alias(read_list_id: &str) -> DynIden {
    Alias::new(format!("rlb_{read_list_id}")).into_iden()
}

pub fn cs_alias(collection_id: &str) -> DynIden {
    Alias::new(format!("cs_{collection_id}")).into_iden()
}

/// Adds joins to a query on books. `metadata` is the type of the joins for tables which have a row for each book.
pub fn join_books(q: &mut SelectStatement, joins: &RequiredJoins, metadata: JoinType) {
    let book_id = || col("book", "id");
    for join in joins {
        match join {
            RequiredJoin::BookMetadata => {
                q.join(metadata, "book_metadata", book_id().eq(col("book_metadata", "book_id")));
            }
            RequiredJoin::Media => {
                q.join(metadata, "media", book_id().eq(col("media", "book_id")));
            }
            RequiredJoin::SeriesMetadata => {
                let on = col("book", "series_id").eq(col("series_metadata", "series_id"));
                q.join(metadata, "series_metadata", on);
            }
            RequiredJoin::ReadProgress(user_id) => {
                let on = Condition::all()
                    .add(book_id().eq(col("read_progress", "book_id")))
                    .add(col("read_progress", "user_id").eq(user_id.as_str()));
                q.left_join("read_progress", on);
            }
            RequiredJoin::ReadList(id) => {
                let on = Condition::all()
                    .add(Expr::col((rlb_alias(id), "book_id")).eq(book_id()))
                    .add(Expr::col((rlb_alias(id), "readlist_id")).eq(id.as_str()));
                q.join_as(JoinType::LeftJoin, "readlist_book", rlb_alias(id), on);
            }
            // only for series
            RequiredJoin::BookMetadataAggregation | RequiredJoin::Collection(_) => {}
        }
    }
}

/// Adds joins to a query on series. `metadata` is the type of the join with the metadata of the series.
pub fn join_series(q: &mut SelectStatement, joins: &RequiredJoins, metadata: JoinType) {
    let series_id = || col("series", "id");
    for join in joins {
        match join {
            RequiredJoin::SeriesMetadata => {
                let on = series_id().eq(col("series_metadata", "series_id"));
                q.join(metadata, "series_metadata", on);
            }
            RequiredJoin::BookMetadataAggregation => {
                let on = series_id().eq(col("book_metadata_aggregation", "series_id"));
                q.left_join("book_metadata_aggregation", on);
            }
            RequiredJoin::ReadProgress(user_id) => {
                let on = Condition::all()
                    .add(series_id().eq(col("read_progress_series", "series_id")))
                    .add(col("read_progress_series", "user_id").eq(user_id.as_str()));
                q.left_join("read_progress_series", on);
            }
            RequiredJoin::Collection(id) => {
                let on = Condition::all()
                    .add(series_id().eq(Expr::col((cs_alias(id), "series_id"))))
                    .add(Expr::col((cs_alias(id), "collection_id")).eq(id.as_str()));
                q.join_as(JoinType::LeftJoin, "collection_series", cs_alias(id), on);
            }
            // only for books
            RequiredJoin::BookMetadata | RequiredJoin::Media | RequiredJoin::ReadList(_) => {}
        }
    }
}
