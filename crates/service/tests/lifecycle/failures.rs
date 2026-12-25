//! What is left of the files of users when the disk is full, a directory is read-only, or the server is killed.
//!
//! `./dev` provides a disk of 2 MB in `TEST_SMALL_DISK`. The tests which need another user, or a process to kill, start
//! this program again.
use super::*;
use komga_core::Error;
use komga_service::book_converter::{convert_to_cbz, repair_extension};
use komga_service::book_importer::import_book;
use komga_service::book_lifecycle::{analyze_and_persist, hash_pages_and_persist, mark_read_progress_completed};
use komga_service::book_page_editor::remove_hashed_pages;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

const CHILD_DIRECTORY: &str = "TEST_CHILD_DIRECTORY";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Operation {
    Convert,
    RemovePages,
    Copy,
    Move,
    /// To the name of the old book.
    Replace,
}

const OPERATIONS: [Operation; 5] = [
    Operation::Convert,
    Operation::RemovePages,
    Operation::Copy,
    Operation::Move,
    Operation::Replace,
];

fn random_bytes(len: usize) -> Vec<u8> {
    let mut x = 1u32;
    let next = || {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        x as u8
    };
    std::iter::repeat_with(next).take(len).collect()
}

/// A comic with an entry which takes space.
fn write_big_cbz(path: &Path, pages: i32, extra: usize) {
    write_cbz(path, pages, &[]);
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    for i in 1..=pages {
        zip.add(&format!("{i:03}.png"), png(100 + i as u32, 150).as_slice())
            .unwrap();
    }
    zip.add("extra.bin", random_bytes(extra).as_slice()).unwrap();
    zip.finish().unwrap();
    set_date(path, next_date());
}

/// A library with an analyzed book which someone has read, and a file to import.
async fn prepare(s: &Services, operation: Operation, library: &Path, source: &Path, extra: usize) -> Book {
    let library = Library {
        convert_to_cbz: true,
        repair_extensions: true,
        hash_pages: true,
        ..insert_library(s, library).await
    };
    edit(s, async |c| dao::library::update(c, &library).await).await;
    let series = library.path().join("series");
    match operation {
        Operation::Convert => {
            write(
                &series.join("a.cbr"),
                std::fs::read(fixture("archives/rar5.rar")).unwrap(),
            );
        }
        _ => write_big_cbz(&series.join("a.cbz"), 4, extra),
    }
    write_big_cbz(&source.join("b.cbz"), 5, extra);
    write(&source.join("b.jpg"), random_bytes(5000));
    scan(s, &library).await;
    let book = all_books(s).await.remove(0);
    analyze_and_persist(s, &book).await.unwrap();
    hash_pages_and_persist(s, &book).await.unwrap();
    let user = insert_user(s, "user").await;
    mark_read_progress_completed(s, &book.id, &user).await.unwrap();
    book
}

async fn run(s: &Services, operation: Operation, book: &Book, source: &Path) -> komga_core::Result<()> {
    let import = async |mode, name| {
        let series = all_series(s).await.remove(0);
        let source = source.join("b.cbz");
        let imported = import_book(s, &source, &series, mode, name, Some(&book.id)).await;
        imported.map(drop)
    };
    match operation {
        Operation::Convert => convert_to_cbz(s, book).await,
        Operation::RemovePages => {
            let page = media_of(s, book).await.pages.remove(0);
            let pages = [BookPageNumbered { page, page_number: 1 }];
            remove_hashed_pages(s, book, &pages).await.map(drop)
        }
        Operation::Copy => import(CopyMode::Copy, None).await,
        Operation::Move => import(CopyMode::Move, None).await,
        Operation::Replace => import(CopyMode::Copy, Some("a")).await,
    }
}

/// Names and contents of the files in some directories.
fn contents(directories: &[&Path]) -> Vec<(String, Vec<u8>)> {
    let read = |directory: &Path| {
        let files = files_in(directory).into_iter();
        files
            .map(|name| (name.clone(), std::fs::read(directory.join(name)).unwrap()))
            .collect::<Vec<_>>()
    };
    directories.iter().flat_map(|d| read(d)).collect()
}

/// Free space from almost nothing to almost enough, so that each write is the one which fails.
#[tokio::test]
async fn a_full_disk_changes_nothing() {
    let Ok(disk) = std::env::var("TEST_SMALL_DISK") else {
        panic!("TEST_SMALL_DISK is needed, run this with ./dev");
    };
    let mut failures = 0;
    for operation in OPERATIONS {
        for free in [0, 1, 20, 60, 100, 200, 300, 400, 500] {
            let directory = tempfile::tempdir().unwrap();
            // the source is on another disk, so that moving is a copy
            let (library, source) = (Path::new(&disk).join("library"), directory.path().join("source"));
            let s = open(&databases()[0], directory.path()).await;
            let book = prepare(&s, operation, &library, &source, 200_000).await;
            let series = library.join("series");

            let filler = Path::new(&disk).join("filler");
            fill(&filler, free * 1024);
            let before = contents(&[&series, &source]);
            let result = run(&s, operation, &book, &source).await;
            match result {
                Ok(()) => {}
                Err(Error::Io(e)) => {
                    assert_eq!(e.kind(), std::io::ErrorKind::StorageFull, "{operation:?} {free}");
                    assert!(before == contents(&[&series, &source]), "{operation:?} {free}");
                    assert_eq!(all_books(&s).await, [book]);
                    assert!(history(&s).await.is_empty());
                    failures += 1;
                }
                other => panic!("{operation:?} {free}: {other:?}"),
            }
            s.shutdown().await;
            std::fs::remove_dir_all(&library).unwrap();
            std::fs::remove_file(&filler).unwrap();
        }
    }
    assert!(failures > 20, "{failures}");
}

/// Uses the whole disk, and gives back some of it.
fn fill(path: &Path, free: u64) {
    use std::io::Write;
    let mut file = File::create(path).unwrap();
    let mut written = 0;
    while let Ok(len) = file.write(&[0; 4096]) {
        written += len as u64;
    }
    file.set_len(written.saturating_sub(free)).unwrap();
}

/// Starts one of the tests below in another process, which is not root.
fn child(test: &str, directory: &Path, operation: Operation) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", &format!("failures::{test}"), "--ignored", "--nocapture"])
        .env(CHILD_DIRECTORY, directory)
        .env("TEST_CHILD_OPERATION", format!("{operation:?}"))
        .env("TEST_POSTGRES_URLS", "")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn child_operation() -> Option<(PathBuf, Operation)> {
    let directory = std::env::var_os(CHILD_DIRECTORY)?;
    let operation = std::env::var("TEST_CHILD_OPERATION").unwrap();
    let operation = OPERATIONS.into_iter().find(|o| format!("{o:?}") == operation);
    Some((directory.into(), operation.unwrap()))
}

fn set_mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, PermissionsExt::from_mode(mode)).unwrap();
}

#[test]
fn a_read_only_directory_changes_nothing() {
    for operation in OPERATIONS {
        let directory = tempfile::tempdir().unwrap();
        set_mode(directory.path(), 0o777);
        let mut command = child("read_only_child", directory.path(), operation);
        let output = command.uid(65534).gid(65534).output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && text.contains("1 passed"),
            "{operation:?}: {text}"
        );
    }
}

#[tokio::test]
#[ignore = "started by a_read_only_directory_changes_nothing"]
async fn read_only_child() {
    let Some((directory, operation)) = child_operation() else {
        return;
    };
    let (library, source) = (directory.join("library"), directory.join("source"));
    let s = open(&databases()[0], &directory).await;
    let book = prepare(&s, operation, &library, &source, 1000).await;
    let series = library.join("series");
    let mut read_only = vec![&series];
    if operation == Operation::Move {
        // the file could be copied, but not deleted
        read_only.push(&source);
    }
    for path in read_only {
        set_mode(path, 0o555);
        assert!(std::fs::write(path.join("x"), "").is_err());
        let before = contents(&[&series, &source]);
        let error = run(&s, operation, &book, &source).await.unwrap_err();
        assert!(
            matches!(&error, Error::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied),
            "{error:?}"
        );
        assert!(before == contents(&[&series, &source]));
        assert_eq!(all_books(&s).await, std::slice::from_ref(&book));
        assert!(history(&s).await.is_empty());
        set_mode(path, 0o755);
    }
    if operation == Operation::Convert {
        // the file which has another name is renamed itself
        set_mode(&series, 0o555);
        let mut media = media_of(&s, &book).await;
        media.media_type = Some("application/pdf".to_owned());
        edit(&s, async |c| dao::media::update(c, &media).await).await;
        repair_extension(&s, &book).await.unwrap_err();
        assert_eq!(files_in(&series), ["a.cbr"]);
        assert_eq!(all_books(&s).await, [book]);
        set_mode(&series, 0o755);
    }
    s.shutdown().await;
}

/// A database in a file, unlike the other tests.
fn file_database(directory: &Path) -> Settings {
    let file = |name: &str| directory.join(name).to_str().unwrap().to_owned();
    vec![
        ("komga.database.file", file("main.sqlite")),
        ("komga.tasks-db.file", file("tasks.sqlite")),
    ]
}

/// Kills the process at many moments. After that the task runs again and the library is scanned, like when the server
/// starts: there must be exactly one complete book, or two when it was killed between the last steps, and nothing else.
#[tokio::test]
async fn nothing_is_lost_when_the_server_is_killed() {
    let mut interrupted = 0;
    for operation in OPERATIONS {
        let directory = tempfile::tempdir().unwrap();
        for attempt in 0..25 {
            let directory = directory.path().join(attempt.to_string());
            let (library, source) = (directory.join("library"), directory.join("source"));
            let settings = file_database(&directory);
            std::fs::create_dir_all(directory.join("config")).unwrap();
            let s = open(&settings, &directory).await;
            let book = prepare(&s, operation, &library, &source, 400_000).await;
            s.shutdown().await;
            let old = contents(&[&library.join("series")]);
            let new = contents(&[&source]);

            let mut process = child("killed_child", &directory, operation).spawn().unwrap();
            while !directory.join("started").exists() {
                assert!(process.try_wait().unwrap().is_none());
                std::thread::sleep(Duration::from_micros(100));
            }
            std::thread::sleep(Duration::from_micros(attempt * attempt * 250));
            process.kill().unwrap();
            process.wait().unwrap();

            let context = format!("{operation:?} {attempt}");
            if !directory.join("finished").exists() {
                interrupted += 1;
            }
            let after_kill = contents(&[&library.join("series"), &source]);
            let visible: Vec<_> = after_kill.iter().filter(|(name, _)| !name.starts_with('.')).collect();
            // each visible book is complete
            for (name, _) in visible.iter().filter(|(name, _)| name.ends_with(".cbz")) {
                let at = [library.join("series"), source.clone()].map(|d| d.join(name));
                for path in at.iter().filter(|p| p.exists()) {
                    let zip = komga_media::zip_file::ZipFile::open(path).unwrap();
                    assert!(zip.entries.iter().all(|e| zip.read_verified(e).is_ok()), "{context}");
                }
            }
            let has = |content: &Vec<u8>| after_kill.iter().any(|(_, c)| c == content);
            match operation {
                // the file to import is always somewhere
                Operation::Copy | Operation::Move | Operation::Replace => {
                    assert!(new.iter().all(|(_, content)| has(content)), "{context}");
                }
                // the old book, or the one which was made from it
                _ => assert!(
                    has(&old[0].1) || visible.iter().any(|(name, _)| name == "a.cbz"),
                    "{context}"
                ),
            }

            let s = open(&settings, &directory).await;
            // Imports run again even if the old book is gone. All can be refused.
            let current = all_books(&s).await.into_iter().find(|b| b.id == book.id);
            _ = run(&s, operation, &current.unwrap_or(book), &source).await;
            let library_ = dao::library::find_all(&mut conn(&s).await).await.unwrap().remove(0);
            scan(&s, &library_).await;
            let files = files_in(&library.join("series"));
            assert!(files.iter().all(|f| !f.starts_with('.')), "{context}: {files:?}");
            assert!(files_in(&source).iter().all(|f| !f.starts_with('.')), "{context}");
            let books = all_books(&s).await;
            let (books, _): (Vec<_>, Vec<_>) = books.into_iter().partition(|b| b.deleted_date.is_none());
            let count = files.iter().filter(|f| !f.ends_with("jpg")).count();
            assert_eq!(books.len(), count, "{context}: {files:?}");
            assert!((1..=2).contains(&count), "{context}: {files:?}");
            let mut with_progress = 0;
            for book in &books {
                analyze_and_persist(&s, book).await.unwrap();
                assert_eq!(media_of(&s, book).await.status, MediaStatus::Ready, "{context}");
                let progress = dao::read_progress::find_all_by_book_id(&mut conn(&s).await, &book.id).await;
                with_progress += progress.unwrap().len();
            }
            assert_eq!(with_progress, 1, "{context}: {files:?}");
            s.shutdown().await;
            std::fs::remove_dir_all(&directory).unwrap();
        }
    }
    println!("{interrupted} of 125 were interrupted");
    assert!(interrupted > 25, "{interrupted}");
}

#[tokio::test]
#[ignore = "started by nothing_is_lost_when_the_server_is_killed"]
async fn killed_child() {
    let Some((directory, operation)) = child_operation() else {
        return;
    };
    let s = open(&file_database(&directory), &directory).await;
    let book = all_books(&s).await.remove(0);
    std::fs::write(directory.join("started"), "").unwrap();
    run(&s, operation, &book, &directory.join("source")).await.unwrap();
    std::fs::write(directory.join("finished"), "").unwrap();
    std::thread::sleep(Duration::from_secs(60));
}
