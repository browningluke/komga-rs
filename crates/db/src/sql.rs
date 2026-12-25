//! Helpers to build statements. Ports `infrastructure/jooq/Utils.kt`.
use crate::{Dialect, TempTable};
use chrono::{NaiveDateTime, Timelike};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use komga_core::model::{AllowExclude, ContentRestrictions};
use komga_core::page::SortOrder;
use sea_query::{
    Alias, Asterisk, Condition, DeleteStatement, Expr, ExprTrait, Func, InsertStatement, JoinType, LikeExpr,
    NullOrdering, OnConflict, Order, Query, QueryBuilder, SelectStatement, SimpleExpr, UpdateStatement, Values,
};
use sea_query_sqlx::{SqlxBinder, SqlxValues};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Columns with their value.
pub type Fields = Vec<(&'static str, Expr)>;

pub fn col(table: &'static str, column: &'static str) -> Expr {
    Expr::col((table, column))
}

/// All the columns of a single table.
pub fn select_all(table: &'static str) -> SelectStatement {
    Query::select().column((table, Asterisk)).from(table).take()
}

pub fn insert(table: &'static str, fields: Fields) -> InsertStatement {
    let (columns, values): (Vec<_>, Vec<_>) = fields.into_iter().unzip();
    Query::insert()
        .into_table(table)
        .columns(columns)
        .values_panic(values)
        .take()
}

pub fn update(table: &'static str, fields: Fields) -> UpdateStatement {
    Query::update().table(table).values(fields).take()
}

pub fn delete(table: &'static str) -> DeleteStatement {
    Query::delete().from_table(table).take()
}

/// Inserts the result of a query, which must have the same number of columns.
pub fn insert_select<const N: usize>(
    table: &'static str,
    columns: [&'static str; N],
    query: SelectStatement,
) -> InsertStatement {
    let mut insert = Query::insert();
    insert.into_table(table).columns(columns);
    insert.select_from(query).expect("the number of columns is fixed");
    insert
}

/// When the row exists already, `columns` are overwritten with the values of the insert.
pub fn on_conflict_update(keys: &[&'static str], columns: &[&'static str]) -> OnConflict {
    OnConflict::columns(keys.iter().copied())
        .update_columns(columns.iter().copied())
        .to_owned()
}

/// A constant statement, when it's more readable than building it.
pub struct Raw(&'static str);

pub fn raw(sql: &'static str) -> Raw {
    Raw(sql)
}

impl SqlxBinder for Raw {
    fn build_sqlx<T: QueryBuilder>(&self, _: T) -> (String, SqlxValues) {
        (self.0.to_string(), SqlxValues(Values(vec![])))
    }
}

/// Ignores the case, for equality and sorting.
pub fn no_case(e: impl Into<SimpleExpr>, dialect: Dialect) -> SimpleExpr {
    let sql = match dialect {
        Dialect::Sqlite => "? COLLATE NOCASE",
        Dialect::Postgres => "$1 COLLATE nocase",
    };
    Expr::cust_with_exprs(sql, [e.into()])
}

/// Ignores case and accents, for equality.
pub fn unicode_1(e: impl Into<SimpleExpr>, dialect: Dialect) -> SimpleExpr {
    let sql = match dialect {
        Dialect::Sqlite => "? COLLATE COLLATION_UNICODE_1",
        Dialect::Postgres => "$1 COLLATE collation_unicode_1",
    };
    Expr::cust_with_exprs(sql, [e.into()])
}

pub fn equal_unicode_1(e: impl Into<SimpleExpr>, value: &str, dialect: Dialect) -> SimpleExpr {
    unicode_1(e, dialect).eq(value)
}

/// Ignores the case. The syntax is the one of the `regex` crate for SQLite.
pub fn like_regex(e: impl Into<SimpleExpr>, regex: &str, dialect: Dialect) -> SimpleExpr {
    let sql = match dialect {
        Dialect::Sqlite => "? REGEXP ?",
        Dialect::Postgres => "$1 ~* $2",
    };
    Expr::cust_with_exprs(sql, [e.into(), Expr::val(regex)])
}

/// For PostgreSQL the collation is declared on the columns.
pub fn unicode_3(e: impl Into<SimpleExpr>, dialect: Dialect) -> SimpleExpr {
    match dialect {
        Dialect::Sqlite => Expr::cust_with_exprs("? COLLATE COLLATION_UNICODE_3", [e.into()]),
        Dialect::Postgres => e.into(),
    }
}

pub fn strip_accents(e: impl Into<SimpleExpr>) -> SimpleExpr {
    Func::cust(Alias::new("udf_strip_accents")).arg(e.into()).into()
}

/// Same as `equalIgnoreCase` from jOOQ.
pub fn equal_ignore_case(e: impl Into<SimpleExpr>, value: &str) -> SimpleExpr {
    Expr::from(Func::lower(e.into())).eq(Func::lower(Expr::val(value)))
}

/// Same as `containsIgnoreCase` from jOOQ. SQLite only ignores the case of ASCII characters.
pub fn contains_ignore_case(e: impl Into<SimpleExpr>, value: &str, dialect: Dialect) -> SimpleExpr {
    like_ignore_case(e, "%", value, "%", dialect)
}

/// `before` and `after` are patterns, `value` is escaped.
pub fn like_ignore_case(
    e: impl Into<SimpleExpr>,
    before: &str,
    value: &str,
    after: &str,
    dialect: Dialect,
) -> SimpleExpr {
    let mut pattern = String::from(before);
    for c in value.chars() {
        if matches!(c, '!' | '%' | '_') {
            pattern.push('!');
        }
        pattern.push(c);
    }
    pattern.push_str(after);
    match dialect {
        Dialect::Sqlite => e.into().like(LikeExpr::new(pattern).escape('!')),
        Dialect::Postgres => Expr::cust_with_exprs("$1 ILIKE $2 ESCAPE '!'", [e.into(), Expr::val(pattern)]),
    }
}

/// Null values are the smallest. It is the default for SQLite, but not for PostgreSQL.
pub fn order_by(q: &mut SelectStatement, e: impl Into<SimpleExpr>, order: Order) {
    let nulls = if matches!(order, Order::Desc) {
        NullOrdering::Last
    } else {
        NullOrdering::First
    };
    q.order_by_expr_with_nulls(e.into(), order, nulls);
}

/// Sorts by the requested properties. Unknown ones are ignored. Returns whether there is any sort.
pub fn sort_by(q: &mut SelectStatement, sort: &[SortOrder], field: impl Fn(&str) -> Option<Expr>) -> bool {
    let mut sorted = false;
    for s in sort {
        if let Some(e) = field(&s.property) {
            order_by(q, e, if s.ascending { Order::Asc } else { Order::Desc });
            sorted = true;
        }
    }
    sorted
}

/// Sorts by the position in `ids`, which must have all the ids of the query.
pub fn order_by_relevance(q: &mut SelectStatement, ids: &TempTable, id: Expr, order: Order) {
    let on = id.eq(col("relevance", "string"));
    q.join_subquery(JoinType::LeftJoin, ids.select_ranked(), "relevance", on)
        .order_by_expr(col("relevance", "rank"), order);
}

/// PostgreSQL returns ties in any order, which can change between pages. SQLite keeps its order.
pub fn tie_breaker(q: &mut SelectStatement, dialect: Dialect, e: impl Into<SimpleExpr>) {
    if dialect == Dialect::Postgres {
        q.order_by_expr(e.into(), Order::Asc);
    }
}

pub fn count_all() -> SimpleExpr {
    Expr::cust("*").count()
}

/// The date of a file, which the original stores in milliseconds with SQLite, and in microseconds with PostgreSQL.
pub fn file_date(date: NaiveDateTime, dialect: Dialect) -> Expr {
    let truncated = date.with_nanosecond(date.nanosecond() / 1_000_000 * 1_000_000);
    match dialect {
        Dialect::Sqlite => truncated.unwrap_or(date).into(),
        Dialect::Postgres => date.into(),
    }
}

/// Requires a join with `series_metadata`.
pub fn restrictions(r: &ContentRestrictions) -> Condition {
    let age = || col("series_metadata", "age_rating");
    let with_label = |labels: Vec<&String>| {
        Query::select()
            .column("series_id")
            .from("series_metadata_sharing")
            .and_where(Expr::col("label").is_in(labels.into_iter().map(String::as_str)))
            .take()
    };
    let series_id = || col("series_metadata", "series_id");

    let mut allowed = Condition::any();
    let mut denied = Condition::all();
    match r.age_restriction {
        Some(a) if a.restriction == AllowExclude::AllowOnly => {
            allowed = allowed.add(age().is_not_null().and(age().lte(a.age)));
        }
        Some(a) => denied = denied.add(age().is_null().or(age().lt(a.age))),
        None => {}
    }
    if !r.labels_allow.is_empty() {
        allowed = allowed.add(series_id().in_subquery(with_label(r.labels_allow.iter().collect())));
    }
    if !r.labels_exclude.is_empty() {
        denied = denied.add(series_id().not_in_subquery(with_label(r.labels_exclude.iter().collect())));
    }
    if allowed.is_empty() {
        denied
    } else {
        denied.add(allowed)
    }
}

/// Returns `None` if the value can't be serialized, like the original.
pub fn serialize_json_gz(value: &impl Serialize) -> Option<Vec<u8>> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    serde_json::to_writer(&mut gz, value).ok()?;
    gz.finish().ok()
}

/// Returns `None` if the content is invalid, like the original.
pub fn deserialize_json_gz<T: DeserializeOwned>(gz: &[u8]) -> Option<T> {
    serde_json::from_reader(std::io::BufReader::new(GzDecoder::new(gz))).ok()
}
