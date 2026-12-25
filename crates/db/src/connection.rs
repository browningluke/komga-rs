use crate::{sql, udf};
use chrono::NaiveDateTime;
use futures::future::BoxFuture;
use komga_core::language::to_millis;
use komga_core::page::{Page, Pageable};
use sea_query::{Expr, OnConflict, PostgresQueryBuilder, Query, SelectStatement, SqliteQueryBuilder};
use sea_query_sqlx::{SqlxBinder, SqlxValues};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions, PgRow};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow};
use sqlx::{
    AssertSqlSafe, Column, Connection, PgConnection, PgPool, Postgres, Sqlite, SqliteConnection, SqlitePool,
    Transaction,
};
use std::fmt::Display;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
    #[error("column not found: {0}")]
    ColumnNotFound(String),
    #[error("migration failed: {0}")]
    Migration(String),
    #[error("invalid data: {0}")]
    InvalidData(String),
    #[error("{0}")]
    Copy(String),
}

impl DbError {
    pub fn is_unique_violation(&self) -> bool {
        matches!(self, DbError::Sqlx(sqlx::Error::Database(e)) if e.is_unique_violation())
    }
}

impl From<DbError> for komga_core::Error {
    fn from(error: DbError) -> Self {
        komga_core::Error::internal(error)
    }
}

/// Values in a single statement. SQLite allows 32766, PostgreSQL 65535.
pub(crate) const MAX_BINDS: usize = 30_000;

/// How long [`Db::check`] waits for a connection of the pool.
const BUSY_TIMEOUT: Duration = Duration::from_millis(500);

pub type Result<T, E = DbError> = std::result::Result<T, E>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    Sqlite,
    Postgres,
}

#[derive(Clone, Debug)]
enum Pool {
    Sqlite(SqlitePool),
    Postgres(PgPool),
}

/// A database, with separate pools for reads and writes.
///
/// Writes are serialized: the write pool has a single connection by default.
#[derive(Clone, Debug)]
pub struct Db {
    ro: Pool,
    rw: Pool,
    schema: Option<String>,
}

#[derive(Clone, Debug)]
pub struct SqliteOptions {
    /// Path of the file, or `None` for a private in-memory database.
    pub file: Option<String>,
    pub journal_mode: Option<SqliteJournalMode>,
    pub busy_timeout: Option<Duration>,
    pub pragmas: Vec<(String, String)>,
    pub read_pool_size: u32,
}

impl Default for SqliteOptions {
    fn default() -> Self {
        SqliteOptions {
            file: None,
            journal_mode: Some(SqliteJournalMode::Wal),
            busy_timeout: None,
            pragmas: vec![],
            read_pool_size: 1,
        }
    }
}

impl Db {
    pub async fn sqlite(options: SqliteOptions) -> Result<Db> {
        let mut connect = SqliteConnectOptions::new()
            .create_if_missing(true)
            .foreign_keys(true)
            .busy_timeout(options.busy_timeout.unwrap_or(Duration::from_secs(3)))
            .collation("COLLATION_UNICODE_1", udf::compare_unicode_1)
            .collation("COLLATION_UNICODE_3", udf::compare_unicode_3);
        connect = match &options.file {
            Some(f) => connect.filename(f),
            None => connect.in_memory(true),
        };
        if let Some(mode) = options.journal_mode {
            connect = connect.journal_mode(mode);
        }
        for (k, v) in options.pragmas {
            connect = connect.pragma(k, v);
        }
        let pool = |size: u32| {
            SqlitePoolOptions::new()
                .max_connections(size)
                // an in-memory database disappears with its connection
                .min_connections(if options.file.is_none() { 1 } else { 0 })
                .idle_timeout(None)
                .max_lifetime(None)
                // a file is always there, and each check waits for the thread of the connection
                .test_before_acquire(false)
                .after_connect(|conn, _| {
                    Box::pin(async move {
                        let mut handle = conn.lock_handle().await?;
                        // the handle is locked, so nothing else uses the connection
                        unsafe { udf::register(handle.as_raw_handle().as_ptr()) }.map_err(sqlx::Error::Protocol)
                    })
                })
        };
        let rw = pool(1).connect_with(connect.clone()).await?;
        let separate = options.file.is_some() && options.journal_mode == Some(SqliteJournalMode::Wal);
        let ro = if separate {
            pool(options.read_pool_size.max(1)).connect_with(connect).await?
        } else {
            rw.clone()
        };
        Ok(Db {
            ro: Pool::Sqlite(ro),
            rw: Pool::Sqlite(rw),
            schema: None,
        })
    }

    /// The schema is set as the search path.
    pub async fn postgres(connect: PgConnectOptions, schema: &str, read_pool: u32, write_pool: u32) -> Result<Db> {
        // dates are stored as UTC in columns without timezone
        let connect = connect.options([("search_path", schema), ("timezone", "UTC")]);
        let pool = |size: u32| PgPoolOptions::new().max_connections(size).connect_with(connect.clone());
        Ok(Db {
            ro: Pool::Postgres(pool(read_pool).await?),
            rw: Pool::Postgres(pool(write_pool).await?),
            schema: Some(schema.to_string()),
        })
    }

    pub fn dialect(&self) -> Dialect {
        match self.rw {
            Pool::Sqlite(_) => Dialect::Sqlite,
            Pool::Postgres(_) => Dialect::Postgres,
        }
    }

    /// Only for PostgreSQL.
    pub(crate) fn schema(&self) -> Option<&str> {
        self.schema.as_deref()
    }

    /// A connection for reads only.
    pub async fn read(&self) -> Result<Conn> {
        Ok(Conn(match &self.ro {
            Pool::Sqlite(p) => Inner::Sqlite(p.acquire().await?),
            Pool::Postgres(p) => Inner::Postgres(p.acquire().await?),
        }))
    }

    /// Starts a transaction, which is rolled back unless [`Conn::commit`] is called.
    /// Never call this while holding another transaction: there is a single write connection.
    pub async fn begin(&self) -> Result<Conn> {
        Ok(Conn(match &self.rw {
            Pool::Sqlite(p) => Inner::SqliteTx(p.begin().await?),
            Pool::Postgres(p) => Inner::PostgresTx(p.begin().await?),
        }))
    }

    /// The write connection, without a transaction.
    pub async fn write(&self) -> Result<Conn> {
        Ok(Conn(match &self.rw {
            Pool::Sqlite(p) => Inner::Sqlite(p.acquire().await?),
            Pool::Postgres(p) => Inner::Postgres(p.acquire().await?),
        }))
    }

    /// Whether the database can be used. A connection which is busy, because a scan writes for example, is not a failure:
    /// then the check uses a new one. Takes a bit more than `timeout` at most.
    pub async fn check(&self, for_writes: bool, timeout: Duration) -> Result<()> {
        let pool = if for_writes { &self.rw } else { &self.ro };
        let acquire = async {
            match pool {
                Pool::Sqlite(p) => p.acquire().await?.ping().await,
                // checked when it is taken from the pool
                Pool::Postgres(p) => p.acquire().await.map(drop),
            }
        };
        let acquired = tokio::time::timeout(BUSY_TIMEOUT, acquire).await;
        if let Ok(acquired) = acquired {
            return Ok(acquired?);
        }
        let connect = async {
            match pool {
                Pool::Sqlite(p) => {
                    let options = p.connect_options();
                    // nobody else can open a private database in memory, which can't fail either
                    if options.get_filename() == Path::new(":memory:") {
                        return Ok(());
                    }
                    let options = (*options).clone().create_if_missing(false);
                    let mut connection = SqliteConnection::connect_with(&options).await?;
                    // opening a file doesn't read it
                    sqlx::query("select count(*) from sqlite_master")
                        .execute(&mut connection)
                        .await?;
                    connection.close().await
                }
                Pool::Postgres(p) => PgConnection::connect_with(&p.connect_options()).await?.close().await,
            }
        };
        let timed_out = |_| sqlx::Error::PoolTimedOut;
        Ok(tokio::time::timeout(timeout, connect).await.map_err(timed_out)??)
    }

    pub async fn close(&self) {
        for pool in [&self.ro, &self.rw] {
            match pool {
                Pool::Sqlite(p) => p.close().await,
                Pool::Postgres(p) => p.close().await,
            }
        }
    }
}

enum Inner {
    Sqlite(sqlx::pool::PoolConnection<Sqlite>),
    SqliteTx(Transaction<'static, Sqlite>),
    Postgres(sqlx::pool::PoolConnection<Postgres>),
    PostgresTx(Transaction<'static, Postgres>),
}

/// A connection or a transaction. DAO functions take a `&mut Conn`, so they can be combined in a transaction.
pub struct Conn(Inner);

macro_rules! on_connection {
    ($self:expr, sqlite $s:ident => $se:expr, postgres $p:ident => $pe:expr) => {
        match &mut $self.0 {
            Inner::Sqlite(c) => {
                let $s = &mut **c;
                $se
            }
            Inner::SqliteTx(c) => {
                let $s = &mut **c;
                $se
            }
            Inner::Postgres(c) => {
                let $p = &mut **c;
                $pe
            }
            Inner::PostgresTx(c) => {
                let $p = &mut **c;
                $pe
            }
        }
    };
}

/// Statements with many values are not worth keeping, and use memory.
fn is_cacheable(sql: &AssertSqlSafe<String>) -> bool {
    sql.0.len() < 8192
}

macro_rules! query {
    ($sql:ident, $values:ident) => {{
        let persistent = is_cacheable(&$sql);
        sqlx::query_with($sql, $values).persistent(persistent)
    }};
}

impl Conn {
    pub fn dialect(&self) -> Dialect {
        match self.0 {
            Inner::Sqlite(_) | Inner::SqliteTx(_) => Dialect::Sqlite,
            Inner::Postgres(_) | Inner::PostgresTx(_) => Dialect::Postgres,
        }
    }

    fn build(&self, statement: &impl SqlxBinder) -> (AssertSqlSafe<String>, SqlxValues) {
        // values are always bound
        let (sql, values) = match self.dialect() {
            Dialect::Sqlite => statement.build_sqlx(SqliteQueryBuilder),
            Dialect::Postgres => statement.build_sqlx(PostgresQueryBuilder),
        };
        tracing::trace!(sql);
        (AssertSqlSafe(sql), values)
    }

    pub async fn fetch_all(&mut self, statement: &impl SqlxBinder) -> Result<Vec<Row>> {
        let (sql, values) = self.build(statement);
        Ok(on_connection!(self,
            sqlite c => query!(sql, values).fetch_all(c).await?.into_iter().map(Row::Sqlite).collect(),
            postgres c => query!(sql, values).fetch_all(c).await?.into_iter().map(Row::Postgres).collect()))
    }

    pub async fn fetch_optional(&mut self, statement: &impl SqlxBinder) -> Result<Option<Row>> {
        let (sql, values) = self.build(statement);
        Ok(on_connection!(self,
            sqlite c => query!(sql, values).fetch_optional(c).await?.map(Row::Sqlite),
            postgres c => query!(sql, values).fetch_optional(c).await?.map(Row::Postgres)))
    }

    pub async fn fetch_one(&mut self, statement: &impl SqlxBinder) -> Result<Row> {
        self.fetch_optional(statement)
            .await?
            .ok_or(DbError::Sqlx(sqlx::Error::RowNotFound))
    }

    /// Returns the number of affected rows.
    pub async fn execute(&mut self, statement: &impl SqlxBinder) -> Result<u64> {
        let (sql, values) = self.build(statement);
        Ok(on_connection!(self,
            sqlite c => query!(sql, values).execute(c).await?.rows_affected(),
            postgres c => query!(sql, values).execute(c).await?.rows_affected()))
    }

    /// Values of the first column.
    pub async fn fetch_column<T>(&mut self, statement: &impl SqlxBinder) -> Result<Vec<T>>
    where
        T: for<'r> sqlx::Decode<'r, Sqlite> + sqlx::Type<Sqlite>,
        T: for<'r> sqlx::Decode<'r, Postgres> + sqlx::Type<Postgres>,
    {
        self.fetch_all(statement).await?.iter().map(|r| r.at(0)).collect()
    }

    /// Number of rows of a query.
    pub async fn count(&mut self, query: SelectStatement) -> Result<i64> {
        self.fetch_one(&count_rows(query)).await?.at(0)
    }

    pub async fn exists(&mut self, query: SelectStatement) -> Result<bool> {
        self.fetch_one(Query::select().expr(Expr::exists(query))).await?.at(0)
    }

    /// Inserts many rows, with as few statements as possible.
    pub fn insert_all<const N: usize>(
        &mut self,
        table: &'static str,
        columns: [&'static str; N],
        rows: impl IntoIterator<Item = [Expr; N]>,
    ) -> BoxFuture<'_, Result<()>> {
        self.insert_all_or(table, columns, rows, None)
    }

    /// Same as [`Conn::insert_all`], for rows which can exist already. PostgreSQL requires that rows are all different.
    ///
    /// Statements are built before the first one runs. Otherwise the future would keep `rows`, and the compiler could not
    /// prove that callers are `Send`, which handlers need.
    pub fn insert_all_or<const N: usize>(
        &mut self,
        table: &'static str,
        columns: [&'static str; N],
        rows: impl IntoIterator<Item = [Expr; N]>,
        on_conflict: Option<OnConflict>,
    ) -> BoxFuture<'_, Result<()>> {
        let mut statements = vec![];
        let mut rows = rows.into_iter().peekable();
        while rows.peek().is_some() {
            let mut insert = Query::insert().into_table(table).columns(columns).take();
            for row in rows.by_ref().take(MAX_BINDS / N) {
                insert.values_panic(row);
            }
            if let Some(o) = &on_conflict {
                insert.on_conflict(o.clone());
            }
            statements.push(insert);
        }
        Box::pin(async move {
            for insert in statements {
                self.execute(&insert).await?;
            }
            Ok(())
        })
    }

    /// Fetches a page of a query, which must be sorted already. `sorted` is whether the requested sort was applied.
    pub async fn fetch_page<T>(
        &mut self,
        query: SelectStatement,
        pageable: &Pageable,
        sorted: bool,
        map: impl FnMut(&Row) -> Result<T>,
    ) -> Result<Page<T>> {
        let mut unsorted = query.clone();
        unsorted.clear_order_by();
        let (rows, total) = self.fetch_page_rows(query, &count_rows(unsorted), pageable).await?;
        let items: Vec<T> = rows.iter().map(map).collect::<Result<_>>()?;
        let total = total.unwrap_or(items.len() as u64);
        Ok(Page::new(items, pageable, total, sorted))
    }

    /// Rows of a page, and the result of `count`, which is only executed when there are pages.
    pub async fn fetch_page_rows(
        &mut self,
        mut query: SelectStatement,
        count: &SelectStatement,
        pageable: &Pageable,
    ) -> Result<(Vec<Row>, Option<u64>)> {
        let Some((limit, offset)) = pageable.limit_offset() else {
            return Ok((self.fetch_all(&query).await?, None));
        };
        let total = self.fetch_one(count).await?.at::<i64>(0)? as u64;
        let rows = if limit == 0 {
            vec![]
        } else {
            self.fetch_all(query.limit(limit).offset(offset)).await?
        };
        Ok((rows, Some(total)))
    }

    /// Executes a script which can have multiple statements. Never use it with values from users.
    pub async fn execute_script(&mut self, sql: &str) -> Result<()> {
        let script = sqlx::raw_sql(AssertSqlSafe(sql.to_string()));
        on_connection!(self,
            sqlite c => script.execute(c).await.map(|_| ())?,
            postgres c => script.execute(c).await.map(|_| ())?);
        Ok(())
    }

    pub async fn commit(self) -> Result<()> {
        match self.0 {
            Inner::SqliteTx(t) => t.commit().await?,
            Inner::PostgresTx(t) => t.commit().await?,
            _ => {}
        }
        Ok(())
    }
}

fn count_rows(query: SelectStatement) -> SelectStatement {
    Query::select().expr(sql::count_all()).from_subquery(query, "q").take()
}

pub enum Row {
    Sqlite(SqliteRow),
    Postgres(PgRow),
}

impl Row {
    /// Gets a column by name, ignoring the case.
    pub fn get<'r, T>(&'r self, column: &str) -> Result<T>
    where
        T: sqlx::Decode<'r, Sqlite> + sqlx::Type<Sqlite> + sqlx::Decode<'r, Postgres> + sqlx::Type<Postgres>,
    {
        fn index<R: sqlx::Row>(row: &R, column: &str) -> Result<usize> {
            row.columns()
                .iter()
                .position(|c| c.name().eq_ignore_ascii_case(column))
                .ok_or_else(|| DbError::ColumnNotFound(column.to_string()))
        }
        match self {
            Row::Sqlite(r) => self.at(index(r, column)?),
            Row::Postgres(r) => self.at(index(r, column)?),
        }
    }

    /// Gets a column stored as text, like enums.
    pub fn parse<T: FromStr<Err: Display>>(&self, column: &str) -> Result<T> {
        self.parse_opt(column)?
            .ok_or_else(|| DbError::InvalidData(format!("{column} is null")))
    }

    pub fn parse_opt<T: FromStr<Err: Display>>(&self, column: &str) -> Result<Option<T>> {
        self.get::<Option<&str>>(column)?
            .map(|s| s.parse().map_err(|e| DbError::InvalidData(format!("{column}: {e}"))))
            .transpose()
    }

    /// A date of this row as the original reads it: from SQLite, it only has milliseconds. To use where the fraction
    /// can be seen.
    pub fn as_read(&self, date: NaiveDateTime) -> NaiveDateTime {
        match self {
            Row::Sqlite(_) => to_millis(date),
            Row::Postgres(_) => date,
        }
    }

    /// Gets a column by position.
    pub fn at<'r, T>(&'r self, index: usize) -> Result<T>
    where
        T: sqlx::Decode<'r, Sqlite> + sqlx::Type<Sqlite> + sqlx::Decode<'r, Postgres> + sqlx::Type<Postgres>,
    {
        use sqlx::Row as _;
        Ok(match self {
            Row::Sqlite(r) => r.try_get(index)?,
            Row::Postgres(r) => r.try_get(index)?,
        })
    }
}

/// Reads the columns of a row in their order, for queries on many tables which have columns with the same name.
pub(crate) struct Columns<'r> {
    row: &'r Row,
    index: usize,
}

impl<'r> Columns<'r> {
    pub fn new(row: &'r Row) -> Self {
        Columns { row, index: 0 }
    }

    pub fn next<T>(&mut self) -> Result<T>
    where
        T: sqlx::Decode<'r, Sqlite> + sqlx::Type<Sqlite> + sqlx::Decode<'r, Postgres> + sqlx::Type<Postgres>,
    {
        self.index += 1;
        self.row.at(self.index - 1)
    }
}
