//! Ports the tests of the Kotlin DAOs. Each test runs on SQLite, and on the servers of `TEST_POSTGRES_URLS`.
mod book;
mod book_dto;
mod book_search;
mod kobo_dto;
mod library;
mod media;
mod metadata;
mod misc;
mod page_hash;
mod parity;
mod read_list;
mod read_progress;
mod referential;
mod series;
mod series_collection;
mod series_dto;
mod series_search;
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

/// Inserts a series with its metadata, like when it is found by a scan.
async fn create_series(c: &mut Conn, series: Series) -> Series {
    dao::series::insert(c, &series).await.unwrap();
    let metadata = SeriesMetadata {
        series_id: series.id.clone(),
        ..SeriesMetadata::new(&series.name)
    };
    dao::series_metadata::insert(c, &metadata).await.unwrap();
    let now = now();
    let aggregation = BookMetadataAggregation {
        series_id: series.id.clone(),
        authors: vec![],
        notable_entities: vec![],
        tags: Default::default(),
        release_date: None,
        summary: String::new(),
        summary_number: String::new(),
        created_date: now,
        last_modified_date: now,
    };
    dao::book_metadata_aggregation::insert(c, &aggregation).await.unwrap();
    series
}

/// Inserts books with their metadata and media, and updates the number of books of the series.
async fn add_books(c: &mut Conn, series: &Series, books: &[Book]) {
    dao::book::insert_all(c, books).await.unwrap();
    insert_metadata(c, books).await;
    for b in books {
        let media = Media {
            book_id: b.id.clone(),
            ..Media::default()
        };
        dao::media::insert(c, &media).await.unwrap();
    }
    let ids = dao::book::find_all_ids_by_series_id(c, &series.id).await.unwrap();
    let series = Series {
        book_count: ids.len() as i32,
        ..series.clone()
    };
    dao::series::update(c, &series, false).await.unwrap();
}

async fn add_book(c: &mut Conn, series: &Series, name: &str) -> Book {
    let book = make_book(name, series);
    add_books(c, series, std::slice::from_ref(&book)).await;
    book
}

async fn update_book_metadata(c: &mut Conn, book: &Book, change: impl FnOnce(&mut BookMetadata)) {
    let mut metadata = dao::book_metadata::find_by_id(c, &book.id).await.unwrap();
    change(&mut metadata);
    dao::book_metadata::update(c, &metadata.normalize()).await.unwrap();
}

async fn update_series_metadata(c: &mut Conn, series: &Series, change: impl FnOnce(&mut SeriesMetadata)) {
    let mut metadata = dao::series_metadata::find_by_id(c, &series.id).await.unwrap();
    change(&mut metadata);
    dao::series_metadata::update(c, &metadata.normalize()).await.unwrap();
}

/// Copies the metadata of a book to the aggregation of its series.
async fn aggregate_metadata(c: &mut Conn, book: &Book) {
    let m = dao::book_metadata::find_by_id(c, &book.id).await.unwrap();
    let mut a = dao::book_metadata_aggregation::find_by_id(c, &book.series_id)
        .await
        .unwrap();
    a.authors = m.authors;
    a.notable_entities = m.notable_entities;
    a.tags = m.tags;
    a.release_date = m.release_date;
    dao::book_metadata_aggregation::update(c, &a).await.unwrap();
}

async fn read(c: &mut Conn, book: &Book, user: &KomgaUser, completed: bool) {
    let progress = ReadProgress::new(&book.id, &user.id, 5, completed);
    dao::read_progress::save(c, &progress).await.unwrap();
}

async fn create_user(c: &mut Conn, user: KomgaUser) -> KomgaUser {
    dao::komga_user::insert(c, &user).await.unwrap();
    user
}

async fn create_library(c: &mut Conn, name: &str) -> Library {
    let library = Library::new(name, format!("file:/{name}/"));
    dao::library::insert(c, &library).await.unwrap();
    library
}

fn tags(values: &[&str]) -> indexmap::IndexSet<String> {
    values.iter().map(|v| v.to_string()).collect()
}

fn days_ago(days: i64) -> chrono::NaiveDate {
    now().date() - chrono::TimeDelta::days(days)
}
