//! Migrations, compatible with Flyway: the original server can open the same database.
//!
//! PostgreSQL migrations run in a single transaction. SQLite migrations have a transaction each, except those which
//! change `foreign_keys`, as it has no effect in a transaction.
use crate::connection::{Conn, Db, DbError, Dialect, Result, Row};
use crate::sql;
use crc32fast::Hasher;
use sea_query::{Expr, Order, Query};
use std::borrow::Cow;
use std::time::Instant;

include!(concat!(env!("OUT_DIR"), "/migrations.rs"));

const HISTORY: &str = "flyway_schema_history";

/// Settings used once, to initialize the values which are in the database since then.
#[derive(Clone, Copy, Debug)]
pub struct Placeholders {
    /// `komga.file-hashing`
    pub library_file_hashing: bool,
    /// `komga.libraries-scan-startup`
    pub library_scan_startup: bool,
    /// `komga.delete-empty-collections`
    pub delete_empty_collections: bool,
    /// `komga.delete-empty-read-lists`
    pub delete_empty_read_lists: bool,
}

impl Default for Placeholders {
    fn default() -> Self {
        Placeholders {
            library_file_hashing: true,
            library_scan_startup: false,
            delete_empty_collections: true,
            delete_empty_read_lists: true,
        }
    }
}

impl Placeholders {
    fn replace(&self, sql: &str) -> String {
        [
            ("${library-file-hashing}", self.library_file_hashing),
            ("${library-scan-startup}", self.library_scan_startup),
            ("${delete-empty-collections}", self.delete_empty_collections),
            ("${delete-empty-read-lists}", self.delete_empty_read_lists),
        ]
        .iter()
        .fold(sql.to_string(), |s, (k, v)| s.replace(k, &v.to_string()))
    }
}

#[derive(Clone, Copy)]
enum Code {
    Sql(&'static str),
    /// Migrations written in Kotlin upstream.
    Rust(kotlin::Migration),
}

#[derive(Clone)]
struct Migration {
    version: &'static str,
    description: String,
    script: Cow<'static, str>,
    code: Code,
}

impl Migration {
    /// `name` is like `V20200706141854__initial_migration`.
    fn new(name: &'static str, script: impl Into<Cow<'static, str>>, code: Code) -> Self {
        let (version, description) = name.split_once("__").unwrap_or((name, ""));
        Migration {
            version: &version[1..],
            description: description.replace('_', " "),
            script: script.into(),
            code,
        }
    }

    fn kind(&self) -> &'static str {
        match self.code {
            Code::Sql(_) => "SQL",
            Code::Rust(_) => "JDBC",
        }
    }

    /// Computed before the placeholders are replaced.
    fn checksum(&self) -> Option<i32> {
        match self.code {
            Code::Sql(sql) => Some(checksum(sql)),
            Code::Rust(_) => None,
        }
    }

    fn has_transaction(&self) -> bool {
        !matches!(self.code, Code::Sql(sql) if sql.to_ascii_lowercase().contains("pragma foreign_keys"))
    }

    async fn run(&self, c: &mut Conn, placeholders: &Placeholders) -> Result<()> {
        match self.code {
            Code::Sql(sql) => c.execute_script(&placeholders.replace(sql)).await,
            Code::Rust(migration) => migration.run(c).await,
        }
    }
}

fn sql_migrations(files: &[(&'static str, &'static str)]) -> Vec<Migration> {
    files
        .iter()
        .map(|&(script, sql)| Migration::new(script.trim_end_matches(".sql"), script, Code::Sql(sql)))
        .collect()
}

fn main_migrations(dialect: Dialect) -> Vec<Migration> {
    match dialect {
        Dialect::Postgres => sql_migrations(POSTGRES_MAIN),
        Dialect::Sqlite => {
            let mut all = sql_migrations(SQLITE_MAIN);
            all.extend(kotlin::Migration::ALL.map(|m| {
                let name = m.name();
                Migration::new(name, format!("db.migration.sqlite.{name}"), Code::Rust(m))
            }));
            all.sort_by_key(|m| m.version);
            all
        }
    }
}

/// Same as Flyway: CRC32 of all lines, without line endings nor BOM.
pub fn checksum(script: &str) -> i32 {
    let mut hasher = Hasher::new();
    for line in script.strip_prefix('\u{feff}').unwrap_or(script).lines() {
        hasher.update(line.as_bytes());
    }
    hasher.finalize() as i32
}

/// Migrates the main database.
pub async fn migrate_main(db: &Db, placeholders: &Placeholders) -> Result<()> {
    migrate(db, &main_migrations(db.dialect()), placeholders).await
}

/// Migrates the tasks database: a separate file for SQLite, or the schema `<schema>_tasks` for PostgreSQL.
pub async fn migrate_tasks(db: &Db) -> Result<()> {
    let files = match db.dialect() {
        Dialect::Sqlite => SQLITE_TASKS,
        Dialect::Postgres => POSTGRES_TASKS,
    };
    migrate(db, &sql_migrations(files), &Placeholders::default()).await
}

/// Creates the sessions table. It must not be in the sessions database of the original server, which stores serialized
/// Java objects: use the file `sessions-rs.sqlite` next to it, or the schema `<schema>_sessions_rs`.
///
/// `user_id` is null before login, `attributes` is a JSON object.
pub async fn migrate_sessions(db: &Db) -> Result<()> {
    let mut c = db.begin().await?;
    if let Some(schema) = db.schema() {
        lock(&mut c, schema).await?;
        c.execute_script(&format!("create schema if not exists \"{schema}\""))
            .await?;
    }
    c.execute_script(
        "create table if not exists session (
            id               varchar   not null primary key,
            user_id          varchar,
            created_date     timestamp not null,
            last_access_date timestamp not null,
            expiry_date      timestamp not null,
            attributes       varchar   not null default '{}'
        );
        create index if not exists idx__session__user_id on session (user_id);
        create index if not exists idx__session__expiry_date on session (expiry_date);",
    )
    .await?;
    c.commit().await
}

fn error(message: impl Into<String>) -> DbError {
    DbError::Migration(message.into())
}

/// Prevents 2 servers from migrating the same PostgreSQL schema at the same time. Released with the transaction.
async fn lock(c: &mut Conn, schema: &str) -> Result<()> {
    let lock = Expr::cust_with_values(
        "pg_advisory_xact_lock(hashtext($1))",
        [format!("komga migration {schema}")],
    );
    c.execute(Query::select().expr(lock)).await?;
    Ok(())
}

async fn migrate(db: &Db, migrations: &[Migration], placeholders: &Placeholders) -> Result<()> {
    if let Some(schema) = db.schema() {
        let mut c = db.begin().await?;
        lock(&mut c, schema).await?;
        create_history_postgres(&mut c, schema).await?;
        for m in pending(&history(&mut c).await?, migrations)? {
            apply(&mut c, m, placeholders).await?;
        }
        return c.commit().await;
    }

    let mut c = db.begin().await?;
    create_history_sqlite(&mut c).await?;
    let applied = history(&mut c).await?;
    c.commit().await?;
    for m in pending(&applied, migrations)? {
        if m.has_transaction() {
            let mut c = db.begin().await?;
            apply(&mut c, m, placeholders).await?;
            c.commit().await?;
        } else {
            let mut c = db.write().await?;
            let result = apply(&mut c, m, placeholders).await;
            if result.is_err() {
                // the database is in an unknown state, starting again must not be possible
                insert_history(&mut c, m, 0, false).await?;
            }
            result?;
        }
    }
    Ok(())
}

async fn apply(c: &mut Conn, m: &Migration, placeholders: &Placeholders) -> Result<()> {
    tracing::info!("Migrating to version {} - {}", m.version, m.description);
    let start = Instant::now();
    m.run(c, placeholders)
        .await
        .map_err(|e| error(format!("migration {} failed: {e}", m.script)))?;
    insert_history(c, m, start.elapsed().as_millis() as i32, true).await
}

async fn insert_history(c: &mut Conn, m: &Migration, execution_time: i32, success: bool) -> Result<()> {
    let rank = c
        .fetch_one(
            Query::select()
                .expr(Expr::cust("coalesce(max(installed_rank), 0) + 1"))
                .from(HISTORY),
        )
        .await?
        .at::<i32>(0)?;
    let installed_by = match c.dialect() {
        Dialect::Sqlite => Expr::val(""),
        Dialect::Postgres => Expr::cust("current_user"),
    };
    c.execute(&sql::insert(
        HISTORY,
        vec![
            ("installed_rank", rank.into()),
            ("version", m.version.into()),
            ("description", m.description.as_str().into()),
            ("type", m.kind().into()),
            ("script", m.script.as_ref().into()),
            ("checksum", m.checksum().into()),
            ("installed_by", installed_by),
            ("execution_time", execution_time.into()),
            ("success", success.into()),
        ],
    ))
    .await?;
    Ok(())
}

struct Applied {
    version: Option<String>,
    description: String,
    kind: String,
    checksum: Option<i32>,
    success: bool,
}

async fn history(c: &mut Conn) -> Result<Vec<Applied>> {
    let mut q = sql::select_all(HISTORY);
    q.order_by("installed_rank", Order::Asc);
    let applied = |r: &Row| {
        Ok(Applied {
            version: r.get("version")?,
            description: r.get("description")?,
            kind: r.get("type")?,
            checksum: r.get("checksum")?,
            success: r.get("success")?,
        })
    };
    c.fetch_all(&q).await?.iter().map(applied).collect()
}

/// Validates the history, and returns the migrations to apply.
fn pending<'a>(applied: &[Applied], migrations: &'a [Migration]) -> Result<Vec<&'a Migration>> {
    // the schema creation has no version
    let applied: Vec<(&str, &Applied)> = applied
        .iter()
        .filter_map(|a| a.version.as_deref().map(|v| (v, a)))
        .collect();
    let latest = migrations.last().map_or("", |m| m.version);
    for (version, a) in &applied {
        if !a.success {
            return Err(error(format!(
                "failed migration to version {version} ({}): restore a backup of the database",
                a.description
            )));
        }
        let Some(m) = migrations.iter().find(|m| m.version == *version) else {
            return Err(error(if *version > latest {
                format!("the database has version {version}, which is newer than the latest known version {latest}")
            } else {
                format!("applied migration {version} ({}) is unknown", a.description)
            }));
        };
        if a.kind != m.kind() || a.description != m.description {
            return Err(error(format!(
                "migration {version} mismatch: applied {} \"{}\", expected {} \"{}\"",
                a.kind,
                a.description,
                m.kind(),
                m.description
            )));
        }
        if a.checksum != m.checksum() {
            return Err(error(format!(
                "checksum mismatch for migration {version}: applied {:?}, expected {:?}",
                a.checksum,
                m.checksum()
            )));
        }
    }
    let current = applied.iter().map(|(v, _)| *v).max().unwrap_or("");
    let pending: Vec<&Migration> = migrations
        .iter()
        .filter(|m| applied.iter().all(|(v, _)| *v != m.version))
        .collect();
    if let Some(m) = pending.iter().find(|m| m.version < current) {
        return Err(error(format!(
            "migration {} was not applied, but the database has version {current}",
            m.version
        )));
    }
    Ok(pending)
}

/// An existing database must not be migrated from scratch.
async fn check_empty(c: &mut Conn, tables: &str) -> Result<()> {
    if c.fetch_optional(Query::select().expr(Expr::cust(tables.to_string())))
        .await?
        .is_some_and(|r| r.at::<bool>(0).unwrap_or(true))
    {
        return Err(error(format!("the database is not empty, but has no {HISTORY} table")));
    }
    Ok(())
}

async fn exists(c: &mut Conn, condition: String) -> Result<bool> {
    c.fetch_one(Query::select().expr(Expr::cust(format!("exists ({condition})"))))
        .await?
        .at(0)
}

/// The text is kept in the schema of SQLite, so it's exactly the same as Flyway.
async fn create_history_sqlite(c: &mut Conn) -> Result<()> {
    if exists(c, format!("select 1 from sqlite_master where name = '{HISTORY}'")).await? {
        return Ok(());
    }
    check_empty(c, "exists (select 1 from sqlite_master where name not like 'sqlite_%')").await?;
    c.execute_script(&format!(
        r#"CREATE TABLE "{HISTORY}" (
    "installed_rank" INT NOT NULL PRIMARY KEY,
    "version" VARCHAR(50),
    "description" VARCHAR(200) NOT NULL,
    "type" VARCHAR(20) NOT NULL,
    "script" VARCHAR(1000) NOT NULL,
    "checksum" INT,
    "installed_by" VARCHAR(100) NOT NULL,
    "installed_on" TEXT NOT NULL DEFAULT (strftime('%Y-%m-%d %H:%M:%f','now')),
    "execution_time" INT NOT NULL,
    "success" BOOLEAN NOT NULL
);
CREATE INDEX "{HISTORY}_s_idx" ON "{HISTORY}" ("success");"#
    ))
    .await
}

async fn create_history_postgres(c: &mut Conn, schema: &str) -> Result<()> {
    if exists(
        c,
        format!("select 1 from pg_tables where schemaname = '{schema}' and tablename = '{HISTORY}'"),
    )
    .await?
    {
        return Ok(());
    }
    let schema_exists = exists(c, format!("select 1 from pg_namespace where nspname = '{schema}'")).await?;
    if schema_exists {
        let tables = format!("exists (select 1 from pg_class where relnamespace = '{schema}'::regnamespace)");
        check_empty(c, &tables).await?;
    } else {
        c.execute_script(&format!("create schema \"{schema}\"")).await?;
    }
    c.execute_script(&format!(
        r#"create table "{schema}"."{HISTORY}" (
            installed_rank integer       not null,
            version        varchar(50),
            description    varchar(200)  not null,
            type           varchar(20)   not null,
            script         varchar(1000) not null,
            checksum       integer,
            installed_by   varchar(100)  not null,
            installed_on   timestamp     not null default now(),
            execution_time integer       not null,
            success        boolean       not null
        );
        alter table "{schema}"."{HISTORY}" add constraint "{HISTORY}_pk" primary key (installed_rank);
        create index "{HISTORY}_s_idx" on "{schema}"."{HISTORY}" (success);"#
    ))
    .await?;
    if !schema_exists {
        c.execute_script(&format!(
            r#"insert into "{schema}"."{HISTORY}"
               (installed_rank, description, type, script, installed_by, execution_time, success)
               values (0, '<< Flyway Schema Creation >>', 'SCHEMA', '"{schema}"', current_user, 0, true)"#
        ))
        .await?;
    }
    Ok(())
}

mod kotlin;

#[cfg(test)]
mod tests;
