//! Access to the SQLite and PostgreSQL databases.
//!
//! Statements are built once with sea-query, and rendered for the current database.
//! Identifiers must be lowercase: SQLite ignores the case, PostgreSQL doesn't.
mod connection;
pub mod dao;
pub mod migrate;
pub mod sql;
mod temp_table;
mod udf;

pub use connection::{Conn, Db, DbError, Dialect, Result, Row, SqliteOptions};
pub use temp_table::TempTable;
