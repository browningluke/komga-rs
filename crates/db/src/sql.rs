//! Helpers to build statements. Ports `infrastructure/jooq/Utils.kt`.
use crate::Dialect;
use sea_query::{Alias, Expr, ExprTrait, Func, NullOrdering, Order, SelectStatement, SimpleExpr};

pub fn no_case(e: impl Into<SimpleExpr>, dialect: Dialect) -> SimpleExpr {
    match dialect {
        Dialect::Sqlite => Expr::cust_with_exprs("? COLLATE NOCASE", [e.into()]),
        Dialect::Postgres => Func::lower(e.into()).into(),
    }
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

/// Null values are the smallest. It is the default for SQLite, but not for PostgreSQL.
pub fn order_by(q: &mut SelectStatement, e: impl Into<SimpleExpr>, order: Order) {
    let nulls = if matches!(order, Order::Desc) {
        NullOrdering::Last
    } else {
        NullOrdering::First
    };
    q.order_by_expr_with_nulls(e.into(), order, nulls);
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
