use super::*;
use crate::migrate::{Placeholders, migrate_main, migrate_sessions, migrate_tasks};
use crate::{Db, SqliteOptions};

const TIMESTAMP: &str = "timestamp without time zone";

fn text(value: &str) -> Value {
    Value::Text(value.into())
}

/// Ports `test_migrate.py`.
#[test]
fn valid_values() {
    use Value::{Binary, Boolean, Integer, Null, Real};
    for (value, data_type, expected) in [
        (Null, "boolean", Null),
        (text("2024-01-02 03:04:05"), TIMESTAMP, text("2024-01-02 03:04:05")),
        (text("2024-01-02T03:04"), TIMESTAMP, text("2024-01-02 03:04:00")),
        (text("2024-01-02 03:04:05Z"), TIMESTAMP, text("2024-01-02 03:04:05")),
        (text("2024-01-02 03:04:05.0"), TIMESTAMP, text("2024-01-02 03:04:05")),
        (
            text("2024-01-02 03:04:05.120"),
            TIMESTAMP,
            text("2024-01-02 03:04:05.12"),
        ),
        (
            text("2024-01-02 03:04:05.123999999"),
            TIMESTAMP,
            text("2024-01-02 03:04:05.123999"),
        ),
        (
            text("2024-12-31 23:59:59.999999999"),
            TIMESTAMP,
            text("2024-12-31 23:59:59.999999"),
        ),
        (text("-0001-01-01 00:00"), TIMESTAMP, text("0002-01-01 00:00:00 BC")),
        (text("2024-01-02"), "date", text("2024-01-02")),
        (text("0000-01-01"), "date", text("0001-01-01 BC")),
        (text("+20201-01-01"), "date", text("20201-01-01")),
        (Integer(0), "boolean", Boolean(false)),
        (Integer(1), "boolean", Boolean(true)),
        (Integer(5), "integer", Integer(5)),
        (text("5"), "integer", Integer(5)),
        (Real(5.0), "bigint", Integer(5)),
        (Integer((1 << 62) + 1), "bigint", Integer((1 << 62) + 1)),
        (Real(1.5), "real", Real(1.5)),
        (Real(0.1), "real", Real(f64::from(0.1f32))),
        (Integer(1), "real", Real(1.0)),
        (Integer(5), "character varying", text("5")),
        (text("a\0b"), "character varying", text("ab")),
        (Binary(vec![0, 1]), "bytea", Binary(vec![0, 1])),
    ] {
        assert_eq!(
            convert(value.clone(), data_type),
            Ok(expected),
            "{value:?} as {data_type}"
        );
    }
}

#[test]
fn invalid_values() {
    use Value::{Binary, Integer, Real};
    for (value, data_type) in [
        (Integer(2), "boolean"),
        (text("true"), "boolean"),
        (Real(1.5), "integer"),
        (Integer(1 << 40), "integer"),
        (Real(1e30), "bigint"),
        (text("abc"), "integer"),
        (Real(1e300), "real"),
        (text("yesterday"), TIMESTAMP),
        (Integer(1704164645000), TIMESTAMP),
        (text("2024"), "date"),
        (text("text"), "bytea"),
        (Binary(b"binary".to_vec()), "character varying"),
        (Integer(1), "unknown"),
    ] {
        assert!(convert(value.clone(), data_type).is_err(), "{value:?} as {data_type}");
    }
}

#[test]
fn checksums() {
    fn checksum(rows: &[&[Value]]) -> Checksum {
        let mut result = Checksum::default();
        rows.iter().for_each(|row| result.add(row, &mut vec![]));
        result
    }
    use Value::{Integer, Null};
    let (a, b): (&[Value], &[Value]) = (&[Integer(1), text("a")], &[Integer(2), Value::Binary(vec![1])]);
    assert_eq!(checksum(&[a, b]), checksum(&[b, a]));
    assert_ne!(checksum(&[a]), checksum(&[&[Integer(1), text("b")]]));
    assert_ne!(checksum(&[&[Null]]), checksum(&[&[text("")]]));
    assert_ne!(
        checksum(&[&[text("ab"), text("")]]),
        checksum(&[&[text("a"), text("b")]])
    );
    assert_ne!(checksum(&[&[Integer(1)], &[Integer(1)]]), checksum(&[&[Integer(1)]]));
}

/// A directory with databases, and an empty target in PostgreSQL.
struct Fixture {
    directory: TempDir,
    options: Options,
    /// The database where others are created.
    server: PgConnectOptions,
}

async fn administer(server: &PgConnectOptions, sql: &str) {
    let mut c = server.connect().await.unwrap();
    sqlx::raw_sql(AssertSqlSafe(sql.to_string()))
        .execute(&mut c)
        .await
        .unwrap();
    c.close().await.unwrap();
}

const TARGETS: [&str; 3] = ["", "_tasks", "_sessions_rs"];

impl Fixture {
    async fn all() -> Vec<Fixture> {
        let mut fixtures = vec![];
        for url in std::env::var("TEST_POSTGRES_URLS")
            .unwrap_or_default()
            .split(',')
            .filter(|u| !u.is_empty())
        {
            let directory = tempfile::tempdir().unwrap();
            let name = directory.path().file_name().unwrap().to_str().unwrap().to_lowercase();
            let name = format!("copy_{}", name.replace(|c: char| !c.is_ascii_alphanumeric(), ""));
            // a database of its own, because the copy refuses to run when a server is connected to the same one
            let server: PgConnectOptions = url.parse().unwrap();
            administer(&server, &format!("create database {name}")).await;
            let options = Options {
                sqlite_dir: directory.path().into(),
                postgres: server.clone().database(&name),
                schema: name,
                dry_run: false,
                skip_orphans: false,
            };
            let fixture = Fixture {
                directory,
                options,
                server,
            };
            for (i, suffix) in TARGETS.iter().enumerate() {
                let file = ["database.sqlite", "tasks.sqlite", "sessions-rs.sqlite"][i];
                for db in [fixture.sqlite(file).await, fixture.postgres(suffix).await] {
                    match i {
                        0 => migrate_main(&db, &Placeholders::default()).await.unwrap(),
                        1 => migrate_tasks(&db).await.unwrap(),
                        _ => migrate_sessions(&db).await.unwrap(),
                    }
                    db.close().await;
                }
            }
            fixture
                .execute(
                    "insert into library (id, name, root) values ('l', 'a' || char(0) || 'b\\N\t\n\r\"é漫🐛', '\\x00');
                    insert into series (id, file_last_modified, name, url, library_id)
                        values ('s', '2024-01-02T03:04:05.123999999', '', '', 'l');
                    insert into book (id, file_last_modified, name, url, series_id, library_id, file_size)
                        values ('b', '0000-02-29 00:00:00', 'x', 'y', 's', 'l', 9007199254740993);
                    insert into thumbnail_book (id, thumbnail, type, book_id)
                        values ('t', randomblob(300000), 'GENERATED', 'b'), ('u', x'', 'SIDECAR', 'b'), ('v', null, 'SIDECAR', 'b');
                    insert into book_metadata (book_id, number, number_sort, title, release_date)
                        values ('b', '1', 0.1, 't', '2024-02-29');",
                )
                .await;
            fixtures.push(fixture);
        }
        fixtures
    }

    async fn sqlite(&self, file: &str) -> Db {
        let path = self.directory.path().join(file);
        Db::sqlite(SqliteOptions {
            file: Some(path.to_str().unwrap().into()),
            // like databases of versions which didn't check them
            pragmas: vec![("foreign_keys".into(), "off".into())],
            ..Default::default()
        })
        .await
        .unwrap()
    }

    async fn postgres(&self, suffix: &str) -> Db {
        let schema = format!("{}{suffix}", self.options.schema);
        Db::postgres(self.options.postgres.clone(), &schema, 1, 1)
            .await
            .unwrap()
    }

    async fn execute(&self, sql: &str) {
        let db = self.sqlite("database.sqlite").await;
        db.write().await.unwrap().execute_script(sql).await.unwrap();
        db.close().await;
    }

    /// The messages, or the error.
    async fn copy(&self) -> Result<String, String> {
        let mut lines = vec![];
        copy_to_postgresql(&self.options, |line| lines.push(line.to_string()))
            .await
            .map_err(|e| e.to_string())?;
        Ok(lines.join("\n"))
    }

    async fn query(&self, sql: &str) -> String {
        let db = self.postgres("").await;
        let query = sea_query::Query::select()
            .expr(sea_query::Expr::cust(format!("({sql})")))
            .take();
        let row = db.read().await.unwrap().fetch_one(&query).await.unwrap();
        db.close().await;
        row.at(0).unwrap()
    }

    async fn books(&self) -> String {
        self.query("select count(*)::text from book").await
    }

    async fn drop(self) {
        let database = &self.options.schema;
        administer(&self.server, &format!("drop database {database} with (force)")).await;
    }
}

#[tokio::test]
async fn copies_everything_without_changing_the_files() {
    for mut fixture in Fixture::all().await {
        let sessions = fixture.sqlite("sessions-rs.sqlite").await;
        let session = "insert into session (id, user_id, created_date, last_access_date, expiry_date)
            values ('1', 'u', '2024-01-02 03:04:05', '2024-01-02 03:04:05', '2024-01-02 03:04:05')";
        sessions.write().await.unwrap().execute_script(session).await.unwrap();
        sessions.close().await;
        // the original server only makes its schema when it starts
        std::fs::write(fixture.directory.path().join("sessions.sqlite"), "").unwrap();
        let read = |f: &Fixture| std::fs::read(f.directory.path().join("database.sqlite")).unwrap();
        let before = read(&fixture);

        fixture.options.dry_run = true;
        assert!(fixture.copy().await.unwrap().ends_with("nothing was changed"));
        assert_eq!(fixture.books().await, "0");

        fixture.options.dry_run = false;
        let messages = fixture.copy().await.unwrap();
        assert!(
            messages.contains("removed NUL characters from 1 values of library.name"),
            "{messages}"
        );
        assert!(
            messages.contains("_sessions has no tables, skipping sessions.sqlite"),
            "{messages}"
        );
        assert!(!messages.contains("skipping sessions-rs"), "{messages}");
        assert!(read(&fixture) == before);
        for (query, expected) in [
            ("select name from library", "ab\\N\t\n\r\"é漫🐛"),
            ("select root from library", "\\x00"),
            (
                "select file_last_modified::text from series",
                "2024-01-02 03:04:05.123999",
            ),
            ("select file_last_modified::text from book", "0001-02-29 00:00:00 BC"),
            ("select file_size::text from book", "9007199254740993"),
            ("select number_sort::text from book_metadata", "0.1"),
            (
                "select string_agg(id || coalesce(length(thumbnail)::text, '-'), ' ' order by id) from thumbnail_book",
                "t300000 u0 v-",
            ),
        ] {
            assert_eq!(fixture.query(query).await, expected, "{query}");
        }
        let sessions = format!("select user_id from {}_sessions_rs.session", fixture.options.schema);
        assert_eq!(fixture.query(&sessions).await, "u");

        let error = fixture.copy().await.unwrap_err();
        assert!(error.contains("library is not empty"), "{error}");
        fixture.drop().await;
    }
}

#[tokio::test]
async fn orphans() {
    for mut fixture in Fixture::all().await {
        // the media of a book whose series doesn't exist
        fixture
            .execute(
                "insert into book (id, file_last_modified, name, url, series_id, library_id)
                    values ('orphan', '2024-01-02 03:04:05', '', '', 'none', 'l');
                insert into media (book_id, status) values ('orphan', 'READY'), ('b', 'READY');",
            )
            .await;
        let error = fixture.copy().await.unwrap_err();
        assert!(error.contains("--skip-orphans"), "{error}");
        fixture.options.skip_orphans = true;
        let messages = fixture.copy().await.unwrap();
        for table in ["book: 1", "media: 1"] {
            let line = format!("{}.{table}", fixture.options.schema);
            assert!(messages.contains(&line), "{messages}");
        }
        assert_eq!(fixture.query("select string_agg(book_id, ' ') from media").await, "b");
        assert_eq!(fixture.books().await, "1");
        fixture.drop().await;
    }
}

#[tokio::test]
async fn changes_which_are_only_in_the_wal() {
    for fixture in Fixture::all().await {
        // still open, like after a crash
        let db = fixture.sqlite("database.sqlite").await;
        let mut c = db.write().await.unwrap();
        c.execute_script("pragma wal_autocheckpoint = 0; insert into library (id, name, root) values ('w', 'w', 'w')")
            .await
            .unwrap();
        let wal = fixture.directory.path().join("database.sqlite-wal");
        let before = std::fs::read(&wal).unwrap();
        assert!(!before.is_empty());
        fixture.copy().await.unwrap();
        assert!(std::fs::read(&wal).unwrap() == before);
        assert_eq!(fixture.query("select name from library where id = 'w'").await, "w");
        drop(c);
        db.close().await;
        fixture.drop().await;
    }
}

#[tokio::test]
async fn failures_change_nothing() {
    for fixture in Fixture::all().await {
        for (change, message, undo) in [
            (
                "update book_metadata set release_date = 'soon'",
                "table book_metadata, column release_date, rowid 1: can't convert 'soon' to date: not a date",
                "update book_metadata set release_date = null",
            ),
            (
                "alter table book add column extra varchar",
                "different tables or columns: book",
                "alter table book drop column extra",
            ),
            (
                "update flyway_schema_history set version = '19990101000000' where version = (select max(version) from flyway_schema_history)",
                "upgrade the Komga instance that uses SQLite",
                "update flyway_schema_history set version = '20990101000000' where version = '19990101000000'",
            ),
            (
                "select 1",
                "upgrade the Komga instance that uses PostgreSQL",
                "select 1",
            ),
        ] {
            fixture.execute(change).await;
            let error = fixture.copy().await.unwrap_err();
            assert!(error.contains(message), "{error}");
            assert_eq!(fixture.books().await, "0");
            fixture.execute(undo).await;
        }

        std::fs::write(fixture.directory.path().join("database.sqlite"), "text").unwrap();
        assert!(fixture.copy().await.is_err());
        std::fs::remove_file(fixture.directory.path().join("database.sqlite")).unwrap();
        assert!(fixture.copy().await.unwrap_err().contains("database.sqlite not found"));
        fixture.drop().await;
    }
}

#[tokio::test]
async fn target_without_tables() {
    for mut fixture in Fixture::all().await {
        let schema = std::mem::replace(&mut fixture.options.schema, "copy_missing".into());
        let error = fixture.copy().await.unwrap_err();
        assert!(error.contains("copy_missing has no Komga tables"), "{error}");
        fixture.options.schema = schema;
        fixture.drop().await;
    }
}
