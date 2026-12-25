//! Access to the SQLite and PostgreSQL databases.
//!
//! Statements are built once with sea-query, and rendered for the current database.
//! Identifiers must be lowercase: SQLite ignores the case, PostgreSQL doesn't.
mod connection;
pub mod migrate;
pub mod sql;
mod udf;

pub use connection::{Conn, Db, DbError, Dialect, Result, Row, SqliteOptions};
