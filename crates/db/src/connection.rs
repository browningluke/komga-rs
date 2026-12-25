use crate::udf;
use sea_query::{PostgresQueryBuilder, SqliteQueryBuilder};
use sea_query_sqlx::{SqlxBinder, SqlxValues};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions, PgRow};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteRow};
use sqlx::{AssertSqlSafe, Column, PgPool, Postgres, Sqlite, SqlitePool, Transaction};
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
}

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
        })
    }

    pub fn dialect(&self) -> Dialect {
        match self.rw {
            Pool::Sqlite(_) => Dialect::Sqlite,
            Pool::Postgres(_) => Dialect::Postgres,
        }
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
            sqlite c => sqlx::query_with(sql, values).fetch_all(c).await?.into_iter().map(Row::Sqlite).collect(),
            postgres c => sqlx::query_with(sql, values).fetch_all(c).await?.into_iter().map(Row::Postgres).collect()))
    }

    pub async fn fetch_optional(&mut self, statement: &impl SqlxBinder) -> Result<Option<Row>> {
        let (sql, values) = self.build(statement);
        Ok(on_connection!(self,
            sqlite c => sqlx::query_with(sql, values).fetch_optional(c).await?.map(Row::Sqlite),
            postgres c => sqlx::query_with(sql, values).fetch_optional(c).await?.map(Row::Postgres)))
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
            sqlite c => sqlx::query_with(sql, values).execute(c).await?.rows_affected(),
            postgres c => sqlx::query_with(sql, values).execute(c).await?.rows_affected()))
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
