//! Ports `BookSearchHelper.kt`.
use crate::Dialect;
use crate::required_join::{RequiredJoin, RequiredJoins, rlb_alias};
use crate::search_operator_utils::{self as op, SearchExpr};
use crate::sql::{self, col};
use komga_core::model::{MediaType, ReadStatus};
use komga_core::search::{BookCondition, Equality, PosterMatch, SearchContext};
use sea_query::{Condition, Expr, ExprTrait, Query, SelectStatement};

/// The condition for a search, restricted to what the user can see, and the tables it needs in addition to `book`.
pub fn to_condition(
    search: Option<&BookCondition>,
    context: &SearchContext,
    dialect: Dialect,
) -> (Condition, RequiredJoins) {
    let mut joins = RequiredJoins::new();
    let search = search.and_then(|s| to_expr(s, context, dialect, &mut joins));
    let condition = op::with_context(search, context, &mut joins, col("book", "library_id"));
    (condition, joins)
}

fn to_expr(search: &BookCondition, context: &SearchContext, dialect: Dialect, joins: &mut RequiredJoins) -> SearchExpr {
    let id = || col("book", "id");
    let mut all = |conditions: &[BookCondition]| -> Vec<SearchExpr> {
        let conditions = conditions.iter();
        conditions.map(|c| to_expr(c, context, dialect, joins)).collect()
    };
    Some(match search {
        BookCondition::AllOf(conditions) => return op::all_of(all(conditions)),
        BookCondition::AnyOf(conditions) => return op::any_of(all(conditions)),
        BookCondition::LibraryId(o) => op::equality(o, col("book", "library_id"), |v| v.as_str().into()),
        BookCondition::SeriesId(o) => op::equality(o, col("book", "series_id"), |v| v.as_str().into()),
        // a join allows to sort by the number in the read list
        BookCondition::ReadListId(Equality::Is { value }) => {
            joins.insert(RequiredJoin::ReadList(value.clone()));
            Expr::col((rlb_alias(value), "readlist_id")).eq(value.as_str())
        }
        BookCondition::ReadListId(Equality::IsNot { value }) => {
            let books = Query::select()
                .column("book_id")
                .from("readlist_book")
                .and_where(Expr::col("readlist_id").eq(value.as_str()))
                .take();
            id().not_in_subquery(books)
        }
        BookCondition::Title(o) => {
            joins.insert(RequiredJoin::BookMetadata);
            op::string(o, col("book_metadata", "title"), dialect)
        }
        BookCondition::Deleted(o) => op::is_set(*o, col("book", "deleted_date")),
        BookCondition::ReleaseDate(o) => {
            joins.insert(RequiredJoin::BookMetadata);
            op::date(o, col("book_metadata", "release_date"))
        }
        BookCondition::NumberSort(o) => {
            joins.insert(RequiredJoin::BookMetadata);
            op::numeric(o, col("book_metadata", "number_sort"))
        }
        BookCondition::ReadStatus(o) => {
            let Some(user_id) = &context.user_id else {
                tracing::warn!("search by read status without a user");
                return Some(op::never());
            };
            joins.insert(RequiredJoin::ReadProgress(user_id.clone()));
            read_status(o)
        }
        BookCondition::MediaStatus(o) => {
            joins.insert(RequiredJoin::Media);
            op::equality(o, col("media", "status"), |v| v.as_str().into())
        }
        BookCondition::MediaProfile(o) => {
            joins.insert(RequiredJoin::Media);
            let field = col("media", "media_type");
            match o {
                Equality::Is { value } => field.is_in(MediaType::matching_profile(*value).map(MediaType::as_str)),
                Equality::IsNot { value } => {
                    field.is_not_in(MediaType::matching_profile(*value).map(MediaType::as_str))
                }
            }
        }
        BookCondition::Tag(o) => op::child_equality(o, id(), &["book_metadata_tag"], "book_id", "tag", dialect),
        BookCondition::Author(o) => op::equality_in(o, id(), |v| {
            let values = [("name", &v.name), ("role", &v.role)];
            op::select_matching("book_metadata_author", "book_id", values, dialect)
        }),
        BookCondition::NotableEntity(o) => op::equality_in(o, id(), |v| {
            let values = [("name", &v.name), ("kind", &v.kind)];
            op::select_matching("book_metadata_notable_entities", "book_id", values, dialect)
        }),
        BookCondition::Poster(Equality::Is { value } | Equality::IsNot { value })
            if *value == PosterMatch::default() =>
        {
            return None;
        }
        BookCondition::Poster(o) => op::equality_in(o, id(), select_posters),
        BookCondition::OneShot(o) => op::boolean(*o, col("book", "oneshot")),
    })
}

fn read_status(o: &Equality<ReadStatus>) -> Expr {
    let completed = || col("read_progress", "completed");
    match o {
        Equality::Is { value } => match value {
            ReadStatus::Unread => completed().is_null(),
            ReadStatus::Read => completed().eq(true),
            ReadStatus::InProgress => completed().eq(false),
        },
        Equality::IsNot { value } => match value {
            ReadStatus::Unread => completed().is_not_null(),
            ReadStatus::Read => completed().is_null().or(completed().eq(false)),
            ReadStatus::InProgress => completed().eq(true).or(completed().is_null()),
        },
    }
}

fn select_posters(poster: &PosterMatch) -> SelectStatement {
    Query::select()
        .column("book_id")
        .from("thumbnail_book")
        .and_where_option(
            poster
                .kind
                .map(|k| sql::equal_ignore_case(Expr::col("type"), k.as_str())),
        )
        .and_where_option(poster.selected.map(|s| Expr::col("selected").eq(s)))
        .take()
}
