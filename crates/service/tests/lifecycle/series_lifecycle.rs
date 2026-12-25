//! Ports `SeriesLifecycleTest.kt`. Transactions are tested by breaking a constraint of the database.
use super::*;
use dao::thumbnail::ThumbnailOwner;
use komga_core::Error;
use komga_service::book_lifecycle;
use komga_service::series_lifecycle::*;

async fn names_and_numbers(s: &Services) -> Vec<(String, i32)> {
    all_books(s).await.into_iter().map(|b| (b.name, b.number)).collect()
}

fn numbered(names: &[&str]) -> Vec<(String, i32)> {
    names.iter().map(|n| n.to_string()).zip(1..).collect()
}

#[tokio::test]
async fn given_series_with_unordered_books_when_saving_then_books_are_ordered_with_natural_sort() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let names = ["book 1", "boôk 05", "  book 3", "book   4   ", "book  6", "book  002"];
        add_series(&s, &library, "series", &names).await;
        let expected = ["book 1", "book  002", "  book 3", "book   4   ", "boôk 05", "book  6"];
        assert_eq!(names_and_numbers(&s).await, numbered(&expected));
        assert_eq!(all_series(&s).await[0].book_count, 6);
    })
    .await;
}

#[tokio::test]
async fn given_series_when_removing_or_adding_a_book_then_all_books_are_indexed_in_sequence() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let (series, books) = add_series(&s, &library, "series", &["book 1", "book 2", "book 3", "book 4"]).await;
        book_lifecycle::delete_one(&s, books[1].clone()).await.unwrap();
        sort_books(&s, &series).await.unwrap();
        assert_eq!(names_and_numbers(&s).await, numbered(&["book 1", "book 3", "book 4"]));

        add_books(&s, &series, vec![make_book("book 2", &library)])
            .await
            .unwrap();
        clear_tasks(&s).await;
        sort_books(&s, &series).await.unwrap();
        let expected = numbered(&["book 1", "book 2", "book 3", "book 4"]);
        assert_eq!(names_and_numbers(&s).await, expected);
        // only those with another number: 2, 3, and 4
        let numbers = [
            BookMetadataPatchCapability::Number,
            BookMetadataPatchCapability::NumberSort,
        ];
        let refreshed = tasks(&s).await;
        assert_eq!(refreshed.len(), 3);
        for task in refreshed {
            assert_eq!(task.group_id.as_ref(), Some(&series.id));
            assert!(matches!(task.kind, TaskKind::RefreshBookMetadata { capabilities, .. } if capabilities == numbers));
        }
    })
    .await;
}

#[tokio::test]
async fn series_with_many_books_are_sorted_in_several_transactions() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let (series, _) = add_series(&s, &library, "series", &["book 2", "book 700"]).await;
        let names: Vec<String> = (1..=700).map(|i| format!("book {i}")).collect();
        let new = names.iter().filter(|n| !["book 2", "book 700"].contains(&n.as_str()));
        let new = new.map(|n| make_book(n, &library)).collect();
        add_books(&s, &series, new).await.unwrap();
        clear_tasks(&s).await;
        sort_books(&s, &series).await.unwrap();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        assert_eq!(names_and_numbers(&s).await, numbered(&names));
        assert_eq!(tasks(&s).await.len(), 700);
    })
    .await;
}

#[tokio::test]
async fn locked_numbers_are_kept_when_sorting() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let (series, books) = add_series(&s, &library, "series", &["1", "2"]).await;
        edit(&s, async |c| {
            let mut metadata = dao::book_metadata::find_by_id(c, &books[0].id).await?;
            metadata.number = "X".to_owned();
            metadata.number_lock = true;
            dao::book_metadata::update(c, &metadata).await
        })
        .await;
        add_books(&s, &series, vec![make_book("0", &library)]).await.unwrap();
        sort_books(&s, &series).await.unwrap();
        let metadata = dao::book_metadata::find_by_id(&mut conn(&s).await, &books[0].id)
            .await
            .unwrap();
        assert_eq!((metadata.number.as_str(), metadata.number_sort), ("X", 2.0));
    })
    .await;
}

async fn counts(s: &Services) -> [i64; 6] {
    let mut c = conn(s).await;
    [
        dao::series::count(&mut c).await.unwrap(),
        dao::series_metadata::count(&mut c).await.unwrap(),
        dao::book_metadata_aggregation::count(&mut c).await.unwrap(),
        dao::book::count(&mut c).await.unwrap(),
        dao::media::count(&mut c).await.unwrap(),
        dao::book_metadata::count(&mut c).await.unwrap(),
    ]
}

/// Makes all inserts in a table fail.
async fn break_table(s: &Services, table: &str) {
    let mut c = s.databases.main.write().await.unwrap();
    let script = match c.dialect() {
        komga_db::Dialect::Sqlite => {
            format!("create trigger broken before insert on {table} begin select raise(abort, 'broken'); end")
        }
        komga_db::Dialect::Postgres => format!("alter table {table} add constraint broken check (false) not valid"),
    };
    c.execute_script(&script).await.unwrap();
}

#[tokio::test]
async fn given_series_when_saving_metadata_or_aggregation_fails_then_series_is_not_saved() {
    for table in ["series_metadata", "book_metadata_aggregation"] {
        on_all_databases(async |s, dir| {
            let library = insert_library(&s, &dir.join("library")).await;
            break_table(&s, table).await;
            let mut events = s.events.subscribe();
            assert!(create_series(&s, &make_series("series", &library)).await.is_err());
            assert_eq!(counts(&s).await, [0; 6]);
            assert!(received(&mut events).is_empty());
        })
        .await;
    }
}

#[tokio::test]
async fn given_series_when_saving_media_or_metadata_of_books_fails_then_books_are_not_saved() {
    for table in ["media", "book_metadata"] {
        on_all_databases(async |s, dir| {
            let library = insert_library(&s, &dir.join("library")).await;
            let series = create_series(&s, &make_series("series", &library)).await.unwrap();
            break_table(&s, table).await;
            let mut events = s.events.subscribe();
            assert!(add_books(&s, &series, vec![make_book("1", &library)]).await.is_err());
            assert_eq!(counts(&s).await, [1, 1, 1, 0, 0, 0]);
            assert!(received(&mut events).is_empty());
        })
        .await;
    }
}

#[tokio::test]
async fn books_of_another_library_are_refused() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let other = insert_library(&s, &dir.join("other")).await;
        let (series, _) = add_series(&s, &library, "series", &[]).await;
        let error = add_books(&s, &series, vec![make_book("1", &other)]).await.unwrap_err();
        assert!(matches!(error, Error::IllegalState(_)));
    })
    .await;
}

#[tokio::test]
async fn given_a_sidecar_thumbnail_when_deleting_then_it_fails() {
    on_all_databases(async |s, _| {
        let thumbnail = Thumbnail {
            kind: ThumbnailType::Sidecar,
            ..uploaded_thumbnail("series")
        };
        let error = delete_thumbnail_for_series(&s, thumbnail).await.unwrap_err();
        assert!(matches!(error, Error::InvalidArgument(_)));
    })
    .await;
}

/// A series with two books, and images which belong to a book and to the series.
async fn when_deleting_series_files(other_files: &[&str], without: &[&str], then: impl AsyncFn(&Services, &Path)) {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("root")).await;
        let path = dir.join("root/series");
        for name in ["book1.cbz", "book2.cbz"].iter().chain(other_files) {
            write(&path.join(name), "");
        }
        scan(&s, &library).await;
        let series = all_series(&s).await.remove(0);
        let owners = [
            (ThumbnailOwner::Book, all_books(&s).await[0].id.clone(), "sidecar1.png"),
            (ThumbnailOwner::Series, series.id.clone(), "cover.png"),
        ];
        for (owner, id, name) in owners {
            let image = write(&path.join(name), "");
            let thumbnail = Thumbnail {
                kind: ThumbnailType::Sidecar,
                thumbnail: None,
                url: Some(path_to_url(&image, false)),
                ..uploaded_thumbnail(&id)
            };
            edit(&s, async |c| dao::thumbnail::insert(c, owner, &thumbnail).await).await;
        }
        for name in without {
            std::fs::remove_file(path.join(name)).unwrap();
        }
        delete_series_files(&s, &series).await.unwrap();
        assert_eq!(partition_series(&all_series(&s).await), (vec![], vec!["series"]));
        assert_eq!(partition_books(&all_books(&s).await), (vec![], vec!["book1", "book2"]));
        then(&s, &path).await;
    })
    .await;
}

#[tokio::test]
async fn given_a_series_with_sidecars_when_deleting_series_then_series_directory_is_deleted() {
    for without in [&[][..], &["cover.png"]] {
        when_deleting_series_files(&[], without, async |_, path| assert!(!path.exists())).await;
    }
}

#[tokio::test]
async fn given_a_series_directory_with_unrelated_files_when_deleting_series_then_directory_is_not_deleted() {
    when_deleting_series_files(&["file.txt"], &[], async |_, path| {
        let left: Vec<_> = std::fs::read_dir(path)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, ["file.txt"]);
    })
    .await;
}

#[tokio::test]
async fn given_a_non_existent_series_directory_when_deleting_series_then_it_returns() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let (series, _) = add_series(&s, &library, "non-existent", &["1"]).await;
        delete_series_files(&s, &series).await.unwrap();
        assert_eq!(partition_series(&all_series(&s).await), (vec!["non-existent"], vec![]));
        assert_eq!(partition_books(&all_books(&s).await), (vec!["1"], vec![]));
    })
    .await;
}

#[tokio::test]
async fn oneshots_are_deleted_with_their_file() {
    on_all_databases(async |s, dir| {
        let mut library = insert_library(&s, &dir.join("library")).await;
        library.oneshots_directory = Some("oneshots".to_owned());
        edit(&s, async |c| dao::library::update(c, &library).await).await;
        let path = write(&dir.join("library/oneshots/1.cbz"), "");
        let other = write(&dir.join("library/oneshots/2.cbz"), "");
        scan(&s, &library).await;
        assert_eq!(all_series(&s).await.len(), 2);
        delete_series_files(&s, &all_series(&s).await[0]).await.unwrap();
        assert!(!path.exists() && other.exists());
        assert_eq!(partition_series(&all_series(&s).await), (vec!["2"], vec!["1"]));
    })
    .await;
}

#[tokio::test]
async fn posters_come_from_the_series_or_from_a_book() {
    on_all_databases(async |s, dir| {
        let mut library = insert_library(&s, &dir.join("library")).await;
        let (series, books) = add_series(&s, &library, "series", &["1", "2", "3"]).await;
        let user = insert_user(&s, "user").await;
        let poster = async || get_thumbnail_bytes(&s, &series.id, &user.id).await.unwrap();
        assert_eq!(poster().await, None);
        for (i, book) in books.iter().enumerate() {
            let thumbnail = Thumbnail {
                thumbnail: Some(vec![i as u8 + 1]),
                ..uploaded_thumbnail(&book.id)
            };
            book_lifecycle::add_thumbnail_for_book(&s, thumbnail, MarkSelectedPreference::Yes)
                .await
                .unwrap();
        }
        book_lifecycle::mark_read_progress_completed(&s, &books[0].id, &user)
            .await
            .unwrap();
        for (cover, unread, all_read) in [
            (SeriesCover::First, 1, 1),
            (SeriesCover::Last, 3, 3),
            (SeriesCover::FirstUnreadOrFirst, 2, 1),
            (SeriesCover::FirstUnreadOrLast, 2, 3),
        ] {
            library.series_cover = cover;
            edit(&s, async |c| dao::library::update(c, &library).await).await;
            assert_eq!(poster().await, Some(vec![unread]), "{cover}");
            mark_read_progress_completed(&s, &series.id, &user).await.unwrap();
            assert_eq!(poster().await, Some(vec![all_read]), "{cover}");
            delete_read_progress(&s, &series.id, &user).await.unwrap();
            book_lifecycle::mark_read_progress_completed(&s, &books[0].id, &user)
                .await
                .unwrap();
        }

        let added = add_thumbnail_for_series(&s, uploaded_thumbnail(&series.id), MarkSelectedPreference::Yes).await;
        assert_eq!(poster().await, Some(vec![0; 10]));
        delete_thumbnail_for_series(&s, added.unwrap()).await.unwrap();
        assert!(get_selected_thumbnail(&s, &series.id).await.unwrap().is_none());
    })
    .await;
}

#[tokio::test]
async fn read_progress_of_a_series_only_changes_unread_books() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let (series, books) = add_series(&s, &library, "series", &["1", "2"]).await;
        let user = insert_user(&s, "user").await;
        book_lifecycle::mark_read_progress_completed(&s, &books[0].id, &user)
            .await
            .unwrap();
        let mut events = s.events.subscribe();
        mark_read_progress_completed(&s, &series.id, &user).await.unwrap();
        delete_read_progress(&s, &series.id, &user).await.unwrap();
        assert_eq!(
            kinds(&received(&mut events)),
            [
                "ReadProgressChanged",
                "ReadProgressSeriesChanged",
                "ReadProgressDeleted",
                "ReadProgressDeleted",
                "ReadProgressSeriesDeleted"
            ]
        );
    })
    .await;
}

/// `Book-1.png` is an image of both books, but only one of them has it in the database.
#[tokio::test]
async fn images_of_several_books_of_a_series_are_deleted_with_it() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let directory = dir.join("library/series");
        write(&directory.join("Book.cbz"), "");
        write(&directory.join("Book-1.cbz"), "");
        write(&directory.join("Book-1.png"), png(3, 4));
        scan(&s, &library).await;
        let book = book_named(&s, "Book").await;
        komga_service::local_artwork_lifecycle::refresh_book_local_artwork(&s, &book)
            .await
            .unwrap();
        delete_series_files(&s, &all_series(&s).await[0]).await.unwrap();
        assert!(!directory.exists());
    })
    .await;
}
