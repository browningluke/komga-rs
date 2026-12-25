//! Access to the SQLite and PostgreSQL databases.
//!
//! Statements are built once with sea-query, and rendered for the current database.
//! Identifiers must be lowercase: SQLite ignores the case, PostgreSQL doesn't.
pub mod book_search_helper;
mod connection;
pub mod copy_to_postgresql;
pub mod dao;
mod databases;
pub mod migrate;
pub mod required_join;
mod search_operator_utils;
pub mod series_search_helper;
pub mod sql;
mod temp_table;
mod udf;

pub use connection::{Conn, Db, DbError, Dialect, Result, Row, SqliteOptions};
pub use databases::{Databases, postgres_options};
pub use temp_table::TempTable;
