//! Creates or upgrades the databases, to check that the original server can open them.
//!
//! `migrate <directory>` for SQLite, `migrate <postgres url> <schema>` for PostgreSQL.
use komga_db::migrate::{Placeholders, migrate_main, migrate_sessions, migrate_tasks};
use komga_db::{Db, Result, SqliteOptions};

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (main, tasks, sessions) = match args.as_slice() {
        [directory] => {
            let open = |name: &str| {
                Db::sqlite(SqliteOptions {
                    file: Some(format!("{directory}/{name}")),
                    ..Default::default()
                })
            };
            (
                open("database.sqlite").await?,
                open("tasks.sqlite").await?,
                open("sessions-rs.sqlite").await?,
            )
        }
        [url, schema] => {
            let options: sqlx::postgres::PgConnectOptions = url.parse()?;
            let open = |suffix: &str| {
                let options = options.clone();
                let schema = format!("{schema}{suffix}");
                async move { Db::postgres(options, &schema, 1, 1).await }
            };
            (open("").await?, open("_tasks").await?, open("_sessions_rs").await?)
        }
        _ => panic!("usage: migrate <directory> | migrate <postgres url> <schema>"),
    };
    migrate_main(&main, &Placeholders::default()).await?;
    migrate_tasks(&tasks).await?;
    migrate_sessions(&sessions).await?;
    for db in [main, tasks, sessions] {
        db.close().await;
    }
    println!("migrated");
    Ok(())
}
