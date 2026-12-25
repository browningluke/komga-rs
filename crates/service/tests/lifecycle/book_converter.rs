//! `BookConverter`, which the original doesn't test.
use super::*;
use komga_core::Error;
use komga_core::task::DEFAULT_PRIORITY;
use komga_media::zip_file::ZipFile;
use komga_service::book_converter::{convert_to_cbz, repair_extension};
use komga_service::book_lifecycle::{analyze_and_persist, mark_read_progress_completed};
use std::io::ErrorKind;

/// A library which allows both, with an analyzed book.
async fn library_with(s: &Services, dir: &Path, name: &str, content: &[u8]) -> (Library, Book) {
    let library = Library {
        convert_to_cbz: true,
        repair_extensions: true,
        oneshots_directory: Some("oneshots".to_owned()),
        ..insert_library(s, &dir.join("library")).await
    };
    edit(s, async |c| dao::library::update(c, &library).await).await;
    write(&dir.join("library").join(name), content);
    scan(s, &library).await;
    let book = all_books(s).await.remove(0);
    analyze_and_persist(s, &book).await.unwrap();
    (library, book)
}

fn rar(name: &str) -> Vec<u8> {
    std::fs::read(fixture("archives").join(name)).unwrap()
}

fn io_kind(result: komga_core::Result<()>) -> ErrorKind {
    match result {
        Err(Error::Io(e)) => e.kind(),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn rar_archives_are_converted() {
    for archive in ["rar4.rar", "rar4-solid.rar", "rar5.rar", "rar5-solid.rar"] {
        on_all_databases(async |s, dir| {
            let (library, book) = library_with(&s, dir, "series/a.b.cbr", &rar(archive)).await;
            let user = insert_user(&s, "user").await;
            mark_read_progress_completed(&s, &book.id, &user).await.unwrap();
            let mut before = media_of(&s, &book).await;
            assert!(!before.pages.is_empty());
            before.pages[0].file_hash = "hash".to_owned();
            edit(&s, async |c| dao::media::update(c, &before).await).await;

            let mut events = s.events.subscribe();
            convert_to_cbz(&s, &book).await.unwrap();
            let directory = dir.join("library/series");
            assert_eq!(files_in(&directory), ["a.b.cbz"]);
            assert_eq!(kinds(&received(&mut events)), ["BookUpdated"]);
            assert_eq!(history(&s).await, ["BookFileDeleted", "BookConverted"]);

            let converted = all_books(&s).await.remove(0);
            assert_eq!((&converted.id, converted.name.as_str()), (&book.id, "a.b"));
            assert_eq!(converted.path(), directory.join("a.b.cbz"));
            let after = media_of(&s, &book).await;
            assert_eq!(after.media_type.as_deref(), Some("application/zip"));
            assert_eq!(after.pages, before.pages);
            assert_eq!(after.files, before.files);
            let zip = ZipFile::open(&converted.path()).unwrap();
            let names: Vec<_> = zip.entries.iter().map(|e| e.name.clone()).collect();
            let pages = before.pages.iter().map(|p| p.file_name.clone());
            let expected: Vec<_> = pages.chain(before.files.iter().map(|f| f.file_name.clone())).collect();
            assert_eq!(names, expected);

            // it is the same book for the next scan
            scan(&s, &library).await;
            let books = all_books(&s).await;
            assert_eq!((books.len(), &books[0].id, books[0].number), (1, &book.id, 1));
            let progress = dao::read_progress::find_all_by_book_id(&mut conn(&s).await, &book.id).await;
            assert_eq!(progress.unwrap().len(), 1);
        })
        .await;
    }
}

#[tokio::test]
async fn nothing_changes_when_a_book_can_not_be_converted() {
    on_all_databases(async |s, dir| {
        let (mut library, book) = library_with(&s, dir, "series/a.cbr", &rar("rar5.rar")).await;
        let directory = dir.join("library/series");
        let ready = media_of(&s, &book).await;
        let set_media = async |media: Media| edit(&s, async |c| dao::media::update(c, &media).await).await;

        write(&directory.join("a.cbz"), "another book");
        set_date(&book.path(), next_date());
        // changed since the scan
        convert_to_cbz(&s, &book).await.unwrap();
        scan(&s, &library).await;
        let book = Book {
            ..all_books(&s).await.into_iter().find(|b| b.id == book.id).unwrap()
        };
        set_media(ready.clone()).await;
        assert_eq!(io_kind(convert_to_cbz(&s, &book).await), ErrorKind::AlreadyExists);
        std::fs::remove_file(directory.join("a.cbz")).unwrap();

        for media in [
            Media {
                status: MediaStatus::Outdated,
                ..ready.clone()
            },
            Media {
                media_type: Some("application/zip".to_owned()),
                ..ready.clone()
            },
        ] {
            set_media(media).await;
            assert!(matches!(
                convert_to_cbz(&s, &book).await,
                Err(Error::MediaNotReady | Error::MediaUnsupported { .. })
            ));
        }
        library.convert_to_cbz = false;
        edit(&s, async |c| dao::library::update(c, &library).await).await;
        set_media(ready.clone()).await;
        convert_to_cbz(&s, &book).await.unwrap();
        library.convert_to_cbz = true;
        edit(&s, async |c| dao::library::update(c, &library).await).await;

        // a file that the analysis did not find would be lost
        let mut incomplete = ready.clone();
        incomplete.pages.pop();
        incomplete.page_count -= 1;
        set_media(incomplete).await;
        assert!(matches!(convert_to_cbz(&s, &book).await, Err(Error::BookConversion(_))));
        assert_eq!(files_in(&directory), ["a.cbr"]);
        assert_eq!(std::fs::read(book.path()).unwrap(), rar("rar5.rar"));
        // not tried again
        set_media(ready).await;
        convert_to_cbz(&s, &book).await.unwrap();
        assert_eq!(files_in(&directory), ["a.cbr"]);
        assert!(history(&s).await.is_empty());
    })
    .await;
}

#[tokio::test]
async fn damaged_archives_are_not_converted() {
    on_all_databases(async |s, dir| {
        let (library, book) = library_with(&s, dir, "series/a.cbr", &rar("rar5.rar")).await;
        let media = media_of(&s, &book).await;
        let mut content = rar("rar5.rar");
        // in the data of the first file
        let middle = content.len() / 2;
        content[middle..middle + 16].iter_mut().for_each(|b| *b ^= 0x55);
        write(&book.path(), &content);
        scan(&s, &library).await;
        // as if the damage was not noticed
        edit(&s, async |c| dao::media::update(c, &media).await).await;
        let book = all_books(&s).await.remove(0);
        convert_to_cbz(&s, &book).await.unwrap_err();
        assert_eq!(files_in(&dir.join("library/series")), ["a.cbr"]);
        assert_eq!(std::fs::read(book.path()).unwrap(), content);
        assert_eq!(all_books(&s).await, [book]);
    })
    .await;
}

/// The original loses the read progress of these with the next scan.
#[tokio::test]
async fn oneshots_are_still_found_after_a_change_of_name() {
    for name in ["oneshots/a.cbr", "oneshots/a.zip"] {
        on_all_databases(async |s, dir| {
            let content = if name.ends_with("cbr") {
                rar("rar4.rar")
            } else {
                rar("zip.zip")
            };
            let (library, book) = library_with(&s, dir, name, &content).await;
            let series = all_series(&s).await.remove(0);
            let user = insert_user(&s, "user").await;
            mark_read_progress_completed(&s, &book.id, &user).await.unwrap();
            assert!(book.oneshot);
            if name.ends_with("cbr") {
                convert_to_cbz(&s, &book).await.unwrap();
            } else {
                repair_extension(&s, &book).await.unwrap();
            }
            scan(&s, &library).await;
            let (all, books) = (all_series(&s).await, all_books(&s).await);
            assert_eq!((all.len(), books.len()), (1, 1));
            assert_eq!((&all[0].id, &books[0].id), (&series.id, &book.id));
            assert!(books[0].oneshot && books[0].deleted_date.is_none());
            assert_eq!(files_in(&dir.join("library/oneshots")), ["a.cbz"]);
        })
        .await;
    }
}

#[tokio::test]
async fn extensions_are_repaired() {
    on_all_databases(async |s, dir| {
        let (library, book) = library_with(&s, dir, "series/a.cbz", &rar("rar4.rar")).await;
        let directory = dir.join("library/series");
        write(&directory.join("a.cbr"), "another book");
        assert_eq!(io_kind(repair_extension(&s, &book).await), ErrorKind::AlreadyExists);
        assert_eq!(files_in(&directory), ["a.cbr", "a.cbz"]);
        std::fs::remove_file(directory.join("a.cbr")).unwrap();

        repair_extension(&s, &book).await.unwrap();
        assert_eq!(files_in(&directory), ["a.cbr"]);
        assert_eq!(std::fs::read(directory.join("a.cbr")).unwrap(), rar("rar4.rar"));
        let repaired = all_books(&s).await.remove(0);
        assert_eq!((&repaired.id, repaired.path()), (&book.id, directory.join("a.cbr")));
        assert_eq!(media_of(&s, &book).await.status, MediaStatus::Ready);
        // like in the original, there is nothing in the history
        assert!(history(&s).await.is_empty());
        assert_eq!(io_kind(repair_extension(&s, &book).await), ErrorKind::NotFound);
        // the same extension: an error the first time, then nothing
        assert_eq!(io_kind(repair_extension(&s, &repaired).await), ErrorKind::AlreadyExists);
        repair_extension(&s, &repaired).await.unwrap();
        scan(&s, &library).await;
        assert_eq!(all_books(&s).await.len(), 1);
    })
    .await;
}

/// From the scan to the conversion, with the queue.
#[tokio::test]
async fn tasks_convert_and_repair() {
    on_all_databases(async |s, dir| {
        let library = Library {
            convert_to_cbz: true,
            repair_extensions: true,
            ..insert_library(&s, &dir.join("library")).await
        };
        edit(&s, async |c| dao::library::update(c, &library).await).await;
        write(&dir.join("library/series/a.cbz"), rar("rar4.rar"));
        write(&dir.join("library/series/b.cbr"), rar("rar5.rar"));
        write(&dir.join("library/series/c.cbr"), rar("zip.zip"));
        s.start().await.unwrap();
        for _ in 0..3 {
            s.task_emitter
                .scan_library(&library.id, false, DEFAULT_PRIORITY)
                .await
                .unwrap();
            super::tasks::wait_for_tasks(&s).await;
        }
        assert_eq!(files_in(&dir.join("library/series")), ["a.cbz", "b.cbz", "c.cbz"]);
        let books = all_books(&s).await;
        assert_eq!(partition_books(&books), (vec!["a", "b", "c"], vec![]));
        for book in &books {
            assert_eq!(media_of(&s, book).await.media_type.as_deref(), Some("application/zip"));
        }
        let metrics = s.task_metrics.get();
        // Like in the original, the first scan tries to convert `a.cbz` before its extension is repaired. It would
        // replace itself, so that is refused.
        let failed: Vec<_> = metrics.iter().filter(|(_, m)| m.failures > 0).collect();
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert_eq!(metrics["ConvertBook"].failures, 1);
    })
    .await;
}

/// The file at the address of a deleted book can belong to another one.
#[tokio::test]
async fn books_in_the_trash_are_not_changed() {
    on_all_databases(async |s, dir| {
        for name in ["series/a.cbr", "series/a.cbz"] {
            let dir = dir.join(name);
            let mut library = insert_library(&s, &dir.join("library")).await;
            library.convert_to_cbz = true;
            library.repair_extensions = true;
            library.name = name.to_owned();
            edit(&s, async |c| dao::library::update(c, &library).await).await;
            let path = write(&dir.join("library").join(name), rar("rar5.rar"));
            scan(&s, &library).await;
            let mut book = book_named(&s, "a").await;
            analyze_and_persist(&s, &book).await.unwrap();
            book.deleted_date = Some(local_now());
            edit(&s, async |c| dao::book::update(c, &book).await).await;

            convert_to_cbz(&s, &book).await.unwrap();
            repair_extension(&s, &book).await.unwrap();
            assert!(path.exists());
            assert_eq!(files_in(path.parent().unwrap()).len(), 1);
        }
        assert_eq!(partition_books(&all_books(&s).await), (vec![], vec!["a", "a"]));
    })
    .await;
}
