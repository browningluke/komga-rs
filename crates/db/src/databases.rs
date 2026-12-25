//! Opens the databases of the configuration. Ports `DataSourcesConfiguration.kt`, `FlywaySessionsMigrationInitializer.kt`,
//! and `FlywayTasksMigrationInitializer.kt`.
use crate::migrate::{Placeholders, migrate_main, migrate_sessions, migrate_tasks};
use crate::{Db, SqliteOptions};
use indexmap::IndexMap;
use komga_core::config::{Config, Database, JournalMode, KomgaProperties, PostgresConnection};
use komga_core::{Error, Result};
use sqlx::postgres::{PgConnectOptions, PgSslMode};
use sqlx::sqlite::SqliteJournalMode;
use std::path::Path;

/// Cheap to clone.
#[derive(Clone, Debug)]
pub struct Databases {
    pub main: Db,
    pub tasks: Db,
    pub sessions: Db,
}

impl Databases {
    /// Creates the databases if they don't exist, and migrates them.
    pub async fn open(config: &Config) -> Result<Self> {
        let komga = &config.komga;
        let databases = match komga.postgresql.connection()? {
            Some(connection) => Self::postgres(komga, &connection).await?,
            None => Self::sqlite(komga).await?,
        };
        migrate_main(&databases.main, &placeholders(&config.flyway_placeholders)?).await?;
        migrate_tasks(&databases.tasks).await?;
        migrate_sessions(&databases.sessions).await?;
        Ok(databases)
    }

    async fn sqlite(komga: &KomgaProperties) -> Result<Self> {
        komga.make_dirs();
        komga.check_databases_path()?;
        // the original server also keeps sessions in memory when this is off
        let mut sessions = SqliteOptions::default();
        if komga.jdbc_session_enabled {
            sessions = sqlite_options(&komga.sessions_db);
            sessions.file = sessions.file.as_deref().map(sessions_file);
        }
        let mut tasks = sqlite_options(&komga.tasks_db);
        if tasks.journal_mode == Some(SqliteJournalMode::Wal) {
            // Each task needs several commits, which would all wait for the disk. The file can't be damaged, but the last
            // changes can be lost in a power cut: tasks run again, or are added again by the next scan. The configured
            // pragmas come after this one.
            tasks.pragmas.insert(0, ("synchronous".to_owned(), "NORMAL".to_owned()));
        }
        Ok(Databases {
            main: open_sqlite(sqlite_options(&komga.database), "komga.database.file").await?,
            tasks: open_sqlite(tasks, "komga.tasks-db.file").await?,
            sessions: open_sqlite(sessions, "komga.sessions-db.file").await?,
        })
    }

    async fn postgres(komga: &KomgaProperties, connection: &PostgresConnection) -> Result<Self> {
        if !connection.ignored.is_empty() {
            let ignored = connection.ignored.join(", ");
            tracing::warn!("These parameters of komga.postgresql.url are ignored: {ignored}");
        }
        let postgresql = &komga.postgresql;
        let options = postgres_options(connection)?;
        let sessions = match komga.jdbc_session_enabled {
            // not the schema of the original server, which can't read these sessions
            true => {
                let schema = format!("{}_rs", postgresql.sessions_schema());
                Db::postgres(options.clone(), &schema, 2, 1).await?
            }
            false => Db::sqlite(SqliteOptions::default()).await?,
        };
        let (reads, writes) = (postgresql.pool_size, postgresql.write_pool_size);
        Ok(Databases {
            main: Db::postgres(options.clone(), &postgresql.schema, reads, writes).await?,
            tasks: Db::postgres(options, &postgresql.tasks_schema(), 2, 1).await?,
            sessions,
        })
    }

    pub async fn close(&self) {
        for db in [&self.main, &self.tasks, &self.sessions] {
            db.close().await;
        }
    }
}

async fn open_sqlite(options: SqliteOptions, name: &str) -> Result<Db> {
    let file = options.file.clone().unwrap_or_default();
    let error = |e| Error::Configuration(format!("Could not open the database '{file}' of {name}: {e}"));
    Db::sqlite(options).await.map_err(error)
}

fn sqlite_options(database: &Database) -> SqliteOptions {
    SqliteOptions {
        file: database.path().map(String::from),
        journal_mode: database.journal_mode.map(|mode| match mode {
            JournalMode::Delete => SqliteJournalMode::Delete,
            JournalMode::Truncate => SqliteJournalMode::Truncate,
            JournalMode::Persist => SqliteJournalMode::Persist,
            JournalMode::Memory => SqliteJournalMode::Memory,
            JournalMode::Wal => SqliteJournalMode::Wal,
            JournalMode::Off => SqliteJournalMode::Off,
        }),
        busy_timeout: database.busy_timeout,
        pragmas: database.all_pragmas(),
        read_pool_size: database.read_pool_size(),
    }
}

/// `sessions.sqlite` becomes `sessions-rs.sqlite`, because the original server can't read these sessions.
fn sessions_file(file: &str) -> String {
    let path = Path::new(file);
    let mut name = path.file_stem().unwrap_or_default().to_os_string();
    name.push("-rs");
    if let Some(extension) = path.extension() {
        name.push(".");
        name.push(extension);
    }
    path.with_file_name(name).to_string_lossy().into_owned()
}

/// The application has a name, so that copying a database can check that no server uses it.
pub fn postgres_options(connection: &PostgresConnection) -> Result<PgConnectOptions> {
    let mut options = PgConnectOptions::new_without_pgpass()
        .host(&connection.host)
        .port(connection.port)
        .database(&connection.database)
        .application_name(connection.application_name.as_deref().unwrap_or("komga"));
    if let Some(username) = &connection.username {
        options = options.username(username);
    }
    if let Some(password) = &connection.password {
        options = options.password(password);
    }
    if let Some(mode) = &connection.ssl_mode {
        let mode: PgSslMode = mode.parse().map_err(|e| Error::Configuration(format!("{e}")))?;
        options = options.ssl_mode(mode);
    }
    if let Some(path) = &connection.ssl_root_cert {
        options = options.ssl_root_cert(path);
    }
    if let Some(path) = &connection.ssl_cert {
        options = options.ssl_client_cert(path);
    }
    if let Some(path) = &connection.ssl_key {
        options = options.ssl_client_key(path);
    }
    Ok(options)
}

fn placeholders(values: &IndexMap<String, String>) -> Result<Placeholders> {
    let get = |name: &str, default: bool| {
        let normalize = |n: &str| n.replace(['-', '_'], "").to_lowercase();
        let value = values.iter().find(|(key, _)| normalize(key) == normalize(name));
        match value.map(|(_, value)| value.trim().to_lowercase()).as_deref() {
            None => Ok(default),
            Some("true" | "1") => Ok(true),
            Some("false" | "0") => Ok(false),
            Some(_) => Err(Error::Configuration(format!(
                "spring.flyway.placeholders.{name} must be true or false"
            ))),
        }
    };
    let default = Placeholders::default();
    Ok(Placeholders {
        library_file_hashing: get("library-file-hashing", default.library_file_hashing)?,
        library_scan_startup: get("library-scan-startup", default.library_scan_startup)?,
        delete_empty_collections: get("delete-empty-collections", default.delete_empty_collections)?,
        delete_empty_read_lists: get("delete-empty-read-lists", default.delete_empty_read_lists)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(settings: &[(&str, &str)], directory: &Path) -> Config {
        let settings = settings.iter().map(|(k, v)| (k.to_string(), v.to_string()));
        Config::load_from(&[], settings, directory).unwrap()
    }

    #[test]
    fn sessions_have_their_own_file() {
        assert_eq!(sessions_file("/config/sessions.sqlite"), "/config/sessions-rs.sqlite");
        assert_eq!(sessions_file("localdb-sessions"), "localdb-sessions-rs");
    }

    #[tokio::test]
    async fn sqlite_files_are_created() {
        let directory = tempfile::tempdir().unwrap();
        let config_dir = directory.path().join("new");
        let settings = [
            ("komga.config-dir", config_dir.to_str().unwrap()),
            ("komga.file-hashing", "false"),
        ];
        let config = config(&settings, directory.path());
        assert!(!placeholders(&config.flyway_placeholders).unwrap().library_file_hashing);
        for _ in 0..2 {
            Databases::open(&config).await.unwrap().close().await;
        }
        for file in ["database.sqlite", "tasks.sqlite", "sessions-rs.sqlite"] {
            assert!(config_dir.join(file).is_file(), "{file}");
        }
        assert!(!config_dir.join("sessions.sqlite").exists());
    }

    #[tokio::test]
    async fn sessions_can_be_in_memory() {
        let directory = tempfile::tempdir().unwrap();
        let settings = [
            ("komga.config-dir", directory.path().to_str().unwrap()),
            ("komga.jdbc-session-enabled", "false"),
        ];
        let config = config(&settings, directory.path());
        Databases::open(&config).await.unwrap().close().await;
        assert!(!directory.path().join("sessions-rs.sqlite").exists());
    }

    #[tokio::test]
    async fn postgres_schemas_are_created() {
        let urls = std::env::var("TEST_POSTGRES_URLS").unwrap_or_default();
        for url in urls.split(',').filter(|u| !u.is_empty()) {
            let schema = format!("test_{}", komga_core::tsid::new_id().to_lowercase());
            let host = url.rsplit_once('@').unwrap().1;
            let url = format!("jdbc:postgresql://{host}?reWriteBatchedInserts=true");
            let settings = [
                ("komga.postgresql.url", url.as_str()),
                ("komga.postgresql.username", "komga"),
                ("komga.postgresql.password", "komga"),
                ("komga.postgresql.schema", &schema),
            ];
            let databases = Databases::open(&config(&settings, Path::new("/"))).await.unwrap();
            let mut c = databases.main.write().await.unwrap();
            for suffix in ["", "_tasks", "_sessions_rs"] {
                // fails if the schema doesn't exist
                let drop = format!("drop schema {schema}{suffix} cascade");
                c.execute_script(&drop).await.unwrap();
            }
            drop(c);
            databases.close().await;
        }
    }
}
