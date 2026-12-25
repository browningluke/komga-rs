use super::*;
use dao::book::*;

fn same_dates(b: &Book, from: &Book) -> Book {
    Book {
        created_date: from.created_date,
        last_modified_date: from.last_modified_date,
        ..b.clone()
    }
}

fn names(books: Vec<Book>) -> Vec<String> {
    sorted(books.into_iter().map(|b| b.name))
}

#[tokio::test]
async fn insert_and_update() {
    on_all_databases(async |c| {
        let (_, series) = setup(c).await;
        let book = Book {
            file_size: 3_000_000_000,
            file_hash: "abc".into(),
            file_hash_koreader: "def".into(),
            number: 4,
            deleted_date: Some(date("2021-02-03T04:05:06.123456")),
            oneshot: true,
            ..make_book("Book", &series)
        };
        insert(c, &book).await.unwrap();
        let created = find_by_id_or_null(c, &book.id).await.unwrap().unwrap();
        assert_close(created.created_date, now());
        assert_eq!(created, same_dates(&book, &created));

        let updated = Book {
            name: "Updated".into(),
            url: "file:/updated".into(),
            file_last_modified: date("2022-01-01T00:00:00"),
            file_size: 5,
            file_hash: "ghi".into(),
            file_hash_koreader: "jkl".into(),
            number: 5,
            deleted_date: None,
            oneshot: false,
            ..created.clone()
        };
        update_all(c, std::slice::from_ref(&updated)).await.unwrap();
        let modified = find_by_id_or_null(c, &book.id).await.unwrap().unwrap();
        assert_close(modified.last_modified_date, now());
        assert_ne!(modified.last_modified_date, created.last_modified_date);
        assert_eq!(modified, same_dates(&updated, &modified));
        assert!(find_by_id_or_null(c, "128742").await.unwrap().is_none());
    })
    .await;
}

#[tokio::test]
async fn find() {
    on_all_databases(async |c| {
        let (library, series, books) = setup_books::<2>(c).await;
        let deleted = Book {
            deleted_date: Some(now()),
            file_size: 10,
            file_hash: "hash".into(),
            file_hash_koreader: "koreader".into(),
            ..make_book("deleted", &series)
        };
        insert(c, &deleted).await.unwrap();
        let (library_id, series_id) = (library.id.as_str(), series.id.as_str());
        assert_eq!(find_all(c).await.unwrap().len(), 3);
        assert_eq!(count(c).await.unwrap(), 3);
        assert_eq!(find_all_by_series_id(c, series_id).await.unwrap().len(), 3);
        assert_eq!(
            find_all_by_series_ids(c, &ids(&[series_id, "x"])).await.unwrap().len(),
            3
        );
        assert!(find_all_by_series_ids(c, &[]).await.unwrap().is_empty());
        assert_eq!(find_all_ids_by_library_id(c, library_id).await.unwrap().len(), 3);
        assert_eq!(find_all_ids_by_series_id(c, series_id).await.unwrap().len(), 3);
        assert_eq!(
            get_library_id_or_null(c, &books[0].id).await.unwrap().as_deref(),
            Some(library_id)
        );
        assert_eq!(
            get_series_id_or_null(c, &books[0].id).await.unwrap().as_deref(),
            Some(series_id)
        );
        assert_eq!(get_series_id_or_null(c, "x").await.unwrap(), None);
        assert!(exists_by_id(c, &books[0].id).await.unwrap());
        assert!(!exists_by_id(c, "x").await.unwrap());

        assert_eq!(names(find_all_deleted_by_file_size(c, 10).await.unwrap()), ["deleted"]);
        assert!(find_all_deleted_by_file_size(c, 0).await.unwrap().is_empty());
        let urls = [books[0].url.clone()];
        let not_in = find_all_not_deleted_by_library_id_and_url_not_in(c, library_id, &urls)
            .await
            .unwrap();
        assert_eq!(names(not_in), ["book2"]);
        let by_url = find_not_deleted_by_library_id_and_url_or_null;
        assert_eq!(
            by_url(c, library_id, &books[1].url).await.unwrap().unwrap().id,
            books[1].id
        );
        assert!(by_url(c, library_id, &deleted.url).await.unwrap().is_none());

        let expected = sorted(books.iter().map(|b| b.id.clone()));
        let empty = find_all_ids_by_library_id_and_with_empty_hash(c, library_id)
            .await
            .unwrap();
        assert_eq!(sorted(empty), expected);
        let empty = find_all_ids_by_library_id_and_with_empty_hash_koreader(c, library_id)
            .await
            .unwrap();
        assert_eq!(sorted(empty), expected);

        assert_eq!(sorted(find_all_ids_not_deleted(c).await.unwrap()), expected);
        // the precision depends on the database
        let found = find_by_id_or_null(c, &deleted.id).await.unwrap().unwrap();
        assert_eq!(
            find_all_deleted(c).await.unwrap(),
            [DeletedBook {
                id: deleted.id.clone(),
                name: "deleted".into(),
                series_id: deleted.series_id.clone(),
                file_size: 10,
                file_hash: deleted.file_hash.clone(),
                url: deleted.url.clone(),
                file_last_modified: found.file_last_modified,
                is_series_deleted: false,
            }]
        );
        assert_eq!(
            names(find_all_by_hash_koreader(c, "koreader").await.unwrap()),
            ["deleted"]
        );

        assert_eq!(
            count_grouped_by_library_id(c).await.unwrap(),
            [(library.id.clone(), 3)].into()
        );
        assert_eq!(
            get_filesize_grouped_by_library_id(c).await.unwrap(),
            [(library.id.clone(), 10)].into()
        );
    })
    .await;
}

#[tokio::test]
async fn first_last_and_unread() {
    on_all_databases(async |c| {
        let (_, series, books) = setup_books::<3>(c).await;
        insert_metadata(c, &books).await;
        let user = KomgaUser::new("user@example.org", "");
        dao::komga_user::insert(c, &user).await.unwrap();
        let id = series.id.as_str();
        assert_eq!(
            find_first_id_in_series_or_null(c, id).await.unwrap().as_ref(),
            Some(&books[0].id)
        );
        assert_eq!(
            find_last_id_in_series_or_null(c, id).await.unwrap().as_ref(),
            Some(&books[2].id)
        );
        assert_eq!(find_last_id_in_series_or_null(c, "x").await.unwrap(), None);

        for (i, completed) in [(0, true), (1, false)] {
            let progress = ReadProgress::new(&books[i].id, &user.id, 1, completed);
            dao::read_progress::save(c, &progress).await.unwrap();
        }
        let unread = find_first_unread_id_in_series_or_null;
        assert_eq!(unread(c, id, &user.id).await.unwrap().as_ref(), Some(&books[1].id));
        assert_eq!(unread(c, id, "other").await.unwrap().as_ref(), Some(&books[0].id));
    })
    .await;
}

#[tokio::test]
async fn find_by_media_type() {
    on_all_databases(async |c| {
        let (library, _, mut books) = setup_books::<3>(c).await;
        books[1].url = "file:/library/book2.zip".into();
        update(c, &books[1]).await.unwrap();
        for (book, media_type) in books
            .iter()
            .zip(["application/zip", "application/zip", "application/pdf"])
        {
            let media = Media {
                book_id: book.id.clone(),
                media_type: Some(media_type.into()),
                ..Media::default()
            };
            dao::media::insert(c, &media).await.unwrap();
        }
        let id = library.id.as_str();
        let found = find_all_by_library_id_and_media_types(c, id, &["application/pdf", "x"])
            .await
            .unwrap();
        assert_eq!(names(found), ["book3"]);
        let found = find_all_by_library_id_and_mismatched_extension(c, id, "application/zip", "cbz")
            .await
            .unwrap();
        assert_eq!(names(found), ["book2"]);
    })
    .await;
}

#[tokio::test]
async fn delete_books() {
    on_all_databases(async |c| {
        let (_, _, books) = setup_books::<4>(c).await;
        delete(c, &books[0].id).await.unwrap();
        delete_by_ids(c, &[books[1].id.clone(), books[2].id.clone()])
            .await
            .unwrap();
        assert_eq!(names(find_all(c).await.unwrap()), ["book4"]);
        delete_all(c).await.unwrap();
        assert_eq!(count(c).await.unwrap(), 0);
    })
    .await;
}

/// More values than what a single statement can have.
#[tokio::test]
async fn many_values() {
    on_all_databases(async |c| {
        let (_, series) = setup(c).await;
        let books: Vec<Book> = (0..3000).map(|i| make_book(&i.to_string(), &series)).collect();
        insert_all(c, &books).await.unwrap();
        assert_eq!(count(c).await.unwrap(), 3000);
        let mut unknown: Vec<String> = (0..70_000).map(|i| format!("unknown{i}")).collect();
        dao::read_progress::delete_by_book_ids(c, &unknown).await.unwrap();
        unknown.extend(books[1..].iter().map(|b| b.id.clone()));
        delete_by_ids(c, &unknown).await.unwrap();
        assert_eq!(names(find_all(c).await.unwrap()), ["0"]);
    })
    .await;
}

#[tokio::test]
async fn soft_delete_and_unsorted() {
    on_all_databases(async |c| {
        let (library, series, mut books) = setup_books::<3>(c).await;
        assert!(
            find_all_series_ids_with_unsorted_books(c, &library.id)
                .await
                .unwrap()
                .is_empty()
        );
        books[1].number = 0;
        update(c, &books[1]).await.unwrap();
        let unsorted = find_all_series_ids_with_unsorted_books(c, &library.id).await.unwrap();
        assert_eq!(unsorted, std::slice::from_ref(&series.id));

        let deleted_date = date("2024-01-02T03:04:05");
        soft_delete(c, &[books[0].id.clone(), books[2].id.clone()], deleted_date)
            .await
            .unwrap();
        for (book, expected) in books.iter().zip([Some(deleted_date), None, Some(deleted_date)]) {
            let found = find_by_id_or_null(c, &book.id).await.unwrap().unwrap();
            assert_eq!(found.deleted_date, expected);
        }
    })
    .await;
}

#[tokio::test]
async fn find_to_analyze() {
    on_all_databases(async |c| {
        let (library, series, books) = setup_books::<4>(c).await;
        for (book, status) in books.iter().zip([
            MediaStatus::Outdated,
            MediaStatus::Ready,
            MediaStatus::Unknown,
            MediaStatus::Error,
        ]) {
            let media = Media {
                book_id: book.id.clone(),
                status,
                ..Media::default()
            };
            dao::media::insert(c, &media).await.unwrap();
        }
        let expected = [&books[0], &books[2]].map(|b| (b.id.clone(), series.id.clone()));
        assert_eq!(find_all_ids_to_analyze(c, &library.id).await.unwrap(), expected);
        assert!(find_all_ids_to_analyze(c, "x").await.unwrap().is_empty());
    })
    .await;
}
