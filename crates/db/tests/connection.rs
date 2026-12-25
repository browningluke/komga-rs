use chrono::NaiveDateTime;
use komga_db::{Conn, Db, Dialect, SqliteOptions, migrate::checksum, sql};
use sea_query::{Alias, Expr, ExprTrait, Order, Query};

async fn databases() -> Vec<Db> {
    let mut dbs = vec![Db::sqlite(SqliteOptions::default()).await.unwrap()];
    for url in std::env::var("TEST_POSTGRES_URLS")
        .unwrap_or_default()
        .split(',')
        .filter(|u| !u.is_empty())
    {
        dbs.push(Db::postgres(url.parse().unwrap(), "pg_temp", 1, 1).await.unwrap());
    }
    dbs
}

async fn setup(c: &mut Conn) {
    let collate = if c.dialect() == Dialect::Postgres {
        "collate \"und-x-icu\""
    } else {
        ""
    };
    c.execute_script(&format!(
        "create temporary table t (id varchar primary key, name varchar {collate}, n int, r real, b boolean, d timestamp, x {});",
        if c.dialect() == Dialect::Postgres { "bytea" } else { "blob" }
    ))
    .await
    .unwrap();
}

fn t(s: &'static str) -> Alias {
    Alias::new(s)
}

#[tokio::test]
async fn round_trip_and_sort_on_all_databases() {
    let date: NaiveDateTime = "2026-12-25T10:24:52.515111".parse().unwrap();
    for db in databases().await {
        let mut c = db.begin().await.unwrap();
        setup(&mut c).await;
        for (id, name) in [("1", "Zoo"), ("2", "éclair"), ("3", "Eclipse"), ("4", "eclair")] {
            let insert = Query::insert()
                .into_table(t("t"))
                .columns(["id", "name", "n", "r", "b", "d", "x"].map(t))
                .values_panic([
                    id.into(),
                    name.into(),
                    3.into(),
                    1.5f32.into(),
                    true.into(),
                    date.into(),
                    vec![1u8, 0].into(),
                ])
                .to_owned();
            assert_eq!(c.execute(&insert).await.unwrap(), 1);
        }
        let d = c.dialect();
        let mut q = Query::select()
            .columns(["id", "name", "n", "r", "b", "d", "x"].map(t))
            .from(t("t"))
            .to_owned();
        sql::order_by(&mut q, sql::unicode_3(Expr::col(t("name")), d), Order::Asc);
        let rows = c.fetch_all(&q).await.unwrap();
        let ids: Vec<String> = rows.iter().map(|r| r.get("ID").unwrap()).collect();
        assert_eq!(ids, ["4", "2", "3", "1"], "{d:?}");
        assert_eq!(rows[0].get::<i32>("n").unwrap(), 3);
        assert_eq!(rows[0].get::<f32>("r").unwrap(), 1.5);
        assert!(rows[0].get::<bool>("b").unwrap());
        assert_eq!(rows[0].get::<Option<NaiveDateTime>>("d").unwrap(), Some(date));
        assert_eq!(rows[0].get::<Vec<u8>>("x").unwrap(), [1, 0]);
        c.commit().await.unwrap();
    }
}

#[tokio::test]
async fn sqlite_functions() {
    let db = Db::sqlite(SqliteOptions::default()).await.unwrap();
    let mut c = db.read().await.unwrap();
    let q = Query::select()
        .expr(sql::strip_accents(Expr::val("Éclair")).eq("Eclair"))
        .expr(Expr::cust("'Batman' REGEXP '^bat'"))
        .expr(Expr::cust("'eclair' = 'ÉCLAIR' COLLATE COLLATION_UNICODE_1"))
        .to_owned();
    let row = c.fetch_one(&q).await.unwrap();
    assert!((0..3).all(|i| row.at::<bool>(i).unwrap()));
}

/// Checksums taken from a database created by the original server.
#[test]
fn flyway_checksums() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/migrations/");
    for (file, expected) in [
        (
            "db/migration/sqlite/V20200706141854__initial_migration.sql",
            -1579414329,
        ),
        (
            "db/migration/sqlite/V20200810165912__thumbnails_part_3.sql",
            -1605352325,
        ),
        (
            "db/migration/sqlite/V20200820154318__metadata_fields_part_3.sql",
            -1721771857,
        ),
        ("tasks/migration/sqlite/V20231013114850__tasks.sql", 1745982750),
    ] {
        assert_eq!(
            checksum(&std::fs::read_to_string(format!("{dir}{file}")).unwrap()),
            expected,
            "{file}"
        );
    }
}
