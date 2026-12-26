//! Ports `LibraryContentLifecycleTest.kt`.
use super::*;
use komga_core::Error;
use komga_core::page::Pageable;
use komga_core::search::SearchContext;
use komga_service::library_content_lifecycle::empty_trash;
use komga_service::{
    book_lifecycle, library_lifecycle, read_list_lifecycle, series_collection_lifecycle, series_lifecycle,
};

async fn on_library(test: impl AsyncFn(Services, Library, PathBuf)) {
    on_all_databases(async |s, dir| {
        let root = dir.join("library");
        let library = insert_library(&s, &root).await;
        test(s, library, root).await;
    })
    .await;
}

/// Gives a hash to all books, as if they were hashed after the scan, and marks them as ready.
async fn hash_all(s: &Services) {
    for book in all_books(s).await {
        book_lifecycle::hash_and_persist(s, &book).await.unwrap();
        edit(s, async |c| {
            let mut book = dao::book::find_by_id_or_null(c, &book.id).await?.unwrap();
            assert!(!book.file_hash.is_empty());
            book.file_hash_koreader = "kohash".into();
            dao::book::update(c, &book).await?;
            let mut media = dao::media::find_by_id(c, &book.id).await?;
            media.status = MediaStatus::Ready;
            dao::media::update(c, &media).await
        })
        .await;
    }
}

async fn status_of(s: &Services, book: &Book) -> MediaStatus {
    media_of(s, book).await.status
}

// Scan

#[tokio::test]
async fn given_existing_series_when_adding_files_and_scanning_then_only_updated_books_are_persisted() {
    on_library(async |s, library, root| {
        write(&root.join("series/book1.cbz"), "1");
        scan(&s, &library).await;
        let first = book_named(&s, "book1").await;
        write(&root.join("series/book2.cbz"), "2");
        scan(&s, &library).await;

        assert_eq!(all_series(&s).await.len(), 1);
        let books = all_books(&s).await;
        assert_eq!(partition_books(&books), (vec!["book1", "book2"], vec![]));
        assert_eq!(books[0].id, first.id);
        assert_eq!(books.iter().map(|b| b.number).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(all_series(&s).await[0].book_count, 2);
        // nothing had to be hashed
        assert!(books.iter().all(|b| b.file_hash.is_empty()));
    })
    .await;
}

#[tokio::test]
async fn given_existing_series_when_removing_files_and_scanning_then_removed_books_are_marked_as_such() {
    on_library(async |s, library, root| {
        write(&root.join("series/book1.cbz"), "1");
        let book2 = write(&root.join("series/book2.cbz"), "2");
        scan(&s, &library).await;
        std::fs::remove_file(book2).unwrap();
        scan(&s, &library).await;

        assert_eq!(partition_series(&all_series(&s).await), (vec!["series"], vec![]));
        assert_eq!(partition_books(&all_books(&s).await), (vec!["book1"], vec!["book2"]));
        // like in the original, the date is in the timezone of the server
        let deleted = all_books(&s).await.into_iter().find_map(|b| b.deleted_date).unwrap();
        assert!((local_now() - deleted).num_seconds().abs() < 60);
    })
    .await;
}

#[tokio::test]
async fn given_existing_series_when_updating_files_and_scanning_then_books_are_updated() {
    on_library(async |s, library, root| {
        write(&root.join("series/book1.cbz"), "1");
        scan(&s, &library).await;
        let before = all_books(&s).await.remove(0);
        write(&root.join("series/book1.cbz"), "1");
        scan(&s, &library).await;

        let books = all_books(&s).await;
        assert_eq!((books.len(), all_series(&s).await.len()), (1, 1));
        assert_eq!(books[0].id, before.id);
        assert!(books[0].file_last_modified > before.file_last_modified);
        // there was no hash to compare with, so none was computed
        assert_eq!(books[0].file_hash, "");
        assert_eq!(status_of(&s, &books[0]).await, MediaStatus::Outdated);
    })
    .await;
}

#[tokio::test]
async fn given_existing_series_when_scanning_and_updated_files_have_a_different_size_then_books_are_marked_outdated() {
    on_library(async |s, library, root| {
        write(&root.join("series/book1.cbz"), "1");
        scan(&s, &library).await;
        hash_all(&s).await;
        write(&root.join("series/book1.cbz"), "12");
        scan(&s, &library).await;

        let books = all_books(&s).await;
        assert_eq!((books.len(), books[0].file_size), (1, 2));
        assert_eq!(
            (books[0].file_hash.as_str(), books[0].file_hash_koreader.as_str()),
            ("", "")
        );
        assert_eq!(status_of(&s, &books[0]).await, MediaStatus::Outdated);
    })
    .await;
}

#[tokio::test]
async fn given_existing_series_when_updated_files_have_the_same_hash_then_books_are_not_marked_outdated() {
    on_library(async |s, library, root| {
        write(&root.join("series/book1.cbz"), "1");
        scan(&s, &library).await;
        hash_all(&s).await;
        let before = all_books(&s).await.remove(0);
        write(&root.join("series/book1.cbz"), "1");
        scan(&s, &library).await;

        let books = all_books(&s).await;
        assert_eq!(books.len(), 1);
        assert_eq!(books[0].file_hash, before.file_hash);
        assert_eq!(books[0].file_hash_koreader, "kohash");
        assert!(books[0].file_last_modified > before.file_last_modified);
        assert_eq!(status_of(&s, &books[0]).await, MediaStatus::Ready);
    })
    .await;
}

#[tokio::test]
async fn given_existing_series_when_deleting_all_books_and_scanning_then_all_are_marked_as_deleted() {
    on_library(async |s, library, root| {
        write(&root.join("series/book1.cbz"), "1");
        scan(&s, &library).await;
        std::fs::remove_dir_all(root.join("series")).unwrap();
        scan(&s, &library).await;

        assert_eq!(partition_series(&all_series(&s).await), (vec![], vec!["series"]));
        assert_eq!(partition_books(&all_books(&s).await), (vec![], vec!["book1"]));
    })
    .await;
}

#[tokio::test]
async fn given_existing_series_when_deleting_all_books_of_one_series_then_series_and_its_books_are_marked_as_deleted() {
    on_library(async |s, library, root| {
        write(&root.join("series/book1.cbz"), "1");
        write(&root.join("series2/book2.cbz"), "2");
        scan(&s, &library).await;
        std::fs::remove_dir_all(root.join("series2")).unwrap();
        scan(&s, &library).await;

        assert_eq!(
            partition_series(&all_series(&s).await),
            (vec!["series"], vec!["series2"])
        );
        assert_eq!(partition_books(&all_books(&s).await), (vec!["book1"], vec!["book2"]));
    })
    .await;
}

#[tokio::test]
async fn given_existing_book_with_media_when_rescanning_then_media_is_kept_intact() {
    on_library(async |s, library, root| {
        write_cbz(&root.join("series/book1.cbz"), 2, &[]);
        scan(&s, &library).await;
        let book = all_books(&s).await.remove(0);
        book_lifecycle::analyze_and_persist(&s, &book).await.unwrap();
        // the date of the book is the same
        set_date(&root.join("series"), next_date());
        scan(&s, &library).await;

        let media = media_of(&s, &book).await;
        assert_eq!(
            (media.status, media.media_type.as_deref()),
            (MediaStatus::Ready, Some("application/zip"))
        );
        let names: Vec<_> = media.pages.iter().map(|p| p.file_name.as_str()).collect();
        assert_eq!(names, ["001.png", "002.png"]);
    })
    .await;
}

#[tokio::test]
async fn given_book_with_different_date_and_hash_when_rescanning_then_media_is_outdated_and_hash_is_reset() {
    on_library(async |s, library, root| {
        let path = write_cbz(&root.join("series/book1.cbz"), 2, &[]);
        scan(&s, &library).await;
        let book = all_books(&s).await.remove(0);
        book_lifecycle::analyze_and_persist(&s, &book).await.unwrap();
        hash_all(&s).await;
        let before = all_books(&s).await.remove(0);
        // same size, but another content
        let mut content = std::fs::read(&path).unwrap();
        *content.last_mut().unwrap() ^= 1;
        write(&path, content);
        scan(&s, &library).await;

        let after = all_books(&s).await.remove(0);
        assert_eq!(after.file_size, before.file_size);
        // it was computed for the comparison
        assert!(!after.file_hash.is_empty() && after.file_hash != before.file_hash);
        assert_eq!(after.file_hash_koreader, "");
        let media = media_of(&s, &after).await;
        assert_eq!((media.status, media.pages.len()), (MediaStatus::Outdated, 2));
    })
    .await;
}

#[tokio::test]
async fn given_2_libraries_when_deleting_all_books_of_one_then_the_other_library_is_kept_intact() {
    on_all_databases(async |s, dir| {
        let library1 = insert_library(&s, &dir.join("library1")).await;
        let library2 = insert_library(&s, &dir.join("library2")).await;
        write(&dir.join("library1/series1/book1.cbz"), "1");
        write(&dir.join("library2/series2/book2.cbz"), "2");
        scan(&s, &library1).await;
        scan(&s, &library2).await;
        assert_eq!((all_series(&s).await.len(), all_books(&s).await.len()), (2, 2));

        std::fs::remove_dir_all(dir.join("library2/series2")).unwrap();
        scan(&s, &library2).await;
        assert_eq!(
            partition_series(&all_series(&s).await),
            (vec!["series1"], vec!["series2"])
        );
        assert_eq!(partition_books(&all_books(&s).await), (vec!["book1"], vec!["book2"]));
    })
    .await;
}

#[tokio::test]
async fn given_library_with_auto_empty_trash_when_scanning_then_removed_series_and_books_are_deleted_permanently() {
    on_library(async |s, mut library, root| {
        library.empty_trash_after_scan = true;
        edit(&s, async |c| dao::library::update(c, &library).await).await;
        write(&root.join("series/book1.cbz"), "1");
        let book3 = write(&root.join("series/book3.cbz"), "3");
        write(&root.join("series2/book2.cbz"), "2");
        scan(&s, &library).await;
        std::fs::remove_file(book3).unwrap();
        std::fs::remove_dir_all(root.join("series2")).unwrap();
        scan(&s, &library).await;

        assert_eq!(partition_series(&all_series(&s).await), (vec!["series"], vec![]));
        assert_eq!(partition_books(&all_books(&s).await), (vec!["book1"], vec![]));
    })
    .await;
}

#[tokio::test]
async fn given_library_when_the_root_folder_is_not_accessible_then_it_fails_and_nothing_is_deleted() {
    on_library(async |s, mut library, root| {
        library.empty_trash_after_scan = true;
        edit(&s, async |c| dao::library::update(c, &library).await).await;
        for name in ["series/book1", "series/book3", "series2/book2"] {
            write(&root.join(format!("{name}.cbz")), name);
        }
        scan(&s, &library).await;

        let moved = root.with_file_name("moved");
        rename(&root, &moved);
        let error = scan_root_folder(&s, &library, false).await.unwrap_err();
        assert!(matches!(error, Error::DirectoryNotFound { .. }), "{error}");
        assert_eq!(
            partition_series(&all_series(&s).await),
            (vec!["series", "series2"], vec![])
        );
        assert_eq!(
            partition_books(&all_books(&s).await),
            (vec!["book1", "book2", "book3"], vec![])
        );
        let find = async || {
            dao::library::find_by_id(&mut conn(&s).await, &library.id)
                .await
                .unwrap()
        };
        let unavailable = find().await.unavailable_date.unwrap();
        assert!((local_now() - unavailable).num_seconds().abs() < 60);

        rename(&moved, &root);
        scan(&s, &library).await;
        assert_eq!(find().await.unavailable_date, None);
        assert_eq!(all_books(&s).await.len(), 3);
    })
    .await;
}

/// A volume which is not mounted is often an empty directory.
#[tokio::test]
async fn given_library_with_auto_empty_trash_when_nothing_is_found_then_books_can_still_be_restored() {
    on_library(async |s, mut library, root| {
        library.empty_trash_after_scan = true;
        edit(&s, async |c| dao::library::update(c, &library).await).await;
        let user = insert_user(&s, "user").await;
        write(&root.join("series/book1.cbz"), "1");
        scan(&s, &library).await;
        hash_all(&s).await;
        let book = book_named(&s, "book1").await;
        book_lifecycle::mark_read_progress_completed(&s, &book.id, &user)
            .await
            .unwrap();

        let moved = root.with_file_name("moved");
        rename(&root, &moved);
        std::fs::create_dir(&root).unwrap();
        scan(&s, &library).await;
        assert_eq!(partition_books(&all_books(&s).await), (vec![], vec!["book1"]));

        std::fs::remove_dir(&root).unwrap();
        rename(&moved, &root);
        scan(&s, &library).await;
        assert_eq!(partition_books(&all_books(&s).await), (vec!["book1"], vec![]));
        let progress = dao::read_progress::find_all(&mut conn(&s).await).await.unwrap();
        assert_eq!(progress.len(), 1);
        assert_eq!(progress[0].book_id, book_named(&s, "book1").await.id);
    })
    .await;
}

// Restore

#[tokio::test]
async fn given_removed_files_when_restoring_them_then_restored_books_keep_everything() {
    on_library(async |s, library, root| {
        write(&root.join("series/book1.cbz"), "1");
        let path = write(&root.join("series/book2.cbz"), "2");
        scan(&s, &library).await;
        hash_all(&s).await;
        let book = book_named(&s, "book2").await;
        edit(&s, async |c| {
            let mut metadata = dao::book_metadata::find_by_id(c, &book.id).await?;
            metadata.tags = ["my-tag".to_owned()].into();
            dao::book_metadata::update(c, &metadata).await
        })
        .await;
        book_lifecycle::add_thumbnail_for_book(&s, uploaded_thumbnail(&book.id), MarkSelectedPreference::Yes)
            .await
            .unwrap();

        std::fs::remove_file(&path).unwrap();
        scan(&s, &library).await;
        assert_eq!(partition_books(&all_books(&s).await), (vec!["book1"], vec!["book2"]));
        write(&path, "2");
        scan(&s, &library).await;

        assert_eq!(all_series(&s).await.len(), 1);
        let books = all_books(&s).await;
        assert_eq!(partition_books(&books), (vec!["book1", "book2"], vec![]));
        let restored = &books[1];
        assert_ne!(restored.id, book.id);
        assert_eq!((restored.name.as_str(), restored.number), ("book2", 2));
        assert_eq!(restored.file_hash_koreader, "kohash");
        assert_eq!(status_of(&s, restored).await, MediaStatus::Ready);
        let metadata = dao::book_metadata::find_by_id(&mut conn(&s).await, &restored.id).await;
        assert_eq!(metadata.unwrap().tags, ["my-tag".to_owned()].into());
        let thumbnail = book_lifecycle::get_thumbnail(&s, &restored.id).await.unwrap().unwrap();
        assert_eq!((thumbnail.kind, thumbnail.file_size), (ThumbnailType::UserUploaded, 10));
    })
    .await;
}

#[tokio::test]
async fn given_deleted_series_when_restoring_all_files_then_series_and_books_keep_everything() {
    on_library(async |s, library, root| {
        write(&root.join("series/book1.cbz"), "1");
        write(&root.join("series/book2.cbz"), "2");
        scan(&s, &library).await;
        hash_all(&s).await;
        let series = all_series(&s).await.remove(0);
        edit(&s, async |c| {
            let mut metadata = dao::series_metadata::find_by_id(c, &series.id).await?;
            metadata.language = "en".into();
            dao::series_metadata::update(c, &metadata).await
        })
        .await;
        series_lifecycle::add_thumbnail_for_series(&s, uploaded_thumbnail(&series.id), MarkSelectedPreference::Yes)
            .await
            .unwrap();

        rename(&root.join("series"), &root.with_file_name("elsewhere"));
        scan(&s, &library).await;
        assert_eq!(partition_series(&all_series(&s).await), (vec![], vec!["series"]));
        rename(&root.with_file_name("elsewhere"), &root.join("series"));
        scan(&s, &library).await;

        let restored = all_series(&s).await;
        assert_eq!(partition_series(&restored), (vec!["series"], vec![]));
        assert_ne!(restored[0].id, series.id);
        let metadata = dao::series_metadata::find_by_id(&mut conn(&s).await, &restored[0].id).await;
        assert_eq!(metadata.unwrap().language, "en");
        let thumbnail = series_lifecycle::get_selected_thumbnail(&s, &restored[0].id).await;
        let thumbnail = thumbnail.unwrap().unwrap();
        assert_eq!((thumbnail.kind, thumbnail.file_size), (ThumbnailType::UserUploaded, 10));

        let books = all_books(&s).await;
        assert_eq!(partition_books(&books), (vec!["book1", "book2"], vec![]));
        for book in &books {
            assert_eq!(book.file_hash_koreader, "kohash");
            assert_eq!(status_of(&s, book).await, MediaStatus::Ready);
        }
    })
    .await;
}

// FileRename

async fn thumbnails_of(s: &Services, book: &Book, kind: ThumbnailType) -> usize {
    use dao::thumbnail::{ThumbnailOwner, find_all_by_owner_id_and_type};
    let mut c = conn(s).await;
    find_all_by_owner_id_and_type(&mut c, ThumbnailOwner::Book, &book.id, &[kind])
        .await
        .unwrap()
        .len()
}

async fn renamed_book_keeps_media_and_generated_thumbnails(same_directory_date: bool) {
    on_library(async |s, library, root| {
        let path = write(&root.join("series/book.cbz"), "content");
        write(&root.join("series/book2.cbz"), "2");
        let date = next_date();
        set_date(&root.join("series"), date);
        scan(&s, &library).await;
        hash_all(&s).await;
        let book = book_named(&s, "book").await;
        let generated = Thumbnail {
            kind: ThumbnailType::Generated,
            ..uploaded_thumbnail(&book.id)
        };
        let sidecar = Thumbnail {
            kind: ThumbnailType::Sidecar,
            thumbnail: None,
            url: Some(path_to_url(&write(&root.with_file_name("sidecar"), ""), false)),
            ..uploaded_thumbnail(&book.id)
        };
        for thumbnail in [generated, sidecar] {
            book_lifecycle::add_thumbnail_for_book(&s, thumbnail, MarkSelectedPreference::No)
                .await
                .unwrap();
        }

        rename(&path, &root.join("series/book3.cbz"));
        if same_directory_date {
            set_date(&root.join("series"), date);
        }
        scan(&s, &library).await;

        assert_eq!(all_series(&s).await.len(), 1);
        let books = all_books(&s).await;
        assert_eq!(partition_books(&books), (vec!["book2", "book3"], vec![]));
        let renamed = &books[1];
        assert_eq!((renamed.name.as_str(), renamed.number), ("book3", 2));
        assert_eq!(renamed.file_hash_koreader, "kohash");
        assert_eq!(status_of(&s, renamed).await, MediaStatus::Ready);
        assert_eq!(thumbnails_of(&s, renamed, ThumbnailType::Sidecar).await, 0);
        assert_eq!(thumbnails_of(&s, renamed, ThumbnailType::Generated).await, 1);
    })
    .await;
}

#[tokio::test]
async fn given_existing_series_when_renaming_1_file_then_media_and_generated_thumbnails_are_kept() {
    renamed_book_keeps_media_and_generated_thumbnails(false).await;
}

#[tokio::test]
async fn given_series_whose_modified_time_did_not_change_when_renaming_1_file_then_media_is_kept() {
    renamed_book_keeps_media_and_generated_thumbnails(true).await;
}

/// Scans, prepares, moves a book, and scans again. The book has the same content in both places.
async fn when_moving(
    from: &str,
    to: &str,
    prepare: impl AsyncFn(&Services, &Book),
    then: impl AsyncFn(&Services, &Book, &Book),
) {
    on_library(async |s, library, root| {
        let path = write(&root.join(from), "content");
        write(&root.join("series1/book1.cbz"), "1");
        write(&root.join("series2/book1.cbz"), "another");
        scan(&s, &library).await;
        hash_all(&s).await;
        let url = path_to_url(&path, false);
        let old = all_books(&s).await.into_iter().find(|b| b.url == url).unwrap();
        prepare(&s, &old).await;
        clear_tasks(&s).await;

        rename(&path, &root.join(to));
        scan(&s, &library).await;

        let books = all_books(&s).await;
        assert_eq!(all_series(&s).await.len(), 2);
        assert_eq!(books.len(), 3);
        assert!(books.iter().all(|b| b.deleted_date.is_none()));
        let url = path_to_url(&root.join(to), false);
        let new = books.iter().find(|b| b.url == url).unwrap();
        assert_ne!(new.id, old.id);
        then(&s, &old, new).await;
    })
    .await;
}

const RENAMED: (&str, &str) = ("series1/book.cbz", "series1/book3.cbz");
const MOVED: (&str, &str) = ("series1/book2.cbz", "series2/book2.cbz");

#[tokio::test]
async fn when_moving_or_renaming_1_file_then_media_is_kept() {
    for (from, to) in [RENAMED, MOVED] {
        when_moving(
            from,
            to,
            async |_, _| {},
            async |s, _, new| {
                assert_eq!(new.file_hash_koreader, "kohash");
                assert_eq!(status_of(s, new).await, MediaStatus::Ready);
                // and the counts of both series are right
                for series in all_series(s).await {
                    assert_eq!(series.book_count as usize, books_of(s, &series).await.len());
                }
            },
        )
        .await;
    }
}

#[tokio::test]
async fn when_moving_or_renaming_1_file_then_read_progress_is_kept() {
    for (from, to) in [RENAMED, MOVED] {
        when_moving(
            from,
            to,
            async |s, old| {
                let user = insert_user(s, "user").await;
                book_lifecycle::mark_read_progress_completed(s, &old.id, &user)
                    .await
                    .unwrap();
            },
            async |s, _, new| {
                let mut c = conn(s).await;
                let progress = dao::read_progress::find_all(&mut c).await.unwrap();
                assert_eq!(progress.len(), 1);
                assert_eq!(progress[0].book_id, new.id);
                assert!(progress[0].completed);
                let user_id = progress[0].user_id.clone();
                let series = dao::series_dto::find_by_id_or_null(&mut c, &new.series_id, &user_id).await;
                assert_eq!(series.unwrap().unwrap().books_read_count, 1);
            },
        )
        .await;
    }
}

#[tokio::test]
async fn when_moving_or_renaming_1_file_then_book_is_still_in_read_lists() {
    for (from, to) in [RENAMED, MOVED] {
        when_moving(
            from,
            to,
            async |s, old| {
                let mut read_list = ReadList::new("read list");
                read_list.book_ids.insert(0, old.id.clone());
                read_list_lifecycle::add_read_list(s, &read_list).await.unwrap();
            },
            async |s, _, new| {
                let context = SearchContext::empty();
                let mut c = conn(s).await;
                let found = dao::read_list::find_all_containing_book_id(&mut c, &new.id, &context).await;
                let found = found.unwrap();
                assert_eq!((found.len(), found[0].name.as_str()), (1, "read list"));
                assert_eq!(found[0].book_ids, [(0, new.id.clone())].into());
            },
        )
        .await;
    }
}

#[tokio::test]
async fn when_moving_or_renaming_1_file_with_locked_title_then_title_is_not_changed_nor_refreshed() {
    for (from, to) in [RENAMED, MOVED] {
        when_moving(
            from,
            to,
            async |s, old| {
                edit(s, async |c| {
                    let mut metadata = dao::book_metadata::find_by_id(c, &old.id).await?;
                    metadata.title = "Updated Title".into();
                    metadata.title_lock = true;
                    dao::book_metadata::update(c, &metadata).await
                })
                .await
            },
            async |s, _, new| {
                assert!(title_refreshes(s).await.is_empty());
                let metadata = dao::book_metadata::find_by_id(&mut conn(s).await, &new.id)
                    .await
                    .unwrap();
                assert_eq!((metadata.title.as_str(), metadata.title_lock), ("Updated Title", true));
            },
        )
        .await;
    }
}

#[tokio::test]
async fn when_moving_or_renaming_1_file_then_title_matches_the_filename_and_is_refreshed() {
    for ((from, to), title) in [(RENAMED, "book3"), (MOVED, "book2")] {
        when_moving(
            from,
            to,
            async |_, _| {},
            async |s, _, new| {
                // the numbers can also be refreshed after that, which replaces the task
                let is_refreshed =
                    |t: &Task| matches!(&t.kind, TaskKind::RefreshBookMetadata { book_id, .. } if *book_id == new.id);
                assert!(tasks(s).await.iter().any(is_refreshed));
                let metadata = dao::book_metadata::find_by_id(&mut conn(s).await, &new.id)
                    .await
                    .unwrap();
                assert_eq!(metadata.title, title);
            },
        )
        .await;
    }
}

async fn renaming_all_files_of_a_series_keeps_their_media(same_directory_date: bool) {
    on_library(async |s, library, root| {
        let path = write(&root.join("series1/book1.cbz"), "1");
        let date = next_date();
        set_date(&root.join("series1"), date);
        scan(&s, &library).await;
        hash_all(&s).await;
        let series = all_series(&s).await.remove(0);
        edit(&s, async |c| {
            let mut metadata = dao::series_metadata::find_by_id(c, &series.id).await?;
            metadata.summary = "Summary".into();
            dao::series_metadata::update(c, &metadata).await
        })
        .await;

        rename(&path, &root.join("series1/book2.cbz"));
        if same_directory_date {
            set_date(&root.join("series1"), date);
        }
        scan(&s, &library).await;

        let all = all_series(&s).await;
        assert_eq!((all.len(), &all[0].id), (1, &series.id));
        let books = all_books(&s).await;
        assert_eq!(partition_books(&books), (vec!["book2"], vec![]));
        assert_eq!(books[0].file_hash_koreader, "kohash");
        assert_eq!(status_of(&s, &books[0]).await, MediaStatus::Ready);
        let mut c = conn(&s).await;
        let metadata = dao::series_metadata::find_by_id(&mut c, &series.id).await.unwrap();
        assert_eq!(metadata.summary, "Summary");
        let metadata = dao::book_metadata::find_by_id(&mut c, &books[0].id).await.unwrap();
        assert_eq!(metadata.title, "book2");
    })
    .await;
}

#[tokio::test]
async fn given_series_when_renaming_all_files_in_its_folder_then_books_media_is_kept() {
    renaming_all_files_of_a_series_keeps_their_media(false).await;
}

#[tokio::test]
async fn given_series_whose_modified_time_did_not_change_when_renaming_all_files_then_books_media_is_kept() {
    renaming_all_files_of_a_series_keeps_their_media(true).await;
}

// RenameFolder

/// Renames `series1`, which has two books, to `series2`.
async fn when_renaming_folder(
    prepare: impl AsyncFn(&Services, &Series),
    then: impl AsyncFn(&Services, &Series, &Series),
) {
    on_library(async |s, library, root| {
        write(&root.join("series1/book1.cbz"), "1");
        write(&root.join("series1/book2.cbz"), "22");
        scan(&s, &library).await;
        hash_all(&s).await;
        let old = all_series(&s).await.remove(0);
        prepare(&s, &old).await;
        let mut events = s.events.subscribe();

        rename(&root.join("series1"), &root.join("series2"));
        scan(&s, &library).await;

        let series = all_series(&s).await;
        assert_eq!(partition_series(&series), (vec!["series2"], vec![]));
        let books = all_books(&s).await;
        assert_eq!(partition_books(&books), (vec!["book1", "book2"], vec![]));
        assert!(books.iter().all(|b| b.series_id == series[0].id));
        assert_eq!(series[0].book_count, 2);
        // published once everything is restored, so that the search index has the final state
        let kinds = kinds(&received(&mut events));
        assert_eq!(
            kinds,
            [
                "BookUpdated",
                "BookUpdated",
                "SeriesUpdated",
                "SeriesAdded",
                "BookAdded",
                "BookAdded",
                "BookDeleted",
                "BookDeleted",
                "SeriesDeleted",
                "LibraryScanned",
            ]
        );
        then(&s, &old, &series[0]).await;
    })
    .await;
}

#[tokio::test]
async fn given_series_when_renaming_folder_then_books_media_is_kept() {
    when_renaming_folder(
        async |_, _| {},
        async |s, _, _| {
            for book in all_books(s).await {
                assert_eq!(book.file_hash_koreader, "kohash");
                assert_eq!(status_of(s, &book).await, MediaStatus::Ready);
            }
        },
    )
    .await;
}

#[tokio::test]
async fn given_series_when_renaming_folder_then_read_progress_is_kept() {
    when_renaming_folder(
        async |s, old| {
            let user = insert_user(s, "user").await;
            series_lifecycle::mark_read_progress_completed(s, &old.id, &user)
                .await
                .unwrap();
        },
        async |s, _, new| {
            let mut c = conn(s).await;
            let progress = dao::read_progress::find_all(&mut c).await.unwrap();
            assert_eq!(progress.len(), 2);
            let user_id = &progress[0].user_id;
            let dto = dao::series_dto::find_by_id_or_null(&mut c, &new.id, user_id).await;
            assert_eq!(dto.unwrap().unwrap().books_read_count, 2);
        },
    )
    .await;
}

#[tokio::test]
async fn given_series_when_renaming_folder_then_series_is_still_in_collections() {
    when_renaming_folder(
        async |s, old| {
            let mut collection = SeriesCollection::new("collection");
            collection.series_ids.push(old.id.clone());
            series_collection_lifecycle::add_collection(s, &collection)
                .await
                .unwrap();
        },
        async |s, _, new| {
            let context = SearchContext::empty();
            let mut c = conn(s).await;
            let found = dao::series_collection::find_all_containing_series_id(&mut c, &new.id, &context).await;
            let found = found.unwrap();
            assert_eq!((found.len(), found[0].name.as_str()), (1, "collection"));
            assert_eq!(found[0].series_ids, std::slice::from_ref(&new.id));
        },
    )
    .await;
}

#[tokio::test]
async fn given_series_with_locked_title_when_renaming_folder_then_title_is_not_changed() {
    when_renaming_folder(
        async |s, old| {
            edit(s, async |c| {
                let mut metadata = dao::series_metadata::find_by_id(c, &old.id).await?;
                metadata.title = "Updated".into();
                metadata.title_lock = true;
                metadata.title_sort = "SortTitle".into();
                metadata.title_sort_lock = true;
                dao::series_metadata::update(c, &metadata).await
            })
            .await
        },
        async |s, _, new| {
            let metadata = dao::series_metadata::find_by_id(&mut conn(s).await, &new.id)
                .await
                .unwrap();
            assert_eq!((metadata.title.as_str(), metadata.title_lock), ("Updated", true));
            assert_eq!(
                (metadata.title_sort.as_str(), metadata.title_sort_lock),
                ("SortTitle", true)
            );
        },
    )
    .await;
}

#[tokio::test]
async fn given_series_when_renaming_folder_then_title_matches_the_folder_name() {
    when_renaming_folder(
        async |_, _| {},
        async |s, _, new| {
            let metadata = dao::series_metadata::find_by_id(&mut conn(s).await, &new.id)
                .await
                .unwrap();
            assert_eq!(
                (metadata.title.as_str(), metadata.title_sort.as_str()),
                ("series2", "series2")
            );
        },
    )
    .await;
}

// EmptyTrash

#[tokio::test]
async fn given_deleted_series_and_books_when_emptying_the_trash_then_they_are_permanently_removed() {
    on_library(async |s, library, root| {
        write(&root.join("series/book1.cbz"), "1");
        let book3 = write(&root.join("series/book3.cbz"), "3");
        write(&root.join("series2/book2.cbz"), "2");
        scan(&s, &library).await;
        std::fs::remove_file(book3).unwrap();
        std::fs::remove_dir_all(root.join("series2")).unwrap();
        scan(&s, &library).await;
        empty_trash(&s, &library).await.unwrap();

        assert_eq!(partition_series(&all_series(&s).await), (vec!["series"], vec![]));
        assert_eq!(partition_books(&all_books(&s).await), (vec!["book1"], vec![]));
    })
    .await;
}

#[tokio::test]
async fn given_series_with_books_when_emptying_the_trash_then_the_series_is_properly_sorted() {
    on_library(async |s, library, root| {
        for name in ["book1", "book2", "book3"] {
            write(&root.join(format!("series/{name}.cbz")), name);
        }
        scan(&s, &library).await;
        std::fs::remove_file(root.join("series/book1.cbz")).unwrap();
        scan(&s, &library).await;
        empty_trash(&s, &library).await.unwrap();

        let books = all_books(&s).await;
        let numbers: Vec<_> = books.iter().map(|b| (b.name.as_str(), b.number)).collect();
        assert_eq!(numbers, [("book2", 1), ("book3", 2)]);
        assert_eq!(all_series(&s).await[0].book_count, 2);
    })
    .await;
}

#[tokio::test]
async fn given_collection_and_read_list_with_deleted_elements_when_emptying_the_trash_then_they_are_deleted() {
    on_library(async |s, library, root| {
        for name in ["book1", "book2", "book3"] {
            write(&root.join(format!("series/{name}.cbz")), name);
        }
        scan(&s, &library).await;
        std::fs::remove_dir_all(root.join("series")).unwrap();
        scan(&s, &library).await;
        let mut collection = SeriesCollection::new("collection");
        collection.series_ids = all_series(&s).await.into_iter().map(|s| s.id).collect();
        let mut read_list = ReadList::new("readlist");
        read_list.book_ids = (0..).zip(all_books(&s).await.into_iter().map(|b| b.id)).collect();
        edit(&s, async |c| {
            dao::series_collection::insert(c, &collection).await?;
            dao::read_list::insert(c, &read_list).await
        })
        .await;

        empty_trash(&s, &library).await.unwrap();
        let (context, all) = (SearchContext::empty(), Pageable::unpaged());
        let mut c = conn(&s).await;
        let collections = dao::series_collection::find_all(&mut c, &context, &all, None, None).await;
        assert!(collections.unwrap().content.is_empty());
        let read_lists = dao::read_list::find_all(&mut c, &context, &all, None, None).await;
        assert!(read_lists.unwrap().content.is_empty());
    })
    .await;
}

// Cases which the original doesn't test

/// Only one of the deleted books can be restored for each new one.
#[tokio::test]
async fn given_copies_of_a_book_when_moving_them_then_each_one_is_restored_once() {
    on_library(async |s, library, root| {
        let user = insert_user(&s, "user").await;
        for name in ["a", "b"] {
            write(&root.join(format!("series/{name}.cbz")), "same");
        }
        scan(&s, &library).await;
        hash_all(&s).await;
        let book = book_named(&s, "b").await;
        book_lifecycle::mark_read_progress_completed(&s, &book.id, &user)
            .await
            .unwrap();
        rename(&root.join("series"), &root.join("moved"));
        scan(&s, &library).await;

        assert_eq!(partition_series(&all_series(&s).await), (vec!["moved"], vec![]));
        assert_eq!(partition_books(&all_books(&s).await), (vec!["a", "b"], vec![]));
        let progress = dao::read_progress::find_all(&mut conn(&s).await).await.unwrap();
        assert_eq!(progress.len(), 1);
    })
    .await;
}

/// The books of the series which is replaced are better than the oldest ones.
#[tokio::test]
async fn given_the_same_file_in_another_deleted_series_when_renaming_folder_then_read_progress_is_kept() {
    on_library(async |s, library, root| {
        let user = insert_user(&s, "user").await;
        // the oldest deleted book with the same content is in a series which is not the same
        write(&root.join("other/book1.cbz"), "1");
        write(&root.join("other/extra.cbz"), "extra");
        scan(&s, &library).await;
        write(&root.join("series1/book1.cbz"), "1");
        scan(&s, &library).await;
        hash_all(&s).await;
        let series1 = all_series(&s).await.into_iter().find(|s| s.name == "series1").unwrap();
        let book = books_of(&s, &series1).await.remove(0);
        book_lifecycle::mark_read_progress_completed(&s, &book.id, &user)
            .await
            .unwrap();
        std::fs::remove_dir_all(root.join("other")).unwrap();
        rename(&root.join("series1"), &root.join("series2"));
        scan(&s, &library).await;

        let restored = book_named(&s, "book1").await;
        let progress = dao::read_progress::find_all(&mut conn(&s).await).await.unwrap();
        assert_eq!(progress.len(), 1);
        assert_eq!(progress[0].book_id, restored.id);
    })
    .await;
}

#[tokio::test]
async fn given_a_book_moved_to_another_library_when_scanning_both_then_read_progress_is_kept() {
    on_all_databases(async |s, dir| {
        let library1 = insert_library(&s, &dir.join("library1")).await;
        let library2 = insert_library(&s, &dir.join("library2")).await;
        let user = insert_user(&s, "user").await;
        write(&dir.join("library1/series/book.cbz"), "1");
        scan(&s, &library1).await;
        hash_all(&s).await;
        let book = book_named(&s, "book").await;
        book_lifecycle::mark_read_progress_completed(&s, &book.id, &user)
            .await
            .unwrap();
        rename(&dir.join("library1/series"), &dir.join("library2/series"));
        scan(&s, &library1).await;
        scan(&s, &library2).await;

        let restored = book_named(&s, "book").await;
        assert_eq!(restored.library_id, library2.id);
        let progress = dao::read_progress::find_all(&mut conn(&s).await).await.unwrap();
        assert_eq!((progress.len(), &progress[0].book_id), (1, &restored.id));
    })
    .await;
}

/// The server was stopped before the end of a scan.
#[tokio::test]
async fn given_an_interrupted_scan_when_scanning_again_then_books_are_sorted() {
    on_library(async |s, library, root| {
        write(&root.join("series/book1.cbz"), "1");
        write(&root.join("series/book2.cbz"), "2");
        scan(&s, &library).await;
        edit(&s, async |c| {
            for mut book in dao::book::find_all(c).await? {
                book.number = 0;
                dao::book::update(c, &book).await?;
            }
            Ok(())
        })
        .await;
        clear_tasks(&s).await;
        scan(&s, &library).await;
        let numbers: Vec<_> = all_books(&s).await.iter().map(|b| b.number).collect();
        assert_eq!(numbers, [1, 2]);
        let is_refresh = |t: &Task| matches!(t.kind, TaskKind::RefreshSeriesMetadata { .. });
        assert!(tasks(&s).await.iter().any(is_refresh));
    })
    .await;
}

#[tokio::test]
async fn deep_scans_find_changes_when_the_date_of_the_directory_is_the_same() {
    on_library(async |s, library, root| {
        write(&root.join("series/book1.cbz"), "1");
        let date = next_date();
        set_date(&root.join("series"), date);
        scan(&s, &library).await;
        write(&root.join("series/book2.cbz"), "2");
        set_date(&root.join("series"), date);
        scan(&s, &library).await;
        assert_eq!(all_books(&s).await.len(), 1);
        scan_root_folder(&s, &library, true).await.unwrap();
        assert_eq!(all_books(&s).await.len(), 2);
    })
    .await;
}

#[tokio::test]
async fn sidecars_which_change_refresh_their_book_or_series() {
    on_library(async |s, library, root| {
        write(&root.join("series/book1.cbz"), "1");
        let images = [root.join("series/cover.png"), root.join("series/book1.png")];
        for image in &images {
            write(image, png(1, 1));
        }
        let json = write(&root.join("series/series.json"), "{}");
        scan(&s, &library).await;
        let refreshed = async || {
            let kinds = tasks(&s).await.into_iter().map(|t| t.kind.simple_type());
            let kinds = sorted(kinds.filter(|k| k.contains("Artwork") || *k == "RefreshSeriesMetadata"));
            clear_tasks(&s).await;
            kinds
        };
        let all = [
            "RefreshBookLocalArtwork",
            "RefreshSeriesLocalArtwork",
            "RefreshSeriesMetadata",
        ];
        assert_eq!(refreshed().await, all);
        assert_eq!(dao::sidecar::find_all(&mut conn(&s).await).await.unwrap().len(), 3);

        scan(&s, &library).await;
        assert!(refreshed().await.is_empty());
        set_date(&images[1], next_date());
        scan(&s, &library).await;
        assert_eq!(refreshed().await, ["RefreshBookLocalArtwork"]);
        std::fs::remove_file(&json).unwrap();
        scan(&s, &library).await;
        assert_eq!(dao::sidecar::find_all(&mut conn(&s).await).await.unwrap().len(), 2);
    })
    .await;
}

#[tokio::test]
async fn deleting_a_library_deletes_everything_in_it() {
    on_library(async |s, library, root| {
        write(&root.join("series/book1.cbz"), "1");
        write(&root.join("series/cover.png"), png(1, 1));
        scan(&s, &library).await;
        library_lifecycle::delete_library(&s, &library).await.unwrap();
        let mut c = conn(&s).await;
        assert_eq!(dao::library::count(&mut c).await.unwrap(), 0);
        assert_eq!(dao::series::count(&mut c).await.unwrap(), 0);
        assert_eq!(dao::book::count(&mut c).await.unwrap(), 0);
        assert!(dao::sidecar::find_all(&mut c).await.unwrap().is_empty());
        drop(c);
        // the files are still there
        assert!(root.join("series/book1.cbz").exists());
    })
    .await;
}

/// With the original, the read progress of `b` would be deleted with its series.
#[tokio::test]
async fn given_copies_in_several_deleted_series_when_restoring_then_the_same_name_is_best_and_nothing_is_lost() {
    on_library(async |s, library, root| {
        let user = insert_user(&s, "user").await;
        for path in ["one/a", "one/other", "two/b"] {
            let content = if path == "one/other" { "other" } else { "same" };
            write(&root.join(format!("{path}.cbz")), content);
        }
        scan(&s, &library).await;
        hash_all(&s).await;
        for name in ["a", "b"] {
            let book = book_named(&s, name).await;
            book_lifecycle::mark_read_progress_completed(&s, &book.id, &user)
                .await
                .unwrap();
        }
        // the content is the one of the whole series `two`, but the name is the one of a book of `one`
        std::fs::remove_dir_all(root.join("one")).unwrap();
        std::fs::remove_dir_all(root.join("two")).unwrap();
        write(&root.join("new/a.cbz"), "same");
        scan(&s, &library).await;

        let books = all_books(&s).await;
        assert_eq!(partition_books(&books), (vec!["a"], vec!["b", "other"]));
        let progress = dao::read_progress::find_all(&mut conn(&s).await).await.unwrap();
        let read: Vec<_> = progress.iter().map(|p| p.book_id.clone()).collect();
        let expected = books.iter().filter(|b| b.name != "other").map(|b| b.id.clone());
        assert_eq!(sorted(read), sorted(expected));
    })
    .await;
}

#[tokio::test]
async fn given_a_copy_of_a_book_when_its_series_is_renamed_at_the_same_time_then_the_series_is_restored() {
    on_library(async |s, library, root| {
        // `kept` has the same content as the first book of the series, and loses it
        for (path, content) in [
            ("older/x", "1"),
            ("older/y", "2"),
            ("renamed/1", "1"),
            ("renamed/2", "2"),
            ("kept/gone", "1"),
            ("kept/stays", "3"),
        ] {
            write(&root.join(format!("{path}.cbz")), content);
        }
        scan(&s, &library).await;
        hash_all(&s).await;
        let old = all_series(&s).await.into_iter().find(|s| s.name == "renamed").unwrap();
        let mut collection = SeriesCollection::new("collection");
        collection.series_ids.push(old.id.clone());
        series_collection_lifecycle::add_collection(&s, &collection)
            .await
            .unwrap();

        std::fs::remove_dir_all(root.join("older")).unwrap();
        std::fs::remove_file(root.join("kept/gone.cbz")).unwrap();
        write(&root.join("kept/copy.cbz"), "1");
        rename(&root.join("renamed"), &root.join("zzz new name"));
        scan(&s, &library).await;

        let series = all_series(&s).await;
        assert_eq!(partition_series(&series), (vec!["kept", "zzz new name"], vec!["older"]));
        let new = series.iter().find(|s| s.name == "zzz new name").unwrap();
        let mut c = conn(&s).await;
        let found = dao::series_collection::find_by_name_or_null(&mut c, "collection").await;
        assert_eq!(found.unwrap().unwrap().series_ids, std::slice::from_ref(&new.id));
    })
    .await;
}

// Drives which fail

async fn empty_trash_after_scan(s: &Services, library: &mut Library) {
    library.empty_trash_after_scan = true;
    edit(s, async |c| dao::library::update(c, library).await).await;
}

/// Without hashes, a file is the same if its address, size, and date are.
#[tokio::test]
async fn given_books_without_hash_when_the_drive_is_back_then_they_are_restored() {
    on_library(async |s, mut library, root| {
        empty_trash_after_scan(&s, &mut library).await;
        let user = insert_user(&s, "user").await;
        for name in ["series/book1", "series/book2", "other/book3"] {
            write(&root.join(format!("{name}.cbz")), "same size");
        }
        scan(&s, &library).await;
        for book in all_books(&s).await {
            assert!(book.file_hash.is_empty());
            book_lifecycle::mark_read_progress_completed(&s, &book.id, &user)
                .await
                .unwrap();
        }
        let mut metadata = {
            let series = all_series(&s).await;
            let id = &series.iter().find(|s| s.name == "series").unwrap().id;
            dao::series_metadata::find_by_id(&mut conn(&s).await, id).await.unwrap()
        };
        metadata.summary = "written by a user".to_owned();
        edit(&s, async |c| dao::series_metadata::update(c, &metadata).await).await;

        let moved = root.with_file_name("moved");
        rename(&root, &moved);
        std::fs::create_dir(&root).unwrap();
        scan(&s, &library).await;
        assert_eq!(partition_books(&all_books(&s).await).0.len(), 0);
        std::fs::remove_dir(&root).unwrap();
        rename(&moved, &root);
        // this one is not the same anymore
        write(&root.join("other/book3.cbz"), "SAME SIZE");
        scan(&s, &library).await;

        assert_eq!(
            partition_books(&all_books(&s).await),
            (vec!["book1", "book2", "book3"], vec![])
        );
        let progress = dao::read_progress::find_all(&mut conn(&s).await).await.unwrap();
        let expected = [book_named(&s, "book1").await.id, book_named(&s, "book2").await.id];
        assert_eq!(sorted(progress.into_iter().map(|p| p.book_id)), sorted(expected));
        let series = all_series(&s).await;
        assert_eq!(partition_series(&series), (vec!["other", "series"], vec![]));
        let restored = dao::series_metadata::find_by_id(&mut conn(&s).await, &series[1].id).await;
        assert_eq!(restored.unwrap().summary, "written by a user");
        // nothing was read for that
        assert!(all_books(&s).await.iter().all(|b| b.file_hash.is_empty()));
    })
    .await;
}

#[tokio::test]
async fn given_a_directory_which_can_not_be_read_when_scanning_then_its_books_are_kept() {
    on_library(async |s, mut library, root| {
        empty_trash_after_scan(&s, &mut library).await;
        for name in ["local/book1", "local/book2", "nas/a/book3", "nas/book4", "nas2/book5"] {
            write(&root.join(format!("{name}.cbz")), name);
        }
        scan(&s, &library).await;
        let ids = async || sorted(all_books(&s).await.into_iter().map(|b| b.id));
        let before = ids().await;

        // a link which fails to open is like a drive which fails, also for root
        let (nas, moved) = (root.join("nas"), root.with_file_name("moved"));
        rename(&nas, &moved);
        std::os::unix::fs::symlink("x".repeat(300), &nas).unwrap();
        std::fs::remove_file(root.join("local/book2.cbz")).unwrap();
        std::fs::remove_dir_all(root.join("nas2")).unwrap();
        set_date(&root.join("local"), next_date());
        scan(&s, &library).await;
        // the trash is not emptied
        assert_eq!(
            partition_books(&all_books(&s).await),
            (vec!["book1", "book3", "book4"], vec!["book2", "book5"])
        );
        assert_eq!(
            partition_series(&all_series(&s).await),
            (vec!["a", "local", "nas"], vec!["nas2"])
        );

        std::fs::remove_file(&nas).unwrap();
        rename(&moved, &nas);
        scan(&s, &library).await;
        assert_eq!(
            partition_books(&all_books(&s).await),
            (vec!["book1", "book3", "book4"], vec![])
        );
        assert!(ids().await.iter().all(|id| before.contains(id)));
    })
    .await;
}

/// Like `lost+found` at the root of a disk.
#[tokio::test]
async fn given_a_directory_without_books_which_can_not_be_read_when_scanning_then_the_trash_is_emptied() {
    on_library(async |s, mut library, root| {
        empty_trash_after_scan(&s, &mut library).await;
        write(&root.join("series/book1.cbz"), "1");
        let deleted = write(&root.join("series/book2.cbz"), "2");
        // the start of the name is not enough
        write(&root.join("lost+found2/book3.cbz"), "3");
        std::os::unix::fs::symlink("x".repeat(300), root.join("lost+found")).unwrap();
        scan(&s, &library).await;
        std::fs::remove_file(deleted).unwrap();
        set_date(&root.join("series"), next_date());
        scan(&s, &library).await;
        assert_eq!(partition_books(&all_books(&s).await), (vec!["book1", "book3"], vec![]));
    })
    .await;
}

/// Without hashes, Komga adds a book again each time its drive is back.
#[tokio::test]
async fn given_a_book_without_hash_which_was_deleted_twice_when_restoring_then_the_last_one_is_used() {
    on_library(async |s, library, root| {
        let user = insert_user(&s, "user").await;
        let path = write(&root.join("series/book1.cbz"), "1");
        let delete = async || {
            let moved = root.with_file_name("moved");
            rename(&root, &moved);
            std::fs::create_dir(&root).unwrap();
            scan(&s, &library).await;
            std::fs::remove_dir(&root).unwrap();
            rename(&moved, &root);
        };
        scan(&s, &library).await;
        delete().await;
        set_date(&path, next_date());
        scan(&s, &library).await;
        let last = book_named(&s, "book1").await;
        book_lifecycle::mark_read_progress_completed(&s, &last.id, &user)
            .await
            .unwrap();
        for mut book in all_books(&s).await {
            book.file_last_modified = last.file_last_modified;
            edit(&s, async |c| dao::book::update(c, &book).await).await;
        }
        assert_eq!(all_books(&s).await.len(), 2);

        delete().await;
        scan(&s, &library).await;
        let progress = dao::read_progress::find_all(&mut conn(&s).await).await.unwrap();
        assert_eq!(progress[0].book_id, book_named(&s, "book1").await.id);
    })
    .await;
}
