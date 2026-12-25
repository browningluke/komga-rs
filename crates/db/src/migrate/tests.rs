use super::*;
use crate::{Row, SqliteOptions};
use sqlx::postgres::PgConnectOptions;

async fn sqlite() -> Db {
    Db::sqlite(SqliteOptions::default()).await.unwrap()
}

fn postgres_urls() -> Vec<String> {
    let urls = std::env::var("TEST_POSTGRES_URLS").unwrap_or_default();
    urls.split(',').filter(|u| !u.is_empty()).map(str::to_string).collect()
}

async fn postgres(url: &str, schema: &str) -> Db {
    let options: PgConnectOptions = url.parse().unwrap();
    Db::postgres(options, schema, 1, 1).await.unwrap()
}

async fn script(db: &Db, sql: &str) {
    db.write().await.unwrap().execute_script(sql).await.unwrap();
}

async fn rows(db: &Db, sql: &'static str) -> Vec<Row> {
    db.write().await.unwrap().fetch_all(&sql::raw(sql)).await.unwrap()
}

async fn strings(db: &Db, sql: &'static str) -> Vec<String> {
    rows(db, sql).await.iter().map(|r| r.at(0).unwrap()).collect()
}

async fn migrate_until(db: &Db, version: &str) {
    let mut migrations = main_migrations(Dialect::Sqlite);
    migrations.retain(|m| m.version < version);
    migrate(db, &migrations, &Placeholders::default()).await.unwrap();
}

const HISTORY_QUERY: &str = include_str!("../../tests/reference/history.sql");
const SCHEMA_QUERY: &str = include_str!("../../tests/reference/schema.sql");

fn assert_same_lines(actual: &[String], expected: &str) {
    let actual = actual.join("\n");
    for (a, e) in actual.lines().zip(expected.lines()) {
        assert_eq!(a, e);
    }
    assert_eq!(actual.trim_end(), expected.trim_end());
}

/// `scripts/db-interop --update-reference` runs these queries on databases created by the original server.
#[tokio::test]
async fn sqlite_schema_and_history_are_the_same_as_upstream() {
    let main = sqlite().await;
    migrate_main(&main, &Placeholders::default()).await.unwrap();
    let tasks = sqlite().await;
    migrate_tasks(&tasks).await.unwrap();
    for (db, expected) in [
        (main, include_str!("../../tests/reference/sqlite-main.txt")),
        (tasks, include_str!("../../tests/reference/sqlite-tasks.txt")),
    ] {
        let mut actual = strings(&db, HISTORY_QUERY).await;
        actual.extend(strings(&db, SCHEMA_QUERY).await);
        assert_same_lines(&actual, expected);
    }
}

/// Ports `SchemaParityTest.kt`. The first migration for PostgreSQL covers all the previous ones for SQLite. Afterwards
/// each migration needs one with the same version, even if there is nothing to do.
#[test]
fn given_sqlite_migrations_then_postgres_migrations_exist_for_the_same_versions() {
    for (sqlite, postgres) in [
        (main_migrations(Dialect::Sqlite), main_migrations(Dialect::Postgres)),
        (sql_migrations(SQLITE_TASKS), sql_migrations(POSTGRES_TASKS)),
    ] {
        let postgres: Vec<_> = postgres.iter().map(|m| m.version).collect();
        let sqlite = sqlite.iter().map(|m| m.version);
        assert_eq!(sqlite.filter(|v| *v >= postgres[0]).collect::<Vec<_>>(), postgres);
    }
}

/// Table, column, type, and whether it can be null, in the order of the columns. The names of types are the ones of
/// PostgreSQL. SQLite allows nullable primary keys, and views don't know.
const SQLITE_COLUMNS: &str = "
    select lower(t.name) || ' ' || lower(c.name) || ' ' || case
            when lower(c.type) like 'varchar%' then 'character varying'
            when lower(c.type) in ('int8', 'bigint') then 'bigint'
            when lower(c.type) in ('int', 'integer') then 'integer'
            when lower(c.type) in ('datetime', 'timestamp') then 'timestamp without time zone'
            when lower(c.type) = 'blob' then 'bytea'
            else lower(c.type) end
        || case when t.type = 'table' and c.\"notnull\" = 0 and c.pk = 0 then ' null' else '' end
        || case when c.pk > 0 then ' key ' || c.pk else '' end
    from sqlite_master t join pragma_table_info(t.name) c
    where t.type in ('table', 'view') and t.name not like 'sqlite%' and t.name not like 'flyway%'
    order by lower(t.name), c.cid";
const POSTGRES_COLUMNS: &str = "
    select concat(c.table_name, ' ', c.column_name, ' ', c.data_type,
        case when t.table_type = 'BASE TABLE' and c.is_nullable = 'YES' then ' null' end, ' key ' || k.ordinal_position)
    from information_schema.columns c join information_schema.tables t using (table_schema, table_name)
    left join (information_schema.key_column_usage k join information_schema.table_constraints p
            on p.constraint_name = k.constraint_name and p.constraint_schema = k.constraint_schema
            and p.constraint_type = 'PRIMARY KEY')
        on k.table_schema = c.table_schema and k.table_name = c.table_name and k.column_name = c.column_name
    where c.table_schema = current_schema() and c.table_name not like 'flyway%'
    order by c.table_name collate \"C\", c.ordinal_position";

#[tokio::test]
async fn postgres_tables_are_the_same_as_sqlite() {
    let (main, tasks) = (sqlite().await, sqlite().await);
    migrate_main(&main, &Placeholders::default()).await.unwrap();
    migrate_tasks(&tasks).await.unwrap();
    for url in postgres_urls() {
        let db = postgres(&url, "migrate_parity").await;
        script(&db, "drop schema if exists migrate_parity cascade").await;
        migrate_main(&db, &Placeholders::default()).await.unwrap();
        let expected = strings(&main, SQLITE_COLUMNS).await.join("\n");
        assert_same_lines(&strings(&db, POSTGRES_COLUMNS).await, &expected);
        script(&db, "drop schema migrate_parity cascade").await;
        migrate_tasks(&db).await.unwrap();
        let expected = strings(&tasks, SQLITE_COLUMNS).await.join("\n");
        assert_same_lines(&strings(&db, POSTGRES_COLUMNS).await, &expected);
        script(&db, "drop schema migrate_parity cascade").await;
    }
}

#[tokio::test]
async fn migrating_again_does_nothing() {
    let db = sqlite().await;
    migrate_main(&db, &Placeholders::default()).await.unwrap();
    let before = strings(&db, HISTORY_QUERY).await;
    migrate_main(&db, &Placeholders::default()).await.unwrap();
    assert_eq!(strings(&db, HISTORY_QUERY).await, before);
}

#[tokio::test]
async fn placeholders_are_replaced() {
    let values = "select value from server_settings where key like 'DELETE_EMPTY_%' order by key";
    for (enabled, expected) in [(true, ["1", "1"]), (false, ["0", "0"])] {
        let placeholders = Placeholders {
            library_file_hashing: enabled,
            library_scan_startup: enabled,
            delete_empty_collections: enabled,
            delete_empty_read_lists: enabled,
        };
        let db = sqlite().await;
        migrate_main(&db, &placeholders).await.unwrap();
        assert_eq!(strings(&db, values).await, expected);
        for url in postgres_urls() {
            let schema = format!("migrate_placeholders_{enabled}");
            let db = postgres(&url, &schema).await;
            script(&db, &format!("drop schema if exists {schema} cascade")).await;
            migrate_main(&db, &placeholders).await.unwrap();
            assert_eq!(strings(&db, values).await, expected);
            script(&db, &format!("drop schema {schema} cascade")).await;
        }
    }
}

#[tokio::test]
async fn invalid_history_is_refused() {
    for (change, expected) in [
        (
            "update flyway_schema_history set checksum = 1 where installed_rank = 1",
            "checksum mismatch for migration 20200706141854",
        ),
        (
            "update flyway_schema_history set success = 0 where installed_rank = 1",
            "failed migration to version 20200706141854",
        ),
        (
            "update flyway_schema_history set description = 'x' where installed_rank = 1",
            "migration 20200706141854 mismatch",
        ),
        (
            "update flyway_schema_history set version = '29991231000000'
                where installed_rank = (select max(installed_rank) from flyway_schema_history)",
            "newer than the latest known version",
        ),
        (
            "update flyway_schema_history set version = '20200101000000' where installed_rank = 1",
            "applied migration 20200101000000 (initial migration) is unknown",
        ),
        (
            "delete from flyway_schema_history where installed_rank = 2",
            "migration 20200730135746 was not applied",
        ),
        ("drop table flyway_schema_history", "the database is not empty"),
    ] {
        let db = sqlite().await;
        migrate_main(&db, &Placeholders::default()).await.unwrap();
        script(&db, change).await;
        let error = migrate_main(&db, &Placeholders::default())
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains(expected), "{error}");
    }
}

#[tokio::test]
async fn failed_migrations_are_rolled_back_or_recorded() {
    for (sql, recorded) in [
        ("create table a (b int); select * from missing;", 0),
        (
            "PRAGMA foreign_keys= OFF; create table a (b int); select * from missing;",
            1,
        ),
    ] {
        let db = sqlite().await;
        let migrations = sql_migrations(&[("V1__fail.sql", sql)]);
        let error = migrate(&db, &migrations, &Placeholders::default()).await.unwrap_err();
        assert!(error.to_string().contains("migration V1__fail.sql failed"), "{error}");
        assert_eq!(
            strings(&db, "select version from flyway_schema_history").await.len(),
            recorded
        );
        assert_eq!(
            strings(&db, "select name from sqlite_master where name = 'a'")
                .await
                .len(),
            recorded
        );
        assert!(migrate(&db, &migrations, &Placeholders::default()).await.is_err());
    }
}

#[tokio::test]
async fn postgres_history() {
    let history = "select concat_ws('|', installed_rank, coalesce(version, '-'), description, type, script,
        coalesce(checksum::text, '-'), installed_by, success) from flyway_schema_history order by installed_rank";
    for url in postgres_urls() {
        let db = postgres(&url, "migrate_history").await;
        script(&db, "drop schema if exists migrate_history cascade").await;
        // servers starting at the same time
        let other = postgres(&url, "migrate_history").await;
        let placeholders = Placeholders::default();
        let (a, b) = tokio::join!(migrate_main(&db, &placeholders), migrate_main(&other, &placeholders));
        a.unwrap();
        b.unwrap();
        assert_eq!(
            strings(&db, history).await[..2],
            [
                r#"0|-|<< Flyway Schema Creation >>|SCHEMA|"migrate_history"|-|komga|t"#,
                "1|20261020111142|baseline|SQL|V20261020111142__baseline.sql|-761578553|komga|t",
            ]
        );
        script(&db, "drop schema migrate_history cascade").await;

        // the schema was created by an administrator
        script(&db, "create schema migrate_history").await;
        migrate_tasks(&db).await.unwrap();
        assert_eq!(
            strings(&db, history).await,
            ["1|20261002175358|baseline|SQL|V20261002175358__baseline.sql|1676782440|komga|t"]
        );
        script(&db, "drop table flyway_schema_history").await;
        assert!(migrate_tasks(&db).await.unwrap_err().to_string().contains("not empty"));
        script(&db, "drop schema migrate_history cascade").await;
    }
}

#[tokio::test]
async fn sessions() {
    let mut dbs = vec![sqlite().await];
    for url in postgres_urls() {
        let db = postgres(&url, "migrate_sessions").await;
        script(&db, "drop schema if exists migrate_sessions cascade").await;
        dbs.push(db);
    }
    for db in dbs {
        migrate_sessions(&db).await.unwrap();
        migrate_sessions(&db).await.unwrap();
        assert!(strings(&db, "select id from session").await.is_empty());
        if db.dialect() == Dialect::Postgres {
            script(&db, "drop schema migrate_sessions cascade").await;
        }
    }
}

const BOOKS: &str = "
    insert into library (id, name, root) values ('l', 'l', 'file:/l/');
    insert into series (id, name, url, file_last_modified, library_id) values
        ('s1', 'Éclair', 'file:/l/s1/', '2020-01-01 00:00:00', 'l'), ('s2', 's2', 'file:/l/s2/', '2020-01-01 00:00:00', 'l');
    insert into book (id, name, url, series_id, file_last_modified, library_id) values
        ('b1', 'b1', 'file:/l/b1', 's1', '2020-01-01 00:00:00', 'l'), ('b2', 'b2', 'file:/l/b2', 's1', '2020-01-01 00:00:00', 'l'),
        ('b3', 'b3', 'file:/l/b3', 's1', '2020-01-01 00:00:00', 'l'), ('b4', 'b4', 'file:/l/b4', 's2', '2020-01-01 00:00:00', 'l');";

#[tokio::test]
async fn thumbnails_and_metadata_fields() {
    let db = sqlite().await;
    migrate_until(&db, "20200810154729").await;
    script(&db, BOOKS).await;
    script(
        &db,
        "insert into media (book_id, status, thumbnail) values ('b1', 'READY', x'0102'), ('b4', 'ERROR', null);
         insert into series_metadata (series_id, status, title, title_sort) values
            ('s1', 'ONGOING', 's1', 's1'), ('s2', 'ONGOING', 's2', 's2');
         insert into book_metadata (book_id, title, number, number_sort, age_rating, publisher, reading_direction, publisher_lock)
         values ('b1', 'b1', '1', 1, 10, 'first', 'VERTICAL', 1), ('b2', 'b2', '2', 2, 18, 'second', 'WEBTOON', 0),
            ('b3', 'b3', '3', 3, null, '', 'WEBTOON', 0), ('b4', 'b4', '1', 1, null, '', null, 0);",
    )
    .await;
    migrate_until(&db, "20210624165023").await;

    let thumbnails = rows(
        &db,
        "select * from thumbnail_book where type = 'GENERATED' and selected = 1 order by book_id",
    )
    .await;
    assert_eq!(thumbnails.len(), 2);
    assert_eq!(thumbnails[0].get::<String>("id").unwrap().len(), 13);
    assert_eq!(thumbnails[0].get::<String>("book_id").unwrap(), "b1");
    assert_eq!(
        thumbnails[0].get::<Option<Vec<u8>>>("thumbnail").unwrap(),
        Some(vec![1, 2])
    );
    assert_eq!(thumbnails[1].get::<Option<Vec<u8>>>("thumbnail").unwrap(), None);

    let metadata = strings(
        &db,
        "select series_id || '|' || coalesce(age_rating, '-') || '|' || age_rating_lock || '|' || publisher || '|' || publisher_lock
            || '|' || coalesce(reading_direction, '-') || '|' || reading_direction_lock from series_metadata order by series_id",
    )
    .await;
    assert_eq!(metadata, ["s1|18|0|second|1|WEBTOON|0", "s2|-|0||0|-|0"]);
}

#[tokio::test]
async fn missing_metadata_languages_and_locators() {
    let db = sqlite().await;
    migrate_until(&db, "20210624165023").await;
    script(&db, BOOKS).await;
    script(
        &db,
        "insert into series_metadata (series_id, status, title, title_sort) values ('s2', 'ENDED', 's2', 's2');
         insert into book_metadata_aggregation (series_id) values ('s2');",
    )
    .await;
    migrate_until(&db, "20230801104436").await;
    let metadata = "select series_id || '|' || status || '|' || title || '|' || title_sort from series_metadata order by series_id";
    assert_eq!(
        strings(&db, metadata).await,
        ["s1|ONGOING|Éclair|Eclair", "s2|ENDED|s2|s2"]
    );
    let aggregations = "select series_id from book_metadata_aggregation order by series_id";
    assert_eq!(strings(&db, aggregations).await, ["s1", "s2"]);

    script(
        &db,
        "update series_metadata set language = 'eng' where series_id = 's1';
         update series_metadata set language = 'en_US' where series_id = 's2';",
    )
    .await;
    migrate_until(&db, "20240422132621").await;
    assert_eq!(
        strings(&db, "select language from series_metadata order by series_id").await,
        ["en", "und"]
    );

    let gz = |json: &str| sql::serialize_json_gz(&serde_json::from_str::<serde_json::Value>(json).unwrap()).unwrap();
    let locators = [
        (
            "b1",
            gz(
                r#"{"href":"http://host/api/v1/books/b1/resource/a/resource/1.html","type":"t","locations":{"progression":0.5}}"#,
            ),
        ),
        ("b2", gz(r#"{"href":"a.html","type":"t"}"#)),
        ("b3", gz(r#"{"type":"t"}"#)),
        ("b4", vec![1, 2]),
    ];
    script(
        &db,
        "insert into user (id, email, password) values ('u', 'u@example.org', '')",
    )
    .await;
    for (book, locator) in &locators {
        let fields = vec![
            ("book_id", (*book).into()),
            ("user_id", "u".into()),
            ("page", 1.into()),
            ("completed", false.into()),
            ("locator", locator.clone().into()),
        ];
        let mut c = db.write().await.unwrap();
        c.execute(&sql::insert("read_progress", fields)).await.unwrap();
    }
    migrate_main(&db, &Placeholders::default()).await.unwrap();
    let rows = rows(&db, "select locator from read_progress order by book_id").await;
    let actual: Vec<Vec<u8>> = rows.iter().map(|r| r.at(0).unwrap()).collect();
    let json = |gz: &[u8]| sql::deserialize_json_gz::<serde_json::Value>(gz).unwrap().to_string();
    assert_eq!(
        json(&actual[0]),
        r#"{"href":"a/resource/1.html","type":"t","locations":{"progression":0.5}}"#
    );
    assert_eq!(json(&actual[1]), r#"{"href":"a.html","type":"t"}"#);
    assert_eq!(actual[2..], [locators[2].1.clone(), locators[3].1.clone()]);
}
