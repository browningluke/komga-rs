//! Ports the tests of the Kotlin DAOs. Each test runs on SQLite, and on the servers of `TEST_POSTGRES_URLS`.
mod book;
mod library;
mod media;
mod metadata;
mod misc;
mod page_hash;
mod read_progress;
mod series;
mod sync_point;
mod tasks;
mod thumbnail;
mod user;

use chrono::NaiveDateTime;
use komga_core::model::*;
use komga_core::tsid;
use komga_db::dao;
use komga_db::migrate::{Placeholders, migrate_main, migrate_tasks};
use komga_db::{Conn, Db, SqliteOptions};

/// Runs a test on an empty main database of each kind.
async fn on_all_databases(test: impl AsyncFn(&mut Conn)) {
    run(test, false).await
}

async fn on_all_tasks_databases(test: impl AsyncFn(&mut Conn)) {
    run(test, true).await
}

async fn run(test: impl AsyncFn(&mut Conn), tasks: bool) {
    let mut dbs = vec![(Db::sqlite(SqliteOptions::default()).await.unwrap(), None)];
    let urls = std::env::var("TEST_POSTGRES_URLS").unwrap_or_default();
    for url in urls.split(',').filter(|u| !u.is_empty()) {
        let schema = format!("test_{}", tsid::new_id().to_lowercase());
        let db = Db::postgres(url.parse().unwrap(), &schema, 1, 1).await.unwrap();
        dbs.push((db, Some(schema)));
    }
    for (db, schema) in dbs {
        println!("{:?}", db.dialect());
        if tasks {
            migrate_tasks(&db).await.unwrap();
        } else {
            migrate_main(&db, &Placeholders::default()).await.unwrap();
        }
        let mut c = db.write().await.unwrap();
        test(&mut c).await;
        if let Some(schema) = schema {
            c.execute_script(&format!("drop schema {schema} cascade"))
                .await
                .unwrap();
        }
        drop(c);
        db.close().await;
    }
}

fn date(s: &str) -> NaiveDateTime {
    s.parse().unwrap()
}

/// Dates set by the database only have seconds on SQLite.
fn assert_close(actual: NaiveDateTime, expected: NaiveDateTime) {
    let difference = (actual - expected).num_milliseconds().abs();
    assert!(difference < 3000, "{actual} is not close to {expected}");
}

fn ids(values: &[&str]) -> Vec<String> {
    values.iter().map(|v| v.to_string()).collect()
}

fn sorted<T: Ord>(values: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut values: Vec<T> = values.into_iter().collect();
    values.sort();
    values
}

fn make_book(name: &str, series: &Series) -> Book {
    Book {
        series_id: series.id.clone(),
        library_id: series.library_id.clone(),
        ..Book::new(
            name,
            format!("file:/library/{name}.cbz"),
            date("2020-01-01T12:30:15.789"),
        )
    }
}

fn make_series(name: &str, library: &Library) -> Series {
    Series {
        library_id: library.id.clone(),
        ..Series::new(name, format!("file:/library/{name}/"), date("2020-01-01T12:30:15.789"))
    }
}

/// Inserts a library and a series.
async fn setup(c: &mut Conn) -> (Library, Series) {
    let library = Library::new("Library", "file:/library/");
    dao::library::insert(c, &library).await.unwrap();
    let series = make_series("Series", &library);
    dao::series::insert(c, &series).await.unwrap();
    (library, series)
}

/// Inserts a library, a series, and books numbered from 1.
async fn setup_books<const N: usize>(c: &mut Conn) -> (Library, Series, [Book; N]) {
    let (library, series) = setup(c).await;
    let books = std::array::from_fn(|i| Book {
        number: i as i32 + 1,
        ..make_book(&format!("book{}", i + 1), &series)
    });
    dao::book::insert_all(c, &books).await.unwrap();
    (library, series, books)
}

async fn insert_metadata(c: &mut Conn, books: &[Book]) {
    for b in books {
        let metadata = BookMetadata {
            book_id: b.id.clone(),
            ..BookMetadata::new(&b.name, &b.number.to_string(), b.number as f32)
        };
        dao::book_metadata::insert(c, &metadata).await.unwrap();
    }
}
