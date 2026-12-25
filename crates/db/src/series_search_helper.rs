//! Ports `SeriesSearchHelper.kt`.
use crate::Dialect;
use crate::required_join::{RequiredJoin, RequiredJoins, cs_alias};
use crate::search_operator_utils::{self as op, SearchExpr};
use crate::sql::col;
use komga_core::model::ReadStatus;
use komga_core::search::{BooleanOp, Equality, SearchContext, SeriesCondition};
use sea_query::{Condition, Expr, ExprTrait, Query};

/// The condition for a search, restricted to what the user can see, and the tables it needs in addition to `series`.
pub fn to_condition(
    search: Option<&SeriesCondition>,
    context: &SearchContext,
    dialect: Dialect,
) -> (Condition, RequiredJoins) {
    let mut joins = RequiredJoins::new();
    let search = search.and_then(|s| to_expr(s, context, dialect, &mut joins));
    let condition = op::with_context(search, context, &mut joins, col("series", "library_id"));
    (condition, joins)
}

fn to_expr(
    search: &SeriesCondition,
    context: &SearchContext,
    dialect: Dialect,
    joins: &mut RequiredJoins,
) -> SearchExpr {
    let id = || col("series", "id");
    let mut all = |conditions: &[SeriesCondition]| -> Vec<SearchExpr> {
        let conditions = conditions.iter();
        conditions.map(|c| to_expr(c, context, dialect, joins)).collect()
    };
    Some(match search {
        SeriesCondition::AllOf(conditions) => return op::all_of(all(conditions)),
        SeriesCondition::AnyOf(conditions) => return op::any_of(all(conditions)),
        SeriesCondition::LibraryId(o) => op::equality(o, col("series", "library_id"), |v| v.as_str().into()),
        SeriesCondition::Deleted(o) => op::is_set(*o, col("series", "deleted_date")),
        SeriesCondition::ReleaseDate(o) => {
            joins.insert(RequiredJoin::BookMetadataAggregation);
            op::date(o, col("book_metadata_aggregation", "release_date"))
        }
        SeriesCondition::ReadStatus(o) => {
            let Some(user_id) = &context.user_id else {
                tracing::warn!("search by read status without a user");
                return Some(op::never());
            };
            joins.insert(RequiredJoin::ReadProgress(user_id.clone()));
            read_status(o)
        }
        SeriesCondition::SeriesStatus(o) => {
            joins.insert(RequiredJoin::SeriesMetadata);
            op::equality(o, col("series_metadata", "status"), |v| v.as_str().into())
        }
        SeriesCondition::Tag(o) => {
            let tables = ["series_metadata_tag", "book_metadata_aggregation_tag"];
            op::child_equality(o, id(), &tables, "series_id", "tag", dialect)
        }
        SeriesCondition::Author(o) => op::equality_in(o, id(), |v| {
            let values = [("name", &v.name), ("role", &v.role)];
            op::select_matching("book_metadata_aggregation_author", "series_id", values, dialect)
        }),
        SeriesCondition::NotableEntity(o) => op::equality_in(o, id(), |v| {
            let table = "book_metadata_aggregation_notable_entities";
            op::select_matching(table, "series_id", [("name", &v.name), ("kind", &v.kind)], dialect)
        }),
        SeriesCondition::OneShot(o) => op::boolean(*o, col("series", "oneshot")),
        SeriesCondition::AgeRating(o) => {
            joins.insert(RequiredJoin::SeriesMetadata);
            op::numeric_nullable(o, col("series_metadata", "age_rating"))
        }
        // a join allows to sort by the number in the collection
        SeriesCondition::CollectionId(Equality::Is { value }) => {
            joins.insert(RequiredJoin::Collection(value.clone()));
            Expr::col((cs_alias(value), "collection_id")).eq(value.as_str())
        }
        SeriesCondition::CollectionId(Equality::IsNot { value }) => {
            let series = Query::select()
                .column("series_id")
                .from("collection_series")
                .and_where(Expr::col("collection_id").eq(value.as_str()))
                .take();
            id().not_in_subquery(series)
        }
        // series without a total number of books are neither
        SeriesCondition::Complete(o) => {
            joins.insert(RequiredJoin::SeriesMetadata);
            let (total, count) = (col("series_metadata", "total_book_count"), col("series", "book_count"));
            match o {
                BooleanOp::IsTrue => total.eq(count),
                BooleanOp::IsFalse => total.ne(count),
            }
        }
        SeriesCondition::Genre(o) => {
            op::child_equality(o, id(), &["series_metadata_genre"], "series_id", "genre", dialect)
        }
        SeriesCondition::SharingLabel(o) => {
            op::child_equality(o, id(), &["series_metadata_sharing"], "series_id", "label", dialect)
        }
        SeriesCondition::Language(o) => {
            joins.insert(RequiredJoin::SeriesMetadata);
            op::equality_unicode_1(o, col("series_metadata", "language"), dialect)
        }
        SeriesCondition::Publisher(o) => {
            joins.insert(RequiredJoin::SeriesMetadata);
            op::equality_unicode_1(o, col("series_metadata", "publisher"), dialect)
        }
        SeriesCondition::Title(o) => {
            joins.insert(RequiredJoin::SeriesMetadata);
            op::string(o, col("series_metadata", "title"), dialect)
        }
        SeriesCondition::TitleSort(o) => {
            joins.insert(RequiredJoin::SeriesMetadata);
            op::string(o, col("series_metadata", "title_sort"), dialect)
        }
    })
}

/// Like in the original, a series is in progress as soon as it has a progress, and is not read.
fn read_status(o: &Equality<ReadStatus>) -> Expr {
    let read_count = || col("read_progress_series", "read_count");
    let book_count = col("series", "book_count");
    match o {
        Equality::Is { value } => match value {
            ReadStatus::Unread => read_count().is_null(),
            ReadStatus::Read => read_count().eq(book_count),
            ReadStatus::InProgress => read_count().ne(book_count),
        },
        Equality::IsNot { value } => match value {
            ReadStatus::Unread => read_count().is_not_null(),
            ReadStatus::Read => read_count().ne(book_count).or(read_count().is_null()),
            ReadStatus::InProgress => read_count().eq(book_count).or(read_count().is_null()),
        },
    }
}
