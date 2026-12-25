//! Conditions for the operators of a search. Ports `SearchOperatorUtils.kt`.
use crate::Dialect;
use crate::required_join::{RequiredJoin, RequiredJoins};
use crate::sql::{self, col, equal_unicode_1};
use chrono::{NaiveDate, TimeDelta, Utc};
use komga_core::language::strip_accents;
use komga_core::search::{
    BooleanOp, DateOp, Equality, EqualityNullable, IsoDuration, Numeric, NumericNullable, SearchContext, StringOp,
};
use sea_query::{Condition, Expr, ExprTrait, Query, SelectStatement};

/// `None` is no condition at all: it is ignored when combined with others, which is not the same as always true.
pub(crate) type SearchExpr = Option<Expr>;

pub(crate) fn never() -> Expr {
    Expr::cust("1 = 0")
}

pub(crate) fn any_of(conditions: Vec<SearchExpr>) -> SearchExpr {
    combine(Condition::any(), conditions)
}

pub(crate) fn all_of(conditions: Vec<SearchExpr>) -> SearchExpr {
    combine(Condition::all(), conditions)
}

fn combine(empty: Condition, conditions: Vec<SearchExpr>) -> SearchExpr {
    let combined = conditions.into_iter().flatten().fold(empty, Condition::add);
    (!combined.is_empty()).then(|| combined.into())
}

/// Adds the restrictions of the user to a search. `library_id` is the column with the id of the library.
pub(crate) fn with_context(
    search: SearchExpr,
    context: &SearchContext,
    joins: &mut RequiredJoins,
    library_id: Expr,
) -> Condition {
    let mut condition = Condition::all().add_option(search);
    if context.restrictions.is_restricted() {
        joins.insert(RequiredJoin::SeriesMetadata);
        condition = condition.add(sql::restrictions(&context.restrictions));
    }
    condition.add_option(context.library_ids.as_ref().map(|ids| library_id.is_in(ids)))
}

pub(crate) fn equality<T>(op: &Equality<T>, field: Expr, value: impl Fn(&T) -> Expr) -> Expr {
    match op {
        Equality::Is { value: v } => field.eq(value(v)),
        Equality::IsNot { value: v } => field.ne(value(v)),
    }
}

/// Ignores case and accents.
pub(crate) fn equality_unicode_1(op: &Equality<String>, field: Expr, dialect: Dialect) -> Expr {
    match op {
        Equality::Is { value } => equal_unicode_1(field, value, dialect),
        Equality::IsNot { value } => sql::unicode_1(field, dialect).ne(value.as_str()),
    }
}

/// Whether the id is in the result of a query on a child table.
pub(crate) fn equality_in<T>(op: &Equality<T>, id: Expr, select: impl Fn(&T) -> SelectStatement) -> Expr {
    match op {
        Equality::Is { value } => id.in_subquery(select(value)),
        Equality::IsNot { value } => id.not_in_subquery(select(value)),
    }
}

/// Values stored in child tables, which have the columns `id` and `value`.
pub(crate) fn child_equality(
    op: &EqualityNullable<String>,
    id: Expr,
    tables: &[&'static str],
    id_column: &'static str,
    value_column: &'static str,
    dialect: Dialect,
) -> Expr {
    let select = |value: Option<&str>| {
        let mut queries = tables.iter().map(|table| {
            let field = col(table, value_column);
            Query::select()
                .column((*table, id_column))
                .from(*table)
                .and_where(match value {
                    Some(value) => equal_unicode_1(field, value, dialect),
                    None => field.is_not_null(),
                })
                .take()
        });
        let first = queries.next().expect("there is at least one table");
        queries.fold(first, |mut q, other| {
            q.union(sea_query::UnionType::Distinct, other).take()
        })
    };
    match op {
        EqualityNullable::Is { value } => id.in_subquery(select(Some(value))),
        EqualityNullable::IsNot { value } => id.not_in_subquery(select(Some(value))),
        EqualityNullable::IsNull => id.not_in_subquery(select(None)),
        EqualityNullable::IsNotNull => id.in_subquery(select(None)),
    }
}

/// Ids of a child table where all the columns which have a value are equal to it.
pub(crate) fn select_matching(
    table: &'static str,
    id_column: &'static str,
    values: [(&'static str, &Option<String>); 2],
    dialect: Dialect,
) -> SelectStatement {
    let mut q = Query::select().column((table, id_column)).from(table).take();
    for (column, value) in values {
        q.and_where_option(value.as_ref().map(|v| equal_unicode_1(col(table, column), v, dialect)));
    }
    q
}

pub(crate) fn string(op: &StringOp, field: Expr, dialect: Dialect) -> Expr {
    let like = |field, before, value: &str, after| {
        let value = strip_accents(value);
        sql::like_ignore_case(sql::strip_accents(field), before, &value, after, dialect)
    };
    match op {
        StringOp::Is { value } => equal_unicode_1(field, value, dialect),
        StringOp::IsNot { value } => sql::unicode_1(field, dialect).ne(value.as_str()),
        StringOp::Contains { value } => like(field, "%", value, "%"),
        StringOp::DoesNotContain { value } => like(field, "%", value, "%").not(),
        StringOp::BeginsWith { value } => like(field, "", value, "%"),
        StringOp::DoesNotBeginWith { value } => like(field, "", value, "%").not(),
        StringOp::EndsWith { value } => like(field, "%", value, ""),
        StringOp::DoesNotEndWith { value } => like(field, "%", value, "").not(),
    }
}

/// Dates are limited to years which can be compared by all databases.
fn days_ago(duration: &IsoDuration) -> NaiveDate {
    let (min, max) = (
        NaiveDate::from_ymd_opt(1, 1, 1).expect("valid date"),
        NaiveDate::from_ymd_opt(9999, 12, 31).expect("valid date"),
    );
    let limit = if duration.days > 0 { min } else { max };
    TimeDelta::try_days(duration.days)
        .and_then(|d| Utc::now().date_naive().checked_sub_signed(d))
        .unwrap_or(limit)
        .clamp(min, max)
}

pub(crate) fn date(op: &DateOp, field: Expr) -> Expr {
    match op {
        DateOp::After { date_time } => field.gt(date_time.naive_utc().date()),
        DateOp::Before { date_time } => field.lt(date_time.naive_utc().date()),
        DateOp::IsInTheLast { duration } => field.gt(days_ago(duration)),
        DateOp::IsNotInTheLast { duration } => field.lt(days_ago(duration)),
        DateOp::IsNull => field.is_null(),
        DateOp::IsNotNull => field.is_not_null(),
    }
}

/// Like in the original, the limits of ranges are included.
pub(crate) fn numeric_nullable(op: &NumericNullable<i32>, field: Expr) -> Expr {
    match *op {
        NumericNullable::Is { value } => field.eq(value),
        NumericNullable::IsNot { value } => field.clone().ne(value).or(field.is_null()),
        NumericNullable::GreaterThan { value } => field.gte(value),
        NumericNullable::LessThan { value } => field.lte(value),
        NumericNullable::IsNull => field.is_null(),
        NumericNullable::IsNotNull => field.is_not_null(),
    }
}

/// Like in the original, the limits of ranges are included.
pub(crate) fn numeric(op: &Numeric<f32>, field: Expr) -> Expr {
    match *op {
        Numeric::Is { value } => field.eq(value),
        Numeric::IsNot { value } => field.ne(value),
        Numeric::GreaterThan { value } => field.gte(value),
        Numeric::LessThan { value } => field.lte(value),
    }
}

pub(crate) fn boolean(op: BooleanOp, field: Expr) -> Expr {
    field.eq(op == BooleanOp::IsTrue)
}

/// Whether a nullable date is set.
pub(crate) fn is_set(op: BooleanOp, field: Expr) -> Expr {
    match op {
        BooleanOp::IsTrue => field.is_not_null(),
        BooleanOp::IsFalse => field.is_null(),
    }
}
