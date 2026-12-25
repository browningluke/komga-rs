//! Ports `TempTable.kt`.
use crate::connection::Dialect;
use sea_query::{Expr, Func, Query, SelectStatement};

/// Values which are too many to be bound to a statement one by one, to be used with a sub-select instead.
///
/// They are bound as a single value: an array for PostgreSQL, and JSON for SQLite. The original creates a temporary
/// table for SQLite, which would stay on the connection when a request is cancelled.
pub enum TempTable {
    Json(String),
    Array(Vec<String>),
}

impl TempTable {
    pub fn new<S: Into<String>>(dialect: Dialect, values: impl IntoIterator<Item = S>) -> Self {
        let values: Vec<String> = values.into_iter().map(Into::into).collect();
        match dialect {
            Dialect::Sqlite => TempTable::Json(serde_json::Value::from(values).to_string()),
            Dialect::Postgres => TempTable::Array(values),
        }
    }

    pub fn select(&self) -> SelectStatement {
        let mut q = Query::select();
        match self {
            TempTable::Json(json) => q
                .column("value")
                .from_function(Func::cust("json_each").arg(json.as_str()), "strings"),
            TempTable::Array(values) => q.expr(Func::cust("unnest").arg(Expr::val(values.clone()))),
        };
        q
    }

    /// The values as `string`, with their position as `rank`.
    pub fn select_ranked(&self) -> SelectStatement {
        let mut q = Query::select();
        match self {
            TempTable::Json(json) => q
                .expr_as(Expr::col("value"), "string")
                .expr_as(Expr::col("key"), "rank")
                .from_function(Func::cust("json_each").arg(json.as_str()), "strings")
                // with a limit SQLite stores the result and makes an index, instead of reading the JSON again for each row
                .limit(i64::MAX as u64),
            TempTable::Array(values) => q
                .expr_as(Expr::col("strings"), "string")
                .expr_as(Expr::cust("row_number() over ()"), "rank")
                .from_function(Func::cust("unnest").arg(Expr::val(values.clone())), "strings"),
        };
        q
    }
}
