//! Copies the SQLite databases into PostgreSQL. Ports `scripts/sqlite-to-postgresql/migrate.py`.
//!
//! The SQLite files are never modified, and everything is a single PostgreSQL transaction: nothing changes unless every
//! value was copied. Rows are streamed in both directions.
use crate::connection::{DbError, Result};
use regex::Regex;
use sqlx::postgres::{PgConnectOptions, PgRow};
use sqlx::sqlite::{SqliteConnectOptions, SqliteRow, SqliteValueRef};
use sqlx::{
    AssertSqlSafe, ConnectOptions, Connection, Decode, PgConnection, Row, Sqlite, SqliteConnection, TypeInfo, ValueRef,
};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Instant;
use tempfile::TempDir;
use tokio_stream::StreamExt;
use xxhash_rust::xxh3::xxh3_128;

/// If any of those contain data, the target is in use.
const IN_USE_TABLES: [&str; 4] = ["library", "user", "collection", "readlist"];
const HISTORY: &str = "flyway_schema_history";
/// How much to buffer before sending it to PostgreSQL.
const CHUNK: usize = 64 * 1024;
/// PostgreSQL shows the whole row in errors, which can be large.
const MAX_ERROR: usize = 500;

struct Source {
    file: &'static str,
    /// Added to the name of the PostgreSQL schema.
    suffix: &'static str,
    /// Sessions are left out if the target has no tables for them, because each server only creates its own.
    is_session: bool,
}

const SOURCES: [Source; 4] = [
    Source {
        file: "database.sqlite",
        suffix: "",
        is_session: false,
    },
    Source {
        file: "tasks.sqlite",
        suffix: "_tasks",
        is_session: false,
    },
    Source {
        file: "sessions.sqlite",
        suffix: "_sessions",
        is_session: true,
    },
    Source {
        file: "sessions-rs.sqlite",
        suffix: "_sessions_rs",
        is_session: true,
    },
];

pub struct Options {
    /// The directory with `database.sqlite` and the other files.
    pub sqlite_dir: PathBuf,
    pub postgres: PgConnectOptions,
    pub schema: String,
    /// Copies and verifies everything, then undoes it.
    pub dry_run: bool,
    /// Leaves out rows that refer to something that doesn't exist anymore.
    pub skip_orphans: bool,
}

fn error(message: impl Into<String>) -> DbError {
    DbError::Copy(message.into())
}

fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn quote_all<'a>(names: impl IntoIterator<Item = &'a String>) -> String {
    names.into_iter().map(|n| quote(n)).collect::<Vec<_>>().join(", ")
}

/// What PostgreSQL returns for a value. Dates are text, because PostgreSQL has a wider range than other types.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Null,
    Text(String),
    Integer(i64),
    Real(f64),
    Boolean(bool),
    Binary(Vec<u8>),
}

impl Value {
    fn from_sqlite(value: SqliteValueRef<'_>) -> Result<Value> {
        if value.is_null() {
            return Ok(Value::Null);
        }
        let kind = value.type_info().name().to_owned();
        match kind.as_str() {
            "INTEGER" => <i64 as Decode<Sqlite>>::decode(value).map(Value::Integer),
            "REAL" => <f64 as Decode<Sqlite>>::decode(value).map(Value::Real),
            "BLOB" => <Vec<u8> as Decode<Sqlite>>::decode(value).map(Value::Binary),
            _ => <String as Decode<Sqlite>>::decode(value).map(Value::Text),
        }
        .map_err(|e| DbError::Sqlx(sqlx::Error::Decode(e)))
    }

    fn from_postgres(row: &PgRow, index: usize, data_type: &str) -> Result<Value> {
        Ok(match data_type {
            "integer" => row.try_get::<Option<i32>, _>(index)?.map(|v| Value::Integer(v.into())),
            "bigint" => row.try_get::<Option<i64>, _>(index)?.map(Value::Integer),
            "boolean" => row.try_get::<Option<bool>, _>(index)?.map(Value::Boolean),
            "real" => row.try_get::<Option<f32>, _>(index)?.map(|v| Value::Real(v.into())),
            "bytea" => row.try_get::<Option<Vec<u8>>, _>(index)?.map(Value::Binary),
            _ => row.try_get::<Option<String>, _>(index)?.map(Value::Text),
        }
        .unwrap_or(Value::Null))
    }

    /// Appends the value in the text format of `copy`.
    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Value::Null => out.extend(b"\\N"),
            Value::Integer(v) => out.extend(v.to_string().bytes()),
            Value::Real(v) => out.extend((*v as f32).to_string().bytes()),
            Value::Boolean(v) => out.push(if *v { b't' } else { b'f' }),
            Value::Text(text) => {
                for byte in text.bytes() {
                    match byte {
                        b'\\' => out.extend(b"\\\\"),
                        b'\n' => out.extend(b"\\n"),
                        b'\r' => out.extend(b"\\r"),
                        b'\t' => out.extend(b"\\t"),
                        _ => out.push(byte),
                    }
                }
            }
            Value::Binary(bytes) => {
                const DIGITS: &[u8; 16] = b"0123456789abcdef";
                out.extend(b"\\\\x");
                out.reserve(bytes.len() * 2);
                for byte in bytes {
                    out.push(DIGITS[usize::from(byte >> 4)]);
                    out.push(DIGITS[usize::from(byte & 15)]);
                }
            }
        }
    }

    /// For error messages.
    fn preview(&self) -> String {
        let text = match self {
            Value::Null => "null".to_string(),
            Value::Text(text) => format!("'{text}'"),
            Value::Integer(v) => v.to_string(),
            Value::Real(v) => format!("{v:?}"),
            Value::Boolean(v) => v.to_string(),
            Value::Binary(bytes) => format!("{} bytes", bytes.len()),
        };
        text.chars().take(100).collect()
    }
}

/// Java has a year 0, PostgreSQL uses 1 BC. Returns the date without the era, and whether it's BC.
fn convert_date(value: &str) -> Result<(String, bool), &'static str> {
    static DATE: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new("^([+-]?[0-9]{4,})-([0-9]{2})-([0-9]{2})$").ok());
    let captures = DATE.as_ref().and_then(|r| r.captures(value)).ok_or("not a date")?;
    let year: i64 = captures[1].parse().map_err(|_| "not a date")?;
    let bc = year <= 0;
    let year = if bc { 1 - year } else { year };
    Ok((format!("{year:04}-{}-{}", &captures[2], &captures[3]), bc))
}

fn convert_timestamp(value: &str) -> Result<String, &'static str> {
    static TIMESTAMP: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^([^ T]+)[ T]([0-9]{2}):([0-9]{2})(?::([0-9]{2})(?:\.([0-9]+))?)?Z?$").ok());
    let captures = TIMESTAMP
        .as_ref()
        .and_then(|r| r.captures(value))
        .ok_or("not a timestamp")?;
    let (date, bc) = convert_date(&captures[1])?;
    let second = captures.get(4).map_or("00", |m| m.as_str());
    // PostgreSQL rounds to microseconds, which could move the date to the next millisecond, and the file would be seen
    // as modified
    let fraction = captures.get(5).map_or("", |m| m.as_str());
    let fraction = fraction[..fraction.len().min(6)].trim_end_matches('0');
    let dot = if fraction.is_empty() { "" } else { "." };
    let era = if bc { " BC" } else { "" };
    Ok(format!(
        "{date} {}:{}:{second}{dot}{fraction}{era}",
        &captures[2], &captures[3]
    ))
}

/// Converts a SQLite value to what PostgreSQL returns for that value, so both can be compared.
fn convert(value: Value, data_type: &str) -> Result<Value, (Value, &'static str)> {
    let converted = match (data_type, &value) {
        (_, Value::Null) => return Ok(Value::Null),
        ("character varying", Value::Binary(_)) => Err("binary data in a text column"),
        // PostgreSQL can't store NUL characters
        ("character varying", Value::Text(text)) if text.contains('\0') => Ok(Value::Text(text.replace('\0', ""))),
        ("character varying", Value::Text(_)) => return Ok(value),
        ("character varying", Value::Integer(v)) => Ok(Value::Text(v.to_string())),
        ("character varying", Value::Real(v)) => Ok(Value::Text(format!("{v:?}"))),
        ("integer" | "bigint", _) => {
            let number = match &value {
                Value::Integer(v) => Some(*v),
                // the limit itself can't be represented
                Value::Real(v) if v.fract() == 0.0 && v.abs() < i64::MAX as f64 => Some(*v as i64),
                Value::Text(v) => v.trim().parse().ok(),
                _ => None,
            };
            match number {
                Some(v) if data_type == "integer" && i32::try_from(v).is_err() => Err("out of range"),
                Some(v) => Ok(Value::Integer(v)),
                None => Err("not an integer"),
            }
        }
        ("boolean", Value::Integer(v @ (0 | 1))) => Ok(Value::Boolean(*v == 1)),
        ("boolean", Value::Real(v)) if *v == 0.0 || *v == 1.0 => Ok(Value::Boolean(*v == 1.0)),
        ("boolean", _) => Err("not a boolean"),
        ("real", _) => {
            let number = match &value {
                Value::Integer(v) => Some(*v as f64),
                Value::Real(v) => Some(*v),
                Value::Text(v) => v.trim().parse().ok(),
                _ => None,
            };
            match number {
                Some(v) if v.is_finite() && !(v as f32).is_finite() => Err("out of range"),
                Some(v) => Ok(Value::Real(f64::from(v as f32))),
                None => Err("not a number"),
            }
        }
        ("timestamp without time zone", Value::Text(v)) => convert_timestamp(v).map(Value::Text),
        ("timestamp without time zone", _) => Err("not a timestamp"),
        ("date", Value::Text(v)) => convert_date(v).map(|(d, bc)| Value::Text(if bc { d + " BC" } else { d })),
        ("date", _) => Err("not a date"),
        ("bytea", Value::Binary(_)) => return Ok(value),
        ("bytea", _) => Err("not binary data"),
        _ => Err("unsupported type"),
    };
    converted.map_err(|reason| (value, reason))
}

/// Count and checksum of rows, regardless of their order.
#[derive(Debug, Default, PartialEq)]
struct Checksum {
    count: u64,
    total: u128,
}

impl Checksum {
    /// `buffer` is only there to be reused.
    fn add(&mut self, row: &[Value], buffer: &mut Vec<u8>) {
        buffer.clear();
        for value in row {
            let (tag, bytes): (u8, &[u8]) = match value {
                Value::Null => (0, &[]),
                Value::Text(v) => (1, v.as_bytes()),
                Value::Integer(v) => (2, &v.to_le_bytes()),
                Value::Real(v) => (3, &v.to_bits().to_le_bytes()),
                Value::Boolean(v) => (4, &[u8::from(*v)]),
                Value::Binary(v) => (5, v),
            };
            buffer.push(tag);
            buffer.extend((bytes.len() as u64).to_le_bytes());
            buffer.extend(bytes);
        }
        self.count += 1;
        self.total = self.total.wrapping_add(xxh3_128(buffer));
    }
}

struct ForeignKey {
    table: String,
    column: String,
    parent: String,
    parent_column: String,
}

/// Copies a single SQLite file to a single PostgreSQL schema.
struct Migration {
    file: &'static str,
    schema: String,
    lite: SqliteConnection,
    /// Name and type of the columns of each table.
    columns: BTreeMap<String, Vec<(String, String)>>,
    foreign_keys: Vec<ForeignKey>,
    /// Parents are before their children.
    tables: Vec<String>,
    /// The `rowid` of the orphans of each table.
    skipped: BTreeMap<String, HashSet<i64>>,
    /// Deleted after the connection is closed.
    _copy: Option<TempDir>,
}

/// Opens the database without ever modifying the original files.
async fn open_sqlite(path: &Path) -> Result<(SqliteConnection, Option<TempDir>)> {
    let with_suffix = |suffix: &str| {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    };
    let has_data = |p: &PathBuf| p.metadata().is_ok_and(|m| m.is_file() && m.len() > 0);
    let sidecars: Vec<PathBuf> = ["-wal", "-journal"]
        .map(with_suffix)
        .into_iter()
        .filter(has_data)
        .collect();
    // rows with posters are large, only a few are read ahead
    let options = SqliteConnectOptions::new()
        .row_buffer_size(4)
        .disable_statement_logging();
    let (options, copy) = if sidecars.is_empty() {
        (options.filename(path).read_only(true).immutable(true), None)
    } else {
        // the server was not stopped cleanly: SQLite needs to write to recover the latest changes, so use a copy
        let directory = tempfile::Builder::new()
            .prefix("komga-copy-")
            .tempdir()
            .map_err(|e| error(format!("Can't create a temporary directory: {e}")))?;
        let mut database = PathBuf::new();
        for file in std::iter::once(path).chain(sidecars.iter().map(PathBuf::as_path)) {
            let target = directory.path().join(file.file_name().unwrap_or_default());
            tokio::fs::copy(file, &target)
                .await
                .map_err(|e| error(format!("Can't copy {} to {}: {e}", file.display(), target.display())))?;
            if file == path {
                database = target;
            }
        }
        (options.filename(database), Some(directory))
    };
    Ok((options.connect().await?, copy))
}

impl Migration {
    async fn open(source: &Source, directory: &Path, schema: String) -> Result<Self> {
        let (mut lite, copy) = open_sqlite(&directory.join(source.file)).await?;
        // a single transaction, to read a consistent state
        sqlx::raw_sql("begin").execute(&mut lite).await?;
        Ok(Migration {
            file: source.file,
            schema,
            lite,
            columns: BTreeMap::new(),
            foreign_keys: vec![],
            tables: vec![],
            skipped: BTreeMap::new(),
            _copy: copy,
        })
    }

    fn table(&self, name: &str) -> String {
        format!("{}.{}", quote(&self.schema), quote(name))
    }

    async fn check(&mut self, pg: &mut PgConnection) -> Result<()> {
        let result: String = sqlx::query_scalar("pragma quick_check(1)")
            .fetch_one(&mut self.lite)
            .await?;
        if result != "ok" {
            return Err(error(format!("{} is corrupted: {result}", self.file)));
        }
        self.load_columns(pg).await?;
        self.check_version(pg).await?;
        self.check_tables().await?;
        self.load_foreign_keys(pg).await
    }

    async fn load_columns(&mut self, pg: &mut PgConnection) -> Result<()> {
        let rows: Vec<(String, String, String)> = sqlx::query_as(
            "select table_name::text, column_name::text, data_type::text
            from information_schema.columns join information_schema.tables using (table_schema, table_name)
            where table_schema = $1 and table_type = 'BASE TABLE' order by table_name, ordinal_position",
        )
        .bind(&self.schema)
        .fetch_all(pg)
        .await?;
        for (table, column, data_type) in rows {
            self.columns.entry(table).or_default().push((column, data_type));
        }
        Ok(())
    }

    async fn check_version(&mut self, pg: &mut PgConnection) -> Result<()> {
        let source_has_history = sqlx::query("select 1 from sqlite_master where name = ?")
            .bind(HISTORY)
            .fetch_optional(&mut self.lite)
            .await?
            .is_some();
        let target_has_history = self.columns.remove(HISTORY).is_some();
        // our own sessions have no versions
        if self.file == "sessions-rs.sqlite" && !source_has_history && !target_has_history {
            return Ok(());
        }
        if !target_has_history {
            return Err(error(format!(
                "The schema {} has no Komga tables. Start Komga once with PostgreSQL to create them, then stop it.",
                self.schema
            )));
        }
        if !source_has_history {
            return Err(error(format!("{} is not a Komga database", self.file)));
        }
        let versions = |table: &str| {
            AssertSqlSafe(format!(
                "select version from {table} where success and version is not null"
            ))
        };
        let source: Vec<String> = sqlx::query_scalar(versions(HISTORY)).fetch_all(&mut self.lite).await?;
        let target: Vec<String> = sqlx::query_scalar(versions(&self.table(HISTORY))).fetch_all(pg).await?;
        // all versions have the same length
        let (source, target) = (
            source.into_iter().max().unwrap_or_default(),
            target.into_iter().max().unwrap_or_default(),
        );
        if source != target {
            let older = if source < target { "SQLite" } else { "PostgreSQL" };
            return Err(error(format!(
                "{} has version {source}, but the schema {} has version {target}. Both must be the same: upgrade the \
                 Komga instance that uses {older}, and start it once.",
                self.file, self.schema
            )));
        }
        Ok(())
    }

    async fn check_tables(&mut self) -> Result<()> {
        let names: Vec<String> = sqlx::query_scalar(
            r"select name from sqlite_master where type = 'table' and name not like 'sqlite\_%' escape '\'",
        )
        .fetch_all(&mut self.lite)
        .await?;
        let mut source = BTreeMap::new();
        for name in names {
            let columns: Vec<String> = sqlx::query_scalar("select name from pragma_table_info(?)")
                .bind(&name)
                .fetch_all(&mut self.lite)
                .await?;
            let columns: BTreeSet<String> = columns.iter().map(|c| c.to_lowercase()).collect();
            source.insert(name.to_lowercase(), columns);
        }
        source.remove(HISTORY);
        let target: BTreeMap<String, BTreeSet<String>> = self
            .columns
            .iter()
            .map(|(table, columns)| (table.clone(), columns.iter().map(|(name, _)| name.clone()).collect()))
            .collect();
        let different: BTreeSet<&str> = source
            .keys()
            .chain(target.keys())
            .filter(|t| source.get(*t) != target.get(*t))
            .map(String::as_str)
            .collect();
        if !different.is_empty() {
            return Err(error(format!(
                "{} and the schema {} have different tables or columns: {}",
                self.file,
                self.schema,
                different.into_iter().collect::<Vec<_>>().join(", ")
            )));
        }
        Ok(())
    }

    async fn load_foreign_keys(&mut self, pg: &mut PgConnection) -> Result<()> {
        let rows: Vec<(String, String, String, String, i32)> = sqlx::query_as(
            "select c.relname::text, a.attname::text, p.relname::text, pa.attname::text, cardinality(k.conkey)
            from pg_constraint k
            join pg_class c on c.oid = k.conrelid
            join pg_class p on p.oid = k.confrelid
            join pg_attribute a on a.attrelid = c.oid and a.attnum = k.conkey[1]
            join pg_attribute pa on pa.attrelid = p.oid and pa.attnum = k.confkey[1]
            join pg_namespace n on n.oid = k.connamespace
            where k.contype = 'f' and n.nspname = $1",
        )
        .bind(&self.schema)
        .fetch_all(pg)
        .await?;
        for (table, column, parent, parent_column, size) in rows {
            if size != 1 {
                return Err(error(format!(
                    "Foreign keys with multiple columns are not supported: {table}"
                )));
            }
            self.foreign_keys.push(ForeignKey {
                table,
                column,
                parent,
                parent_column,
            });
        }
        // parents must be copied before their children
        let mut remaining: Vec<&String> = self.columns.keys().collect();
        while !remaining.is_empty() {
            let (ready, blocked): (Vec<&String>, Vec<&String>) = remaining.iter().partition(|table| {
                let mut parents = self.foreign_keys.iter().filter(|k| k.table == ***table);
                parents.all(|k| self.tables.contains(&k.parent))
            });
            if ready.is_empty() {
                return Err(error(format!(
                    "Tables which refer to each other are not supported: {}",
                    quote_all(blocked)
                )));
            }
            self.tables.extend(ready.into_iter().cloned());
            remaining = blocked;
        }
        Ok(())
    }

    /// Finds rows whose parent doesn't exist, or whose parent is itself an orphan.
    async fn find_orphans(&mut self) -> Result<()> {
        for table in &self.tables {
            let mut rowids = HashSet::new();
            for key in self.foreign_keys.iter().filter(|k| k.table == *table) {
                let (child, column) = (quote(&key.table), quote(&key.column));
                let (parent, parent_column) = (quote(&key.parent), quote(&key.parent_column));
                let orphans: Vec<i64> = sqlx::query_scalar(AssertSqlSafe(format!(
                    "select c.rowid from {child} c where c.{column} is not null \
                     and not exists (select 1 from {parent} p where p.{parent_column} = c.{column})"
                )))
                .fetch_all(&mut self.lite)
                .await?;
                rowids.extend(orphans);
                for rowid in self.skipped.get(&key.parent).into_iter().flatten() {
                    let children: Vec<i64> = sqlx::query_scalar(AssertSqlSafe(format!(
                        "select rowid from {child} where {column} = (select {parent_column} from {parent} where rowid = ?)"
                    )))
                    .bind(rowid)
                    .fetch_all(&mut self.lite)
                    .await?;
                    rowids.extend(children);
                }
            }
            if !rowids.is_empty() {
                self.skipped.insert(table.clone(), rowids);
            }
        }
        Ok(())
    }

    async fn empty(&self, pg: &mut PgConnection) -> Result<()> {
        let tables: Vec<String> = self.tables.iter().map(|t| self.table(t)).collect();
        execute(pg, format!("truncate {}", tables.join(", "))).await
    }

    async fn copy(&mut self, pg: &mut PgConnection, report: &mut impl FnMut(&str)) -> Result<()> {
        for table in self.tables.clone() {
            let start = Instant::now();
            let (expected, removed) = self.copy_table(pg, &table).await?;
            if self.read_table(pg, &table).await? != expected {
                return Err(error(format!("{}.{table} is different after the copy", self.schema)));
            }
            let mut line = format!(
                "  {table:<45}{:>12} rows{:>8.1}s",
                expected.count,
                start.elapsed().as_secs_f32()
            );
            if let Some(skipped) = self.skipped.get(&table) {
                let _ = write!(line, "  ({} orphans skipped)", skipped.len());
            }
            report(&line);
            for (column, count) in removed {
                report(&format!(
                    "    warning: removed NUL characters from {count} values of {table}.{column}"
                ));
            }
        }
        for table in &self.tables {
            execute(pg, format!("analyze {}", self.table(table))).await?;
        }
        Ok(())
    }

    /// Returns the checksum of what was sent, and the number of values without their NUL characters by column.
    async fn copy_table(&mut self, pg: &mut PgConnection, table: &str) -> Result<(Checksum, BTreeMap<String, u64>)> {
        let columns = &self.columns[table];
        let names = quote_all(columns.iter().map(|(name, _)| name));
        let target = self.table(table);
        let skipped = self.skipped.get(table);
        let mut checksum = Checksum::default();
        let mut removed = BTreeMap::new();
        let mut buffer = vec![];
        let mut chunk = vec![];

        let mut copy = pg.copy_in_raw(&format!("copy {target} ({names}) from stdin")).await?;
        let query = AssertSqlSafe(format!("select rowid, {names} from {}", quote(table)));
        let mut rows = sqlx::query(query).fetch(&mut self.lite);
        while let Some(row) = rows.next().await {
            let row: SqliteRow = row?;
            let rowid: i64 = row.try_get(0)?;
            if skipped.is_some_and(|s| s.contains(&rowid)) {
                continue;
            }
            let mut values = Vec::with_capacity(columns.len());
            for (i, (column, data_type)) in columns.iter().enumerate() {
                let failed = |value: &str, reason: &str| {
                    error(format!(
                        "{}, table {table}, column {column}, rowid {rowid}: can't convert {value} to {data_type}: {reason}",
                        self.file
                    ))
                };
                let value = Value::from_sqlite(row.try_get_raw(i + 1)?).map_err(|e| failed("value", &e.to_string()))?;
                if matches!(&value, Value::Text(text) if text.contains('\0')) {
                    *removed.entry(column.clone()).or_default() += 1;
                }
                let value = convert(value, data_type).map_err(|(v, reason)| failed(&v.preview(), reason))?;
                if i > 0 {
                    chunk.push(b'\t');
                }
                value.write(&mut chunk);
                values.push(value);
            }
            chunk.push(b'\n');
            checksum.add(&values, &mut buffer);
            if chunk.len() >= CHUNK {
                copy.send(chunk.as_slice()).await?;
                chunk.clear();
                // don't keep the size of the largest poster
                chunk.shrink_to(CHUNK * 2);
                buffer.shrink_to(CHUNK * 2);
            }
        }
        if !chunk.is_empty() {
            copy.send(chunk.as_slice()).await?;
        }
        copy.finish().await?;
        Ok((checksum, removed))
    }

    async fn read_table(&self, pg: &mut PgConnection, table: &str) -> Result<Checksum> {
        let columns = &self.columns[table];
        let fields: Vec<String> = columns
            .iter()
            .map(|(name, data_type)| match data_type.as_str() {
                "timestamp without time zone" | "date" => format!("{}::text", quote(name)),
                _ => quote(name),
            })
            .collect();
        let query = AssertSqlSafe(format!("select {} from {}", fields.join(", "), self.table(table)));
        let mut checksum = Checksum::default();
        let mut buffer = vec![];
        let mut rows = sqlx::query(query).persistent(false).fetch(pg);
        while let Some(row) = rows.next().await {
            let row = row?;
            let values: Vec<Value> = columns
                .iter()
                .enumerate()
                .map(|(i, (_, data_type))| Value::from_postgres(&row, i, data_type))
                .collect::<Result<_>>()?;
            checksum.add(&values, &mut buffer);
        }
        Ok(checksum)
    }
}

async fn execute(pg: &mut PgConnection, sql: String) -> Result<()> {
    sqlx::raw_sql(AssertSqlSafe(sql)).execute(pg).await?;
    Ok(())
}

async fn check_target(pg: &mut PgConnection, schema: &str) -> Result<()> {
    // the second name is the one of `databases::postgres_options`
    let connected = sqlx::query(
        "select 1 from pg_stat_activity where datname = current_database() and pid <> pg_backend_pid()
        and application_name in ('PostgreSQL JDBC Driver', 'komga')",
    )
    .fetch_optional(&mut *pg)
    .await?;
    if connected.is_some() {
        return Err(error(
            "Komga seems to be connected to the PostgreSQL database. Stop it first.",
        ));
    }
    for table in IN_USE_TABLES {
        let query = format!("select 1 from {}.{} limit 1", quote(schema), quote(table));
        if sqlx::query(AssertSqlSafe(query))
            .fetch_optional(&mut *pg)
            .await?
            .is_some()
        {
            return Err(error(format!(
                "{schema}.{table} is not empty. Only a database that was never used by Komga can be the target."
            )));
        }
    }
    Ok(())
}

async fn has_tables(pg: &mut PgConnection, schema: &str) -> Result<bool> {
    let table = sqlx::query("select 1 from pg_tables where schemaname = $1 limit 1")
        .bind(schema)
        .fetch_optional(pg)
        .await?;
    Ok(table.is_some())
}

/// `report` gets lines for the user.
pub async fn copy_to_postgresql(options: &Options, mut report: impl FnMut(&str)) -> Result<()> {
    let main = SOURCES[0].file;
    if !options.sqlite_dir.join(main).is_file() {
        return Err(error(format!("{main} not found in {}", options.sqlite_dir.display())));
    }
    let connect = options
        .postgres
        .clone()
        .application_name("komga-copy")
        .disable_statement_logging();
    let mut pg = connect.connect().await?;
    let result = migrate(options, &mut pg, &mut report).await;
    // closing the connection without a commit undoes everything
    let closed = pg.close().await;
    result.map_err(shorten)?;
    closed?;
    Ok(())
}

fn shorten(e: DbError) -> DbError {
    let message = e.to_string();
    match message.char_indices().nth(MAX_ERROR) {
        Some((end, _)) => error(&message[..end]),
        None => e,
    }
}

async fn migrate(options: &Options, pg: &mut PgConnection, report: &mut impl FnMut(&str)) -> Result<()> {
    let schema = &options.schema;
    // everything is a single transaction: nothing is changed unless everything succeeds
    execute(
        pg,
        "begin; set local datestyle = 'ISO, YMD'; set local lock_timeout = '10s'".into(),
    )
    .await?;
    let mut migrations = vec![];
    for source in &SOURCES {
        let target = format!("{schema}{}", source.suffix);
        if !options.sqlite_dir.join(source.file).is_file() {
            // nobody expects the sessions of the other server
            if !source.is_session {
                report(&format!("{} not found, skipping it", source.file));
            }
        } else if source.is_session && !has_tables(pg, &target).await? {
            report(&format!(
                "The schema {target} has no tables, skipping {}. Users may have to log in again.",
                source.file
            ));
        } else {
            migrations.push(Migration::open(source, &options.sqlite_dir, target).await?);
        }
    }

    report("Checking the databases");
    for migration in &mut migrations {
        migration.check(pg).await?;
    }
    check_target(pg, schema).await?;
    let mut orphans = vec![];
    for migration in &mut migrations {
        migration.find_orphans().await?;
        for (table, rowids) in &migration.skipped {
            orphans.push(format!("  {}.{table}: {}", migration.schema, rowids.len()));
        }
    }
    if !orphans.is_empty() {
        report("Rows that refer to something that doesn't exist anymore:");
        orphans.iter().for_each(|line| report(line));
        if !options.skip_orphans {
            return Err(error(
                "PostgreSQL doesn't accept those rows. Use --skip-orphans to leave them out.",
            ));
        }
    }

    for migration in &mut migrations {
        report(&format!("Copying {} to {}", migration.file, migration.schema));
        migration.empty(pg).await?;
        migration.copy(pg, report).await?;
    }
    if options.dry_run {
        execute(pg, "rollback".into()).await?;
        report("Dry run successful, nothing was changed");
    } else {
        execute(pg, "commit".into()).await?;
        report("Copy successful");
    }
    Ok(())
}

#[cfg(test)]
mod tests;
