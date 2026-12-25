//! Ports the tests of `domain/service`, `application`, and `infrastructure/search` which need a database.
//!
//! The original replaces the scanner, the analyzer, and the hasher by mocks. Here they are the real ones, with real
//! files. Each test runs on SQLite, and on the servers of `TEST_POSTGRES_URLS`.

mod book_converter;
mod book_importer;
mod book_lifecycle;
mod book_page_editor;

mod failures;
mod kepub_converter;
mod library_content_lifecycle;
mod library_lifecycle;
mod metadata_lifecycle;
mod metrics_publisher_controller;
mod page_hash_lifecycle;
mod read_list_matcher;
mod search_index_lifecycle;
mod series_lifecycle;
mod sets_lifecycle;
mod sync_point_lifecycle;
mod tasks;
mod transient_book_lifecycle;

use komga_core::config::Config;
use komga_core::event::DomainEvent;
use komga_core::model::*;
use komga_core::task::{Task, TaskKind};
use komga_core::tsid;
use komga_core::url::path_to_url;
use komga_db::{Conn, dao};
use komga_media::zip_file::ZipWriter;
use komga_service::library_content_lifecycle::scan_root_folder;
use komga_service::services::Services;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};
use tokio::sync::mpsc::UnboundedReceiver;

/// Runs a test with services which are not started, and an empty directory, for each kind of database.
async fn on_all_databases(test: impl AsyncFn(Services, &Path)) {
    for settings in databases() {
        println!("{settings:?}");
        let directory = tempfile::tempdir().unwrap();
        let s = open(&settings, directory.path()).await;
        let files = directory.path().join("files");
        std::fs::create_dir(&files).unwrap();
        test(s.clone(), &files).await;
        drop_schemas(&s, &settings).await;
        s.shutdown().await;
    }
}

type Settings = Vec<(&'static str, String)>;

fn databases() -> Vec<Settings> {
    // a single connection, to find those which are kept for too long
    let mut databases = vec![vec![("komga.database.file", ":memory:".to_owned())]];
    let urls = std::env::var("TEST_POSTGRES_URLS").unwrap_or_default();
    for url in urls.split(',').filter(|u| !u.is_empty()) {
        let host = url.rsplit_once('@').unwrap().1;
        databases.push(vec![
            ("komga.postgresql.url", format!("jdbc:postgresql://{host}")),
            ("komga.postgresql.username", "komga".to_owned()),
            ("komga.postgresql.password", "komga".to_owned()),
            (
                "komga.postgresql.schema",
                format!("test_{}", tsid::new_id().to_lowercase()),
            ),
        ]);
    }
    databases
}

async fn open(settings: &Settings, directory: &Path) -> Services {
    let config_dir = directory.join("config").to_str().unwrap().to_owned();
    let settings = settings.iter().cloned().chain([("komga.config-dir", config_dir)]);
    let settings = settings.map(|(name, value)| (name.to_owned(), value));
    Services::open(Config::load_from(&[], settings, directory).unwrap())
        .await
        .unwrap()
}

async fn drop_schemas(s: &Services, settings: &Settings) {
    if let Some((_, schema)) = settings.iter().find(|(name, _)| *name == "komga.postgresql.schema") {
        let mut c = s.databases.main.write().await.unwrap();
        for suffix in ["", "_tasks", "_sessions_rs"] {
            c.execute_script(&format!("drop schema {schema}{suffix} cascade"))
                .await
                .unwrap();
        }
    }
}

/// Dates of files, which are all different. They are in the future because the creation date is used when it's later.
fn next_date() -> SystemTime {
    static MINUTES: AtomicU64 = AtomicU64::new(0);
    let minutes = 40_000_000 + MINUTES.fetch_add(1, Ordering::Relaxed);
    SystemTime::UNIX_EPOCH + Duration::from_secs(minutes * 60)
}

fn set_date(path: &Path, date: SystemTime) {
    File::open(path).unwrap().set_modified(date).unwrap();
}

/// Writes a file, which gets a new date like its directory.
fn write(path: &Path, content: impl AsRef<[u8]>) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
    set_date(path, next_date());
    set_date(path.parent().unwrap(), next_date());
    path.to_owned()
}

fn rename(from: &Path, to: &Path) {
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::rename(from, to).unwrap();
}

/// A comic with images of different sizes, and other files.
fn write_cbz(path: &Path, pages: i32, files: &[(&str, &str)]) -> PathBuf {
    write(path, "");
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    for i in 1..=pages {
        zip.add(&format!("{i:03}.png"), png(100 + i as u32, 150).as_slice())
            .unwrap();
    }
    for (name, content) in files {
        zip.add(name, content.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    set_date(path, next_date());
    path.to_owned()
}

/// A gray image, without compression.
fn png(width: u32, height: u32) -> Vec<u8> {
    use komga_media::image::ImageType;
    let mut pgm = format!("P5 {width} {height} 255\n").into_bytes();
    pgm.extend((0..width * height).map(|i| (i % 251) as u8));
    komga_media::image::converter::convert_image(&pgm, ImageType::Png).unwrap()
}

fn sorted<T: Ord>(values: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut values: Vec<T> = values.into_iter().collect();
    values.sort();
    values
}

async fn conn(s: &Services) -> Conn {
    s.read().await.unwrap()
}

/// Changes something in a transaction.
async fn edit<T>(s: &Services, change: impl AsyncFnOnce(&mut Conn) -> komga_db::Result<T>) -> T {
    let mut c = s.begin().await.unwrap();
    let result = change(&mut c).await.unwrap();
    c.commit().await.unwrap();
    result
}

async fn insert_library(s: &Services, root: &Path) -> Library {
    std::fs::create_dir_all(root).unwrap();
    let name = root.file_name().unwrap().to_str().unwrap();
    let library = Library::new(name, path_to_url(root, true));
    edit(s, async |c| dao::library::insert(c, &library).await).await;
    library
}

async fn insert_user(s: &Services, name: &str) -> KomgaUser {
    let user = KomgaUser::new(format!("{name}@example.org"), "");
    edit(s, async |c| dao::komga_user::insert(c, &user).await).await;
    user
}

fn make_series(name: &str, library: &Library) -> Series {
    Series {
        library_id: library.id.clone(),
        ..Series::new(name, format!("file:/{}/", name.replace(' ', "_")), local_now())
    }
}

fn make_book(name: &str, library: &Library) -> Book {
    Book {
        library_id: library.id.clone(),
        ..Book::new(name, format!("file:/{}", name.replace(' ', "_")), local_now())
    }
}

/// Without files.
async fn add_series(s: &Services, library: &Library, name: &str, books: &[&str]) -> (Series, Vec<Book>) {
    use komga_service::series_lifecycle;
    let series = series_lifecycle::create_series(s, &make_series(name, library))
        .await
        .unwrap();
    let books = books.iter().map(|b| make_book(b, library)).collect();
    series_lifecycle::add_books(s, &series, books).await.unwrap();
    series_lifecycle::sort_books(s, &series).await.unwrap();
    let mut books = books_of(s, &series).await;
    books.sort_by_key(|b| b.number);
    (series, books)
}

async fn scan(s: &Services, library: &Library) {
    let library = dao::library::find_by_id(&mut conn(s).await, &library.id).await.unwrap();
    scan_root_folder(s, &library, false).await.unwrap();
}

async fn all_series(s: &Services) -> Vec<Series> {
    let mut series = dao::series::find_all(&mut conn(s).await).await.unwrap();
    series.sort_by(|a, b| a.name.cmp(&b.name));
    series
}

/// Sorted by number, then name.
async fn all_books(s: &Services) -> Vec<Book> {
    let mut books = dao::book::find_all(&mut conn(s).await).await.unwrap();
    books.sort_by(|a, b| (a.number, &a.name).cmp(&(b.number, &b.name)));
    books
}

async fn books_of(s: &Services, series: &Series) -> Vec<Book> {
    dao::book::find_all_by_series_id(&mut conn(s).await, &series.id)
        .await
        .unwrap()
}

async fn book_named(s: &Services, name: &str) -> Book {
    let mut books = all_books(s).await;
    books.retain(|b| b.name == name && b.deleted_date.is_none());
    assert_eq!(books.len(), 1, "{name}");
    books.remove(0)
}

async fn media_of(s: &Services, book: &Book) -> Media {
    dao::media::find_by_id(&mut conn(s).await, &book.id).await.unwrap()
}

/// Names of those which are not deleted, and of the deleted ones.
fn partition_books(books: &[Book]) -> (Vec<&str>, Vec<&str>) {
    let names = |deleted: bool| {
        let books = books.iter().filter(move |b| b.deleted_date.is_some() == deleted);
        sorted(books.map(|b| b.name.as_str()))
    };
    (names(false), names(true))
}

fn partition_series(series: &[Series]) -> (Vec<&str>, Vec<&str>) {
    let names = |deleted: bool| {
        let series = series.iter().filter(move |s| s.deleted_date.is_some() == deleted);
        sorted(series.map(|s| s.name.as_str()))
    };
    (names(false), names(true))
}

async fn tasks(s: &Services) -> Vec<Task> {
    let mut c = s.databases.tasks.read().await.unwrap();
    dao::tasks::find_all(&mut c).await.unwrap()
}

async fn clear_tasks(s: &Services) {
    let mut c = s.databases.tasks.write().await.unwrap();
    dao::tasks::delete_all(&mut c).await.unwrap();
}

/// Books whose title has to be read again, and nothing else.
async fn title_refreshes(s: &Services) -> Vec<String> {
    let of_title = |t: Task| match t.kind {
        TaskKind::RefreshBookMetadata { book_id, capabilities }
            if capabilities == [BookMetadataPatchCapability::Title] =>
        {
            Some(book_id)
        }
        _ => None,
    };
    tasks(s).await.into_iter().filter_map(of_title).collect()
}

fn uploaded_thumbnail(owner_id: &str) -> Thumbnail {
    let dimension = Dimension { width: 1, height: 1 };
    Thumbnail {
        thumbnail: Some(vec![0; 10]),
        file_size: 10,
        ..Thumbnail::new(owner_id, ThumbnailType::UserUploaded, "image/jpeg", dimension)
    }
}

fn received(events: &mut UnboundedReceiver<Arc<DomainEvent>>) -> Vec<Arc<DomainEvent>> {
    std::iter::from_fn(|| events.try_recv().ok()).collect()
}

/// The variants of the events.
fn kinds(events: &[Arc<DomainEvent>]) -> Vec<String> {
    let kind = |e: &Arc<DomainEvent>| {
        let text = format!("{e:?}");
        let end = text.find(|c: char| !c.is_alphanumeric()).unwrap_or(text.len());
        text[..end].to_owned()
    };
    events.iter().map(kind).collect()
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

/// Names in a directory, also the hidden ones.
fn files_in(directory: &Path) -> Vec<String> {
    let names = std::fs::read_dir(directory).unwrap();
    sorted(names.map(|e| e.unwrap().file_name().into_string().unwrap()))
}

/// Types of the events in the history, in their order.
async fn history(s: &Services) -> Vec<String> {
    use komga_core::page::Pageable;
    let mut c = conn(s).await;
    let page = dao::historical_event::find_all(&mut c, &Pageable::unpaged()).await;
    let mut events = page.unwrap().content;
    events.sort_by_key(|e| e.timestamp);
    events.into_iter().map(|e| e.kind).collect()
}
