//! Ports `BookImporterTest.kt`, and tests what must happen when something fails.
use super::*;
use komga_core::Error;
use komga_core::search::SearchContext;
use komga_service::book_importer::import_book;
use komga_service::{book_lifecycle, read_list_lifecycle, series_lifecycle};
use std::os::unix::fs::{MetadataExt, symlink};

/// A library with a series, whose books have files.
struct Fixture {
    library: Library,
    series: Series,
    source: PathBuf,
    destination: PathBuf,
}

impl Fixture {
    async fn new(s: &Services, dir: &Path, books: &[&str]) -> Self {
        let library = insert_library(s, &dir.join("library")).await;
        let destination = dir.join("library/series");
        std::fs::create_dir_all(&destination).unwrap();
        std::fs::create_dir_all(dir.join("source")).unwrap();
        for book in books {
            write(&destination.join(format!("{book}.cbz")), format!("content of {book}"));
        }
        if books.is_empty() {
            let series = Series {
                library_id: library.id.clone(),
                ..Series::new("series", path_to_url(&destination, true), local_now())
            };
            series_lifecycle::create_series(s, &series).await.unwrap();
        } else {
            scan(s, &library).await;
        }
        clear_tasks(s).await;
        Fixture {
            library,
            series: all_series(s).await.remove(0),
            source: dir.join("source"),
            destination,
        }
    }

    async fn import(
        &self,
        s: &Services,
        source: &str,
        mode: CopyMode,
        name: Option<&str>,
        upgrade: Option<&Book>,
    ) -> komga_core::Result<Book> {
        let upgrade = upgrade.map(|b| b.id.as_str());
        import_book(s, &self.source.join(source), &self.series, mode, name, upgrade).await
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.destination.join(name)).unwrap()
    }
}

fn is_already_exists(e: &Error) -> bool {
    e.code() == "ERR_1021"
}

#[tokio::test]
async fn refused_imports_change_nothing() {
    on_all_databases(async |s, dir| {
        let f = Fixture::new(&s, dir, &["1", "2"]).await;
        let other = add_series(&s, &f.library, "other", &["x"]).await.1.remove(0);
        write(&f.source.join("1.cbz"), "new");
        write(&f.source.join("1.jpg"), "new");
        write(&f.source.join("directory/x.cbz"), "");
        symlink(&f.destination, f.source.join("link")).unwrap();
        let oneshot = Series {
            oneshot: true,
            ..f.series.clone()
        };
        let before = (files_in(&f.source), files_in(&f.destination), all_books(&s).await);

        let mut events = s.events.subscribe();
        for mode in [CopyMode::Move, CopyMode::Copy, CopyMode::Hardlink] {
            let missing = f.import(&s, "nope.cbz", mode, None, None).await.unwrap_err();
            assert_eq!(missing.code(), "ERR_1018");
            assert_eq!(
                f.import(&s, "directory", mode, None, None).await.unwrap_err().code(),
                ""
            );
            assert!(is_already_exists(
                &f.import(&s, "1.cbz", mode, None, None).await.unwrap_err()
            ));
            let named = f.import(&s, "1.cbz", mode, Some("2"), None).await;
            assert!(is_already_exists(&named.unwrap_err()));
            let wrong = f.import(&s, "1.cbz", mode, Some("3"), Some(&other)).await;
            assert_eq!(wrong.unwrap_err().code(), "ERR_1020");
            let without_upgrade = import_book(&s, &f.source.join("1.cbz"), &oneshot, mode, None, None).await;
            assert!(matches!(without_upgrade, Err(Error::InvalidArgument(_))));
            // the last two are not found by the original
            for path in ["../library/series/2.cbz", "link/2.cbz"] {
                let error = f.import(&s, path, mode, Some("3"), None).await.unwrap_err();
                assert_eq!(error.code(), "ERR_1019", "{path}");
            }
            let direct = import_book(&s, &f.destination.join("2.cbz"), &f.series, mode, Some("3"), None).await;
            assert_eq!(direct.unwrap_err().code(), "ERR_1019");
        }
        assert_eq!(
            before,
            (files_in(&f.source), files_in(&f.destination), all_books(&s).await)
        );
        assert!(history(&s).await.is_empty());

        let events = received(&mut events);
        assert_eq!(events.len(), 27);
        let DomainEvent::BookImported {
            book: None,
            source_file,
            success: false,
            message,
        } = &*events[0]
        else {
            panic!("{events:?}");
        };
        assert_eq!(*source_file, path_to_url(&f.source.join("nope.cbz"), false));
        assert_eq!(message.as_deref(), Some("ERR_1018"));
    })
    .await;
}

#[tokio::test]
async fn given_book_when_importing_then_book_is_imported_and_series_is_sorted() {
    for (mode, is_kept, is_linked) in [
        (CopyMode::Copy, true, false),
        (CopyMode::Move, false, false),
        (CopyMode::Hardlink, true, true),
    ] {
        on_all_databases(async |s, dir| {
            let f = Fixture::new(&s, dir, &["1", "3"]).await;
            let existing = all_books(&s).await;
            let source = write(&f.source.join("2.cbz"), "new");
            let inode = source.metadata().unwrap().ino();
            let mut events = s.events.subscribe();
            let imported = f.import(&s, "2.cbz", mode, None, None).await.unwrap();

            let books = all_books(&s).await;
            let names: Vec<_> = books.iter().map(|b| (b.number, b.name.as_str())).collect();
            assert_eq!(names, [(1, "1"), (2, "2"), (3, "3")]);
            assert_eq!((&books[0].id, &books[2].id), (&existing[0].id, &existing[1].id));
            assert_eq!(books[1].id, imported.id);
            assert_eq!((books[1].file_size, books[1].oneshot), (3, false));
            assert_eq!(media_of(&s, &imported).await.status, MediaStatus::Unknown);

            assert_eq!(files_in(&f.destination), ["1.cbz", "2.cbz", "3.cbz"]);
            assert_eq!(f.read("2.cbz"), "new");
            assert_eq!(source.exists(), is_kept);
            let new_inode = f.destination.join("2.cbz").metadata().unwrap().ino();
            assert_eq!(is_linked || mode == CopyMode::Move, new_inode == inode);
            assert_eq!(history(&s).await, ["BookImported"]);
            let events = received(&mut events);
            assert_eq!(kinds(&events), ["BookAdded", "BookImported"]);
            let DomainEvent::BookImported {
                book: Some(book),
                success: true,
                message: None,
                ..
            } = &*events[1]
            else {
                panic!("{events:?}");
            };
            assert_eq!(book.id, imported.id);
            // the dates are the ones a scan finds
            let before = all_books(&s).await;
            scan(&s, &f.library).await;
            let unchanged = |books: &[Book]| books.iter().map(|b| (b.id.clone(), b.url.clone())).collect::<Vec<_>>();
            assert_eq!(unchanged(&before), unchanged(&all_books(&s).await));
            assert_eq!(media_of(&s, &imported).await.status, MediaStatus::Unknown);
        })
        .await;
    }
}

#[tokio::test]
async fn given_book_with_sidecars_when_importing_then_book_and_sidecars_are_imported() {
    for (name, expected) in [
        (None, ["BOOK 2-1.jpg", "book 2.cbz", "book 2.jpg"]),
        (Some("book 5"), ["book 5-1.jpg", "book 5.cbz", "book 5.jpg"]),
        // the original would write the images in another directory
        (Some("../book 5"), ["book 5-1.jpg", "book 5.cbz", "book 5.jpg"]),
    ] {
        for mode in [CopyMode::Copy, CopyMode::Move, CopyMode::Hardlink] {
            on_all_databases(async |s, dir| {
                let f = Fixture::new(&s, dir, &[]).await;
                write(&f.source.join("book 2.cbz"), "book");
                write(&f.source.join("book 2.jpg"), "image");
                write(&f.source.join("BOOK 2-1.jpg"), "image 1");
                write(&f.source.join("book 3.jpg"), "other");
                let imported = f.import(&s, "book 2.cbz", mode, name, None).await.unwrap();
                assert_eq!(files_in(&f.destination), expected);
                assert_eq!(files_in(f.series.path().parent().unwrap()), ["series"]);
                assert_eq!(f.read(expected[2]), "image");
                assert_eq!(f.read(expected[0]), "image 1");
                let left = if mode == CopyMode::Move { 1 } else { 4 };
                assert_eq!(files_in(&f.source).len(), left);
                let artwork = |t: &Task| matches!(&t.kind, TaskKind::RefreshBookLocalArtwork { book_id } if *book_id == imported.id);
                assert!(tasks(&s).await.iter().any(artwork));
                let sidecars = dao::sidecar::find_all(&mut conn(&s).await).await.unwrap();
                let urls = sorted(sidecars.iter().map(|s| s.url.clone()));
                let expected = [expected[0], expected[2]].map(|n| path_to_url(&f.destination.join(n), false));
                assert_eq!(urls, expected);
                assert!(sidecars.iter().all(|c| c.parent_url == path_to_url(&f.destination, true)));
            })
            .await;
        }
    }
}

#[tokio::test]
async fn given_existing_book_when_importing_with_upgrade_then_everything_is_kept() {
    // to another name, then to the same one
    for (name, expected) in [
        (None, ["1.cbz", "3.cbz", "source.cbz"]),
        (Some("2"), ["1.cbz", "2.cbz", "3.cbz"]),
    ] {
        for mode in [CopyMode::Copy, CopyMode::Move, CopyMode::Hardlink] {
            on_all_databases(async |s, dir| {
                let f = Fixture::new(&s, dir, &["1", "2", "3"]).await;
                write(&f.destination.join("2.jpg"), "old image");
                write(&f.destination.join("2-1.jpg"), "old image");
                let old = book_named(&s, "2").await;
                let (user1, user2) = (insert_user(&s, "1").await, insert_user(&s, "2").await);
                let page = |i| BookPage {
                    file_name: format!("{i}"),
                    media_type: "image/jpeg".to_owned(),
                    dimension: None,
                    file_hash: String::new(),
                    file_size: None,
                };
                let media = Media {
                    book_id: old.id.clone(),
                    status: MediaStatus::Ready,
                    media_type: Some("application/zip".to_owned()),
                    pages: (1..=10).map(page).collect(),
                    page_count: 10,
                    ..Default::default()
                };
                edit(&s, async |c| dao::media::update(c, &media).await).await;
                book_lifecycle::mark_read_progress_completed(&s, &old.id, &user1)
                    .await
                    .unwrap();
                book_lifecycle::mark_read_progress(&s, &old, &user2, 4).await.unwrap();
                let mut metadata = dao::book_metadata::find_by_id(&mut conn(&s).await, &old.id)
                    .await
                    .unwrap();
                metadata.summary = "a summary".to_owned();
                (metadata.number, metadata.number_lock) = ("HS".to_owned(), true);
                (metadata.number_sort, metadata.number_sort_lock) = (100.0, true);
                edit(&s, async |c| dao::book_metadata::update(c, &metadata).await).await;
                let thumbnail = uploaded_thumbnail(&old.id);
                book_lifecycle::add_thumbnail_for_book(&s, thumbnail, MarkSelectedPreference::Yes)
                    .await
                    .unwrap();
                let first = book_named(&s, "1").await;
                let mut read_list = ReadList::new("readlist");
                read_list.book_ids = [(0, first.id.clone()), (1, old.id.clone())].into();
                read_list_lifecycle::add_read_list(&s, &read_list).await.unwrap();

                let source = write(&f.source.join("source.cbz"), "new content");
                let mut events = s.events.subscribe();
                let imported = f.import(&s, "source.cbz", mode, name, Some(&old)).await.unwrap();

                assert_eq!(files_in(&f.destination), expected);
                assert_eq!(std::fs::read_to_string(imported.path()).unwrap(), "new content");
                assert_eq!(source.exists(), mode != CopyMode::Move);
                assert_eq!(all_books(&s).await.len(), 3);
                assert!(all_books(&s).await.iter().all(|b| b.id != old.id));
                let media = media_of(&s, &imported).await;
                assert_eq!((media.status, media.page_count), (MediaStatus::Outdated, 10));
                let metadata = dao::book_metadata::find_by_id(&mut conn(&s).await, &imported.id)
                    .await
                    .unwrap();
                assert_eq!(
                    (metadata.summary.as_str(), metadata.number.as_str()),
                    ("a summary", "HS")
                );
                assert_eq!((metadata.number_sort, metadata.number_sort_lock), (100.0, true));
                let thumbnail = book_lifecycle::get_thumbnail(&s, &imported.id).await.unwrap().unwrap();
                assert_eq!((thumbnail.kind, thumbnail.file_size), (ThumbnailType::UserUploaded, 10));
                let progress = dao::read_progress::find_all_by_book_id(&mut conn(&s).await, &imported.id)
                    .await
                    .unwrap();
                let of = |user: &KomgaUser| progress.iter().find(|p| p.user_id == user.id).unwrap();
                assert_eq!(progress.len(), 2);
                assert!(of(&user1).completed);
                assert_eq!((of(&user2).completed, of(&user2).page), (false, 4));
                let mut c = conn(&s).await;
                let list = dao::read_list::find_by_id_or_null(&mut c, &read_list.id, &SearchContext::empty()).await;
                drop(c);
                let ids: Vec<_> = list.unwrap().unwrap().book_ids.into_values().collect();
                assert_eq!(ids, [first.id, imported.id.clone()]);
                assert_eq!(history(&s).await, ["BookFileDeleted", "BookImported"]);
                assert_eq!(
                    kinds(&received(&mut events)),
                    ["BookAdded", "BookDeleted", "BookImported"]
                );
            })
            .await;
        }
    }
}

#[tokio::test]
async fn an_upgraded_oneshot_is_still_found_by_the_next_scan() {
    on_all_databases(async |s, dir| {
        let mut library = insert_library(&s, &dir.join("library")).await;
        library.oneshots_directory = Some("oneshots".to_owned());
        edit(&s, async |c| dao::library::update(c, &library).await).await;
        write(&dir.join("library/oneshots/a.cbz"), "old");
        scan(&s, &library).await;
        let (series, book) = (all_series(&s).await.remove(0), book_named(&s, "a").await);
        let source = write(&dir.join("source/b.cbz"), "new");
        let upgrade = Some(book.id.as_str());
        let imported = import_book(&s, &source, &series, CopyMode::Move, None, upgrade)
            .await
            .unwrap();
        assert!(imported.oneshot);
        assert_eq!(files_in(&dir.join("library/oneshots")), ["b.cbz"]);
        scan(&s, &library).await;
        let (all, books) = (all_series(&s).await, all_books(&s).await);
        assert_eq!((all.len(), books.len()), (1, 1));
        assert_eq!((&all[0].id, &books[0].id), (&series.id, &imported.id));
        assert!(all[0].deleted_date.is_none() && books[0].oneshot);
    })
    .await;
}

/// The file at the address of a deleted book can belong to another one.
#[tokio::test]
async fn upgrading_a_book_in_the_trash_does_not_replace_a_file() {
    on_all_databases(async |s, dir| {
        let f = Fixture::new(&s, dir, &["1"]).await;
        let old = book_named(&s, "1").await;
        std::fs::remove_file(old.path()).unwrap();
        write(&f.destination.join("2.cbz"), "2");
        scan(&s, &f.library).await;
        write(&f.destination.join("1.cbz"), "another book");
        write(&f.source.join("1.cbz"), "new");
        let error = f
            .import(&s, "1.cbz", CopyMode::Move, None, Some(&old))
            .await
            .unwrap_err();
        assert!(is_already_exists(&error));
        f.import(&s, "1.cbz", CopyMode::Move, Some("3"), Some(&old))
            .await
            .unwrap();
        assert_eq!(f.read("1.cbz"), "another book");
        assert_eq!(files_in(&f.destination), ["1.cbz", "2.cbz", "3.cbz"]);
    })
    .await;
}

/// Nothing is lost when the database refuses the changes at the end.
#[tokio::test]
async fn files_are_put_back_when_the_changes_can_not_be_saved() {
    for name in ["2", "1"] {
        for mode in [CopyMode::Copy, CopyMode::Move, CopyMode::Hardlink] {
            on_all_databases(async |s, dir| {
                if s.databases.main.read().await.unwrap().dialect() != komga_db::Dialect::Sqlite {
                    return;
                }
                let f = Fixture::new(&s, dir, &["1"]).await;
                write(&f.destination.join("1.jpg"), "old image");
                write(&f.source.join("new.cbz"), "new");
                write(&f.source.join("new.jpg"), "new image");
                let old = book_named(&s, "1").await;
                // only checked by the commit
                let mut c = s.databases.main.write().await.unwrap();
                c.execute_script(
                    "create table parent (id text primary key);
                     create table child (id text references parent (id) deferrable initially deferred);
                     create trigger fail after insert on historical_event
                     begin insert into child values ('nope'); end;",
                )
                .await
                .unwrap();
                drop(c);
                f.import(&s, "new.cbz", mode, Some(name), Some(&old)).await.unwrap_err();
                assert_eq!(files_in(&f.destination), ["1.cbz", "1.jpg"]);
                assert_eq!(
                    (f.read("1.cbz").as_str(), f.read("1.jpg").as_str()),
                    ("content of 1", "old image")
                );
                assert_eq!(files_in(&f.source), ["new.cbz", "new.jpg"]);
                assert_eq!(book_named(&s, "1").await, old);
                assert!(history(&s).await.is_empty());
            })
            .await;
        }
    }
}

/// `1-1.jpg` is an image of both `1` and `1-1`.
#[tokio::test]
async fn upgrading_a_book_keeps_the_images_of_others() {
    on_all_databases(async |s, dir| {
        let f = Fixture::new(&s, dir, &["1", "1-1"]).await;
        for name in ["1.jpg", "1-1.jpg", "1-2.jpg"] {
            write(&f.destination.join(name), "old image");
        }
        let old = book_named(&s, "1").await;
        write(&f.source.join("1.cbz"), "new");
        f.import(&s, "1.cbz", CopyMode::Move, None, Some(&old)).await.unwrap();
        assert_eq!(files_in(&f.destination), ["1-1.cbz", "1-1.jpg", "1.cbz"]);
    })
    .await;
}
