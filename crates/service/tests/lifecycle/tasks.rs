//! Ports `TaskProcessorTest.kt`, and tests what the queue and the schedulers have to guarantee.
use super::*;
use komga_core::task::{DEFAULT_PRIORITY, HIGHEST_PRIORITY};
use komga_service::search_index_lifecycle::rebuild_index;

/// Waits until the queue is empty.
pub async fn wait_for_tasks(s: &Services) {
    for _ in 0..600 {
        if tasks(s).await.is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("tasks are not finished: {:?}", tasks(s).await);
}

/// Ids of the books in the order they were analyzed.
fn analyzed(events: &mut UnboundedReceiver<Arc<DomainEvent>>) -> Vec<String> {
    let id = |e: &Arc<DomainEvent>| match &**e {
        DomainEvent::BookUpdated(b) => Some(b.id.clone()),
        _ => None,
    };
    received(events).iter().filter_map(id).collect()
}

#[tokio::test]
async fn when_similar_tasks_are_submitted_then_only_one_is_executed() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let (_, books) = add_series(&s, &library, "series", &["book"]).await;
        rebuild_index(&s, None).await.unwrap();
        clear_tasks(&s).await;
        for _ in 0..100 {
            s.task_emitter.analyze_book(&books, DEFAULT_PRIORITY).await.unwrap();
        }
        let mut events = s.events.subscribe();
        s.start().await.unwrap();
        wait_for_tasks(&s).await;
        assert_eq!(analyzed(&mut events), [books[0].id.clone()]);
        let metrics = s.task_metrics.get()["AnalyzeBook"];
        assert_eq!((metrics.count, metrics.failures), (1, 0));
        assert!(metrics.total_time >= metrics.max_time && !metrics.max_time.is_zero());
    })
    .await;
}

#[tokio::test]
async fn when_high_priority_tasks_are_submitted_then_they_are_executed_first() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let names = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
        let (_, books) = add_series(&s, &library, "series", &names).await;
        rebuild_index(&s, None).await.unwrap();
        clear_tasks(&s).await;
        for (book, priority) in books.iter().zip(0..) {
            let book = std::slice::from_ref(book);
            s.task_emitter.analyze_book(book, priority).await.unwrap();
        }
        let mut events = s.events.subscribe();
        s.start().await.unwrap();
        wait_for_tasks(&s).await;
        let expected: Vec<String> = books.iter().rev().map(|b| b.id.clone()).collect();
        assert_eq!(analyzed(&mut events), expected);
    })
    .await;
}

/// A library goes through all tasks, with several of them at the same time.
#[tokio::test]
async fn a_new_library_is_entirely_processed() {
    on_all_databases(async |s, dir| {
        for series in 1..=3 {
            for book in 1..=3 {
                let info = format!("<ComicInfo><Title>Title {series} {book}</Title></ComicInfo>");
                let path = dir.join(format!("library/series{series}/{book}.cbz"));
                write_cbz(&path, 2, &[("ComicInfo.xml", &info)]);
            }
        }
        s.start().await.unwrap();
        s.settings.update(|s| s.task_pool_size = 4).await.unwrap();
        let library = Library {
            hash_pages: true,
            hash_koreader: true,
            ..Library::new("library", path_to_url(&dir.join("library"), true))
        };
        komga_service::library_lifecycle::add_library(&s, &library)
            .await
            .unwrap();
        wait_for_tasks(&s).await;
        // with a pool, pages to hash can be looked for before all books are analyzed. The next scan finds the others.
        s.task_emitter
            .scan_library(&library.id, false, DEFAULT_PRIORITY)
            .await
            .unwrap();
        wait_for_tasks(&s).await;

        let failures: u64 = s.task_metrics.get().values().map(|m| m.failures).sum();
        assert_eq!(failures, 0);
        let books = all_books(&s).await;
        assert_eq!(books.len(), 9);
        for book in &books {
            assert!(!book.file_hash.is_empty() && !book.file_hash_koreader.is_empty());
            let media = media_of(&s, book).await;
            assert_eq!(media.status, MediaStatus::Ready);
            assert!(media.pages.iter().all(|p| !p.file_hash.is_empty()));
            let metadata = dao::book_metadata::find_by_id(&mut conn(&s).await, &book.id)
                .await
                .unwrap();
            assert!(metadata.title.starts_with("Title "), "{}", metadata.title);
            let thumbnail = komga_service::book_lifecycle::get_thumbnail(&s, &book.id)
                .await
                .unwrap();
            assert_eq!(thumbnail.unwrap().kind, ThumbnailType::Generated);
        }
    })
    .await;
}

/// Tasks of a group are never executed at the same time, even with a pool.
#[tokio::test]
async fn tasks_which_were_running_when_the_server_stopped_run_again() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let (_, books) = add_series(&s, &library, "series", &["1", "2"]).await;
        rebuild_index(&s, None).await.unwrap();
        clear_tasks(&s).await;
        s.task_emitter.analyze_book(&books, DEFAULT_PRIORITY).await.unwrap();
        let mut c = s.databases.tasks.write().await.unwrap();
        let taken = dao::tasks::take_first(&mut c, "stopped").await.unwrap();
        assert!(taken.is_some());
        // the other one has the same group
        assert!(!dao::tasks::has_available(&mut c).await.unwrap());
        drop(c);

        s.start().await.unwrap();
        wait_for_tasks(&s).await;
        assert_eq!(s.task_metrics.get()["AnalyzeBook"].count, 2);
    })
    .await;
}

#[tokio::test]
async fn failed_tasks_are_counted_and_do_not_stop_the_others() {
    on_all_databases(async |s, dir| {
        let mut library = insert_library(&s, &dir.join("library")).await;
        library.convert_to_cbz = true;
        edit(&s, async |c| dao::library::update(c, &library).await).await;
        let (series, books) = add_series(&s, &library, "series", &["1"]).await;
        std::fs::remove_dir(dir.join("library")).unwrap();
        rebuild_index(&s, None).await.unwrap();
        clear_tasks(&s).await;
        let emitter = &s.task_emitter;
        emitter
            .scan_library(&library.id, false, HIGHEST_PRIORITY)
            .await
            .unwrap();
        // the files of these don't exist
        emitter
            .import_book("/1.cbz".into(), series.id.clone(), CopyMode::Copy, None, None, 6)
            .await
            .unwrap();
        emitter.convert_book_to_cbz(books.clone(), 6).await.unwrap();
        // this library doesn't exist, which is only a warning
        emitter.empty_trash("missing", 6).await.unwrap();
        emitter.analyze_book(&books, 0).await.unwrap();
        s.start().await.unwrap();
        wait_for_tasks(&s).await;
        let metrics = s.task_metrics.get();
        for (kind, count, failures) in [
            ("ScanLibrary", 0, 1),
            ("ImportBook", 0, 1),
            ("ConvertBook", 0, 1),
            ("EmptyTrash", 1, 0),
            ("AnalyzeBook", 1, 0),
        ] {
            assert_eq!(
                (metrics[kind].count, metrics[kind].failures),
                (count, failures),
                "{kind}"
            );
        }
        assert_eq!(all_books(&s).await[0].deleted_date, None);
    })
    .await;
}

#[tokio::test]
async fn libraries_are_scanned_on_startup_when_they_ask_for_it() {
    on_all_databases(async |s, dir| {
        for (name, scan_on_startup) in [("yes", true), ("no", false)] {
            let mut library = insert_library(&s, &dir.join(name)).await;
            write(&dir.join(name).join(format!("series/{name}.cbz")), "");
            library.scan_on_startup = scan_on_startup;
            edit(&s, async |c| dao::library::update(c, &library).await).await;
        }
        s.start().await.unwrap();
        wait_for_tasks(&s).await;
        let names: Vec<_> = all_books(&s).await.into_iter().map(|b| b.name).collect();
        assert_eq!(names, ["yes"]);
        // the index didn't exist
        assert_eq!(s.search_index.version(), Some(8));
    })
    .await;
}

#[tokio::test(start_paused = true)]
async fn libraries_are_scanned_at_their_interval() {
    use komga_service::library_scan_scheduler::LibraryScanScheduler;
    // time only advances by itself when nothing else runs, which connections to a database would prevent
    let intervals = [
        (ScanInterval::Disabled, 0),
        (ScanInterval::Hourly, 24),
        (ScanInterval::Every6h, 4),
        (ScanInterval::Every12h, 2),
        (ScanInterval::Daily, 1),
        (ScanInterval::Weekly, 0),
    ];
    for (interval, expected) in intervals {
        let (scans, mut added) = tokio::sync::mpsc::unbounded_channel();
        let scheduler = LibraryScanScheduler::with_action(move |id| {
            let scans = scans.clone();
            Box::pin(async move { _ = scans.send(id) })
        });
        let library = Library {
            scan_interval: interval,
            ..Library::new("library", "file:/library/")
        };
        scheduler.schedule_scan(&library);
        // replaces the first one
        scheduler.schedule_scan(&library);
        tokio::time::sleep(Duration::from_secs(24 * 3600 + 1)).await;
        assert_eq!(
            std::iter::from_fn(|| added.try_recv().ok()).count(),
            expected,
            "{interval}"
        );
        scheduler.cancel_scan(&library.id);
        tokio::time::sleep(Duration::from_secs(8 * 24 * 3600)).await;
        assert!(added.try_recv().is_err());
    }
}

/// Otherwise a library whose scan takes longer than its interval would always be scanned.
#[tokio::test]
async fn periodic_scans_do_not_run_again_when_the_last_one_is_not_finished() {
    on_all_databases(async |s, _| {
        let emitter = &s.task_emitter;
        let finish = async |id: &str| {
            let mut c = s.databases.tasks.begin().await.unwrap();
            dao::tasks::delete(&mut c, id).await.unwrap();
            c.commit().await.unwrap();
        };
        for (is_periodic, expected) in [(true, 0), (false, 1)] {
            clear_tasks(&s).await;
            emitter.scan_library_periodically("1").await.unwrap();
            let mut c = s.databases.tasks.begin().await.unwrap();
            let scan = dao::tasks::take_first(&mut c, "owner").await.unwrap().unwrap();
            c.commit().await.unwrap();
            match is_periodic {
                true => emitter.scan_library_periodically("1").await.unwrap(),
                false => emitter.scan_library("1", false, HIGHEST_PRIORITY).await.unwrap(),
            }
            finish(&scan.unique_id()).await;
            assert_eq!(tasks(&s).await.len(), expected);
        }
    })
    .await;
}
