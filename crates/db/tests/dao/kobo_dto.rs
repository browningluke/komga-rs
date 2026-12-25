//! Tests of `KoboDtoDao.kt` and `ReadProgressDtoDao.kt`.
use super::*;
use dao::read_progress_dto::{find_progress_by_read_list, find_progress_v2_by_series};

#[tokio::test]
async fn kobo_metadata() {
    on_all_databases(async |c| {
        let library = create_library(c, "library").await;
        let series = create_series(c, make_series("Series", &library)).await;
        update_series_metadata(c, &series, |m| {
            m.language = "fr-FR".into();
            m.publisher = "P".into();
        })
        .await;
        let full = Book {
            file_size: 100,
            ..make_book("full", &series)
        };
        let one_shot = Book {
            oneshot: true,
            ..make_book("oneshot", &series)
        };
        add_books(c, &series, &[full.clone(), one_shot.clone()]).await;
        update_book_metadata(c, &full, |m| {
            m.summary = "s".into();
            m.isbn = "978".into();
            m.number = "2.5".into();
            m.number_sort = 2.5;
            m.release_date = "1999-05-12".parse().ok();
            m.authors = vec![Author::new("Bob", "writer"), Author::new("Al", "inker")];
        })
        .await;
        let extension = MediaExtensionEpub {
            is_fixed_layout: true,
            ..MediaExtensionEpub::default()
        };
        let media = Media {
            book_id: full.id.clone(),
            extension: Some(MediaExtension::Epub(Box::new(extension))),
            epub_is_kepub: true,
            ..Media::default()
        };
        dao::media::update(c, &media).await.unwrap();
        let owner = dao::thumbnail::ThumbnailOwner::Book;
        for selected in [false, true] {
            let thumbnail = Thumbnail {
                id: format!("thumbnail_{selected}"),
                selected,
                ..Thumbnail::new(
                    &full.id,
                    ThumbnailType::Generated,
                    "",
                    Dimension { width: 1, height: 1 },
                )
            };
            dao::thumbnail::insert(c, owner, &thumbnail).await.unwrap();
        }
        let projection = BookProjection {
            book_id: full.id.clone(),
            profile: KEPUB_DEFAULT.into(),
            file_size: 120,
            created_date: now(),
            last_modified_date: now(),
        };
        dao::book_projection::save(c, &projection).await.unwrap();

        let ids = [full.id.clone(), one_shot.id.clone(), "x".into()];
        let found = dao::kobo_dto::find_book_metadata_by_ids(c, &ids).await.unwrap();
        assert_eq!(found.len(), 2);
        let get = |id: &str| found.iter().find(|b| b.entitlement_id == id).unwrap();
        let book = get(&full.id);
        assert_eq!(book.contributors, ["Bob", "Al"]);
        assert_eq!(book.cover_image_id.as_deref(), Some("thumbnail_true"));
        assert_eq!(
            (book.description.as_deref(), book.isbn.as_deref()),
            (Some("s"), Some("978"))
        );
        assert_eq!(
            (book.language.as_str(), book.publisher.as_ref().unwrap().name.as_str()),
            ("fr", "P")
        );
        assert_eq!(book.publication_date.unwrap().naive_utc(), date("1999-05-12T00:00:00"));
        let s = book.series.as_ref().unwrap();
        assert_eq!(
            (&s.id, s.name.as_str(), s.number.as_str(), s.number_float),
            (&series.id, "Series", "2.5", 2.5)
        );
        assert!(book.is_kepub && book.is_pre_paginated);
        assert_eq!(book.file_size, 100);
        assert_eq!(
            book.extra_file_sizes,
            [(KEPUB_DEFAULT.to_string(), 120), ("default".to_string(), 100)].into()
        );

        let book = get(&one_shot.id);
        assert_eq!((&book.series, &book.isbn, &book.cover_image_id), (&None, &None, &None));
        assert_eq!(book.description.as_deref(), Some(" "));
        assert_close(book.publication_date.unwrap().naive_utc(), now());
        assert!(!book.is_kepub && !book.is_pre_paginated);

        update_series_metadata(c, &series, |m| m.language = "".into()).await;
        let found = dao::kobo_dto::find_book_metadata_by_ids(c, &ids[..1]).await.unwrap();
        assert_eq!(found[0].language, "en");
    })
    .await;
}

#[tokio::test]
async fn read_progress() {
    on_all_databases(async |c| {
        let library = create_library(c, "library").await;
        let series = create_series(c, make_series("Series", &library)).await;
        let books: Vec<Book> = (1..=4)
            .map(|i| Book {
                number: i,
                ..make_book(&i.to_string(), &series)
            })
            .collect();
        add_books(c, &series, &books).await;
        update_book_metadata(c, &books[1], |m| m.number_sort = 2.5).await;
        let user = create_user(c, KomgaUser::new("user@example.org", "")).await;
        let list = ReadList {
            book_ids: [(3, 0), (5, 1), (6, 3), (9, 2)]
                .map(|(n, i)| (n, books[i as usize].id.clone()))
                .into(),
            ..ReadList::new("list")
        };
        dao::read_list::insert(c, &list).await.unwrap();

        let v2 = find_progress_v2_by_series(c, &series.id, &user.id).await.unwrap();
        assert_eq!((v2.books_count, v2.books_unread_count), (4, 4));
        assert_eq!((v2.last_read_continuous_number_sort, v2.max_number_sort), (0.0, 4.0));

        for (i, completed) in [(0, true), (1, true), (2, false), (3, true)] {
            read(c, &books[i], &user, completed).await;
        }
        let v2 = find_progress_v2_by_series(c, &series.id, &user.id).await.unwrap();
        let counts = [
            v2.books_count,
            v2.books_read_count,
            v2.books_unread_count,
            v2.books_in_progress_count,
        ];
        assert_eq!(counts, [4, 3, 0, 1]);
        assert_eq!((v2.last_read_continuous_number_sort, v2.max_number_sort), (2.5, 4.0));
        let v1 = find_progress_by_read_list(c, &list.id, &user.id).await.unwrap();
        let counts = [
            v1.books_count,
            v1.books_read_count,
            v1.books_unread_count,
            v1.books_in_progress_count,
        ];
        assert_eq!((counts, v1.last_read_continuous_index), ([4, 3, 0, 1], 3));

        let other = find_progress_by_read_list(c, &list.id, "other").await.unwrap();
        assert_eq!((other.books_unread_count, other.last_read_continuous_index), (4, 0));
        let none = find_progress_v2_by_series(c, "x", &user.id).await.unwrap();
        assert_eq!((none.books_count, none.max_number_sort), (0, 0.0));
        let none = find_progress_by_read_list(c, "x", &user.id).await.unwrap();
        assert_eq!((none.books_count, none.last_read_continuous_index), (0, 0));
    })
    .await;
}
