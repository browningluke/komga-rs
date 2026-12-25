//! Ports `TempTable.kt`.
use crate::connection::{Conn, Dialect, Result};
use komga_core::tsid;
use sea_query::{Alias, Expr, Func, Query, SelectStatement};

/// Values which are too many to be bound to a statement, to be used with a sub-select instead.
///
/// SQLite uses a temporary table, which must be dropped with [`TempTable::close`]. If there is an error before, the
/// table disappears with the transaction. PostgreSQL binds an array.
pub enum TempTable {
    Table(String),
    Array(Vec<String>),
}

impl TempTable {
    pub async fn new<S: Into<String>>(c: &mut Conn, values: impl IntoIterator<Item = S>) -> Result<Self> {
        let values = values.into_iter().map(Into::into);
        if c.dialect() == Dialect::Postgres {
            return Ok(TempTable::Array(values.collect()));
        }
        let name = format!("temp_{}", tsid::new_id());
        c.execute_script(&format!(
            "create temporary table {name} (string varchar not null primary key)"
        ))
        .await?;
        let mut values = values.peekable();
        while values.peek().is_some() {
            let mut insert = Query::insert();
            insert.into_table(Alias::new(&name)).columns(["string"]);
            for value in values.by_ref().take(crate::connection::MAX_BINDS) {
                insert.values_panic([value.into()]);
            }
            insert.on_conflict(sea_query::OnConflict::new().do_nothing().to_owned());
            c.execute(&insert).await?;
        }
        Ok(TempTable::Table(name))
    }

    pub fn select(&self) -> SelectStatement {
        let mut q = Query::select();
        match self {
            TempTable::Table(name) => q.column("string").from(Alias::new(name)),
            TempTable::Array(values) => q.expr(Func::cust("unnest").arg(Expr::val(values.clone()))),
        };
        q
    }

    pub async fn close(self, c: &mut Conn) -> Result<()> {
        if let TempTable::Table(name) = self {
            c.execute_script(&format!("drop table if exists {name}")).await?;
        }
        Ok(())
    }
}
