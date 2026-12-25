//! Ports `BookDtoDaoTest.kt`. The search itself is tested with the index, here the ids are already found.
use super::*;
use dao::book_dto::*;
use komga_core::dto::BookDto;
use komga_core::page::{Page, Pageable};
use komga_core::search::{BookCondition, SearchContext};

fn names(page: &Page<BookDto>) -> Vec<&str> {
    page.content.iter().map(|b| b.name.as_str()).collect()
}

async fn setup_series(c: &mut Conn) -> (Library, Series, KomgaUser) {
    let library = create_library(c, "library").await;
    let series = create_series(c, make_series("Series", &library)).await;
    let user = create_user(c, KomgaUser::new("user@example.org", "")).await;
    (library, series, user)
}

/// 1 is in progress, 2 is read, 3 is unread.
async fn setup_progress(c: &mut Conn) -> (Library, Series, KomgaUser, Vec<Book>) {
    let (library, series, user) = setup_series(c).await;
    let books: Vec<Book> = (1..=3)
        .map(|i| Book {
            number: i,
            ..make_book(&i.to_string(), &series)
        })
        .collect();
    add_books(c, &series, &books).await;
    read(c, &books[0], &user, false).await;
    read(c, &books[1], &user, true).await;
    (library, series, user, books)
}

#[tokio::test]
async fn all_fields() {
    on_all_databases(async |c| {
        let (library, series, user) = setup_series(c).await;
        let book = Book {
            number: 2,
            file_size: 73107,
            file_hash: "hash".into(),
            deleted_date: Some(now()),
            oneshot: true,
            url: "file:/library/%C3%89t%C3%A9%201.epub".into(),
            ..make_book("Book", &series)
        };
        add_books(c, &series, std::slice::from_ref(&book)).await;
        let media = Media {
            book_id: book.id.clone(),
            status: MediaStatus::Ready,
            media_type: Some("application/epub+zip".into()),
            page_count: 0,
            comment: Some("ERR_1001".into()),
            epub_divina_compatible: true,
            epub_is_kepub: true,
            ..Media::default()
        };
        dao::media::update(c, &media).await.unwrap();
        update_book_metadata(c, &book, |m| {
            m.title = "Ünï".into();
            m.summary = "summary".into();
            m.number = "2.5".into();
            m.number_sort = 2.5;
            m.release_date = "1999-05-12".parse().ok();
            m.authors = vec![Author::new("Bob", "writer"), Author::new("Al", "inker")];
            m.notable_entities = vec![NotableEntity::new("team", "X")];
            m.tags = tags(&["b", "a"]);
            m.isbn = "9782413016878".into();
            m.links = vec![WebLink {
                label: "l".into(),
                url: "https://example.org".into(),
            }];
            m.title_lock = true;
            m.number_sort_lock = true;
            m.authors_lock = true;
            m.tags_lock = true;
            m.links_lock = true;
        })
        .await;
        let mut progress = ReadProgress::new(&book.id, &user.id, 5, false);
        progress.read_date = date("2024-01-02T03:04:05");
        progress.device_id = "id".into();
        progress.device_name = "device".into();
        dao::read_progress::save(c, &progress).await.unwrap();

        let found = find_by_id_or_null(c, &book.id, &user.id).await.unwrap().unwrap();
        let json = serde_json::to_value(&found).unwrap();
        assert_eq!(json["seriesTitle"], "Series");
        assert_eq!(json["libraryId"], library.id);
        assert_eq!(json["url"], "/library/Été 1.epub");
        assert_eq!((found.number, found.size.as_str()), (2, "71.4 KiB"));
        assert_eq!((found.deleted, found.oneshot, found.file_hash.as_str()), (true, true, "hash"));
        let media = r#"{"status":"READY","mediaType":"application/epub+zip","pagesCount":0,"comment":"ERR_1001","epubDivinaCompatible":true,"epubIsKepub":true,"mediaProfile":"EPUB"}"#;
        assert_eq!(serde_json::to_string(&found.media).unwrap(), media);
        let mut metadata = json["metadata"].clone();
        for date in ["created", "lastModified"] {
            assert!(metadata.as_object_mut().unwrap().shift_remove(date).is_some());
        }
        let expected = r#"{"title":"Ünï","titleLock":true,"summary":"summary","summaryLock":false,"number":"2.5","numberLock":false,"numberSort":2.5,"numberSortLock":true,"releaseDate":"1999-05-12","releaseDateLock":false,"authors":[{"name":"Bob","role":"writer"},{"name":"Al","role":"inker"}],"authorsLock":true,"notableEntities":[{"kind":"team","name":"X"}],"notableEntitiesLock":false,"tags":["b","a"],"tagsLock":true,"isbn":"9782413016878","isbnLock":false,"links":[{"label":"l","url":"https://example.org"}],"linksLock":true}"#;
        assert_eq!(metadata.to_string(), expected);
        let progress = &json["readProgress"];
        assert_eq!((&progress["page"], &progress["completed"]), (&5.into(), &false.into()));
        assert_eq!(progress["readDate"], "2024-01-02T03:04:05Z");
        assert_eq!((&progress["deviceId"], &progress["deviceName"]), (&"id".into(), &"device".into()));

        let other = find_by_id_or_null(c, &book.id, "other").await.unwrap().unwrap();
        assert_eq!(other.read_progress, None);
        assert!(find_by_id_or_null(c, "x", &user.id).await.unwrap().is_none());
    })
    .await;
}

#[tokio::test]
async fn criteria_do_not_duplicate_books() {
    on_all_databases(async |c| {
        let (_, series, user) = setup_series(c).await;
        let books = [add_book(c, &series, "rouge").await, add_book(c, &series, "bleu").await];
        for b in &books {
            update_book_metadata(c, b, |m| {
                m.tags = tags(&["tag1", "tag2"]);
                m.authors = vec![Author::new("Mark", "writer"), Author::new("Jim", "inker")];
            })
            .await;
        }
        for search in [
            r#"{"anyOf":[{"tag":{"operator":"is","value":"tag1"}},{"tag":{"operator":"is","value":"tag2"}}]}"#,
            r#"{"anyOf":[{"author":{"operator":"is","value":{"name":"Mark"}}},{"author":{"operator":"is","value":{"role":"inker"}}}]}"#,
        ] {
            let search: BookCondition = serde_json::from_str(search).unwrap();
            let page = find_all(c, Some(&search), &SearchContext::new(&user), &Pageable::unpaged(), None)
                .await
                .unwrap();
            assert_eq!(page.total, 2);
            assert_eq!(sorted(names(&page)), ["bleu", "rouge"]);
        }
    })
    .await;
}

#[tokio::test]
async fn combined_read_status() {
    on_all_databases(async |c| {
        let (_, _, user, _) = setup_progress(c).await;
        for (statuses, expected) in [
            (vec!["READ"], vec!["2"]),
            (vec!["READ", "UNREAD"], vec!["2", "3"]),
            (vec!["READ", "IN_PROGRESS"], vec!["1", "2"]),
            (vec!["UNREAD", "IN_PROGRESS"], vec!["1", "3"]),
            (vec!["READ", "IN_PROGRESS", "UNREAD"], vec!["1", "2", "3"]),
            (vec![], vec!["1", "2", "3"]),
        ] {
            let any: Vec<_> = statuses
                .iter()
                .map(|s| format!(r#"{{"readStatus":{{"operator":"is","value":"{s}"}}}}"#))
                .collect();
            let search: BookCondition = serde_json::from_str(&format!(r#"{{"anyOf":[{}]}}"#, any.join(","))).unwrap();
            let context = SearchContext::new(&user);
            let page = find_all(c, Some(&search), &context, &Pageable::paged(0, 20), None)
                .await
                .unwrap();
            assert_eq!(sorted(names(&page)), expected);
            for b in &page.content {
                let completed = b.read_progress.as_ref().map(|r| r.completed);
                let expected = [Some(false), Some(true), None][b.name.parse::<usize>().unwrap() - 1];
                assert_eq!(completed, expected);
            }
        }
    })
    .await;
}

#[tokio::test]
async fn on_deck() {
    on_all_databases(async |c| {
        let (library, series, user, books) = setup_progress(c).await;
        let page = Pageable::paged(0, 20);
        let none = ContentRestrictions::default();
        // a book is in progress
        assert_eq!(
            find_all_on_deck(c, &user.id, None, &page, &none).await.unwrap().total,
            0
        );
        dao::read_progress::delete_by_user_id(c, &user.id).await.unwrap();
        // nothing was read
        assert_eq!(
            find_all_on_deck(c, &user.id, None, &page, &none).await.unwrap().total,
            0
        );

        read(c, &books[0], &user, true).await;
        for pageable in [
            Pageable::unpaged(),
            page.clone(),
            Pageable::paged(0, 1).sorted("x", true),
        ] {
            let found = find_all_on_deck(c, &user.id, None, &pageable, &none).await.unwrap();
            assert_eq!((names(&found), found.total), (vec!["2"], 1));
            assert_eq!(found.content[0].series_title, "Series");
            assert_eq!(found.content[0].read_progress, None);
            assert!(found.pageable.sort.is_empty());
        }
        for (libraries, expected) in [([library.id.clone()], 1), (["x".to_string()], 0)] {
            let found = find_all_on_deck(c, &user.id, Some(&libraries), &page, &none)
                .await
                .unwrap();
            assert_eq!(found.total, expected);
        }
        let labels = ContentRestrictions::new(None, ["kids"], [""]);
        assert_eq!(
            find_all_on_deck(c, &user.id, None, &page, &labels).await.unwrap().total,
            0
        );

        // the series read last is first
        let other = create_series(c, make_series("Other", &library)).await;
        let others = [make_book("other1", &other), make_book("other2", &other)];
        add_books(c, &other, &others).await;
        let mut progress = ReadProgress::new(&others[0].id, &user.id, 1, true);
        progress.read_date = date("2999-01-01T00:00:00");
        dao::read_progress::save(c, &progress).await.unwrap();
        update_book_metadata(c, &others[1], |m| m.number_sort = 2.0).await;
        let found = find_all_on_deck(c, &user.id, None, &page, &none).await.unwrap();
        assert_eq!(names(&found), ["other2", "2"]);
        let second = find_all_on_deck(c, &user.id, None, &Pageable::paged(1, 1), &none)
            .await
            .unwrap();
        assert_eq!((names(&second), second.total), (vec!["2"], 2));
        assert_eq!(series.library_id, library.id);
    })
    .await;
}

#[tokio::test]
async fn full_text_search() {
    on_all_databases(async |c| {
        let (_, series, user) = setup_series(c).await;
        let mut found = vec![];
        for name in ["Book 3", "Book 1", "Book 2"] {
            found.push(add_book(c, &series, name).await.id);
        }
        add_book(c, &series, "Other").await;
        let context = SearchContext::new(&user);
        for (sort, ascending, expected) in [
            ("relevance", true, ["Book 3", "Book 1", "Book 2"]),
            ("relevance", false, ["Book 2", "Book 1", "Book 3"]),
            ("name", true, ["Book 1", "Book 2", "Book 3"]),
        ] {
            let all = Pageable::unpaged().sorted(sort, ascending);
            let page = find_all(c, None, &context, &all, Some(found.clone())).await.unwrap();
            assert_eq!(names(&page), expected);
            assert_eq!(page.pageable.sort, all.sort);
            for number in 0..3 {
                let one = Pageable::paged(number, 1).sorted(sort, ascending);
                let page = find_all(c, None, &context, &one, Some(found.clone())).await.unwrap();
                assert_eq!((names(&page), page.total), (vec![expected[number as usize]], 3));
            }
        }
        // no result, and no search
        let by_relevance = Pageable::unpaged().sorted("relevance", true);
        for (ids, expected) in [(Some(vec![]), 0), (None, 4)] {
            let page = find_all(c, None, &context, &by_relevance, ids).await.unwrap();
            assert_eq!(page.content.len(), expected);
            assert!(page.pageable.sort.is_empty());
        }
        // more ids than what can be bound to a statement, and ids which don't exist anymore
        let mut many: Vec<String> = (0..70_000).map(|i| format!("unknown{i}")).collect();
        many.extend(found);
        let page = find_all(c, None, &context, &by_relevance, Some(many)).await.unwrap();
        assert_eq!(names(&page), ["Book 3", "Book 1", "Book 2"]);
    })
    .await;
}

#[tokio::test]
async fn sorts() {
    on_all_databases(async |c| {
        let (_, _, user, books) = setup_progress(c).await;
        let context = SearchContext::new(&user);
        for property in [
            "name",
            "series",
            "created",
            "createdDate",
            "lastModified",
            "lastModifiedDate",
            "fileSize",
            "size",
            "fileHash",
            "url",
            "media.status",
            "media.comment",
            "media.mediaType",
            "media.pagesCount",
            "metadata.title",
            "metadata.numberSort",
            "metadata.releaseDate",
            "readProgress.lastModified",
            "readProgress.readDate",
        ] {
            for ascending in [true, false] {
                let pageable = Pageable::paged(0, 10).sorted(property, ascending);
                let page = find_all(c, None, &context, &pageable, None).await.unwrap();
                assert_eq!((page.content.len(), &page.pageable), (3, &pageable), "{property}");
            }
        }
        // the unread book is the smallest
        let pageable = Pageable::unpaged().sorted("readProgress.readDate", true);
        let page = find_all(c, None, &context, &pageable, None).await.unwrap();
        assert_eq!(page.content[0].id, books[2].id);
        let pageable = Pageable::unpaged().sorted("metadata.numberSort", false);
        let page = find_all(c, None, &context, &pageable, None).await.unwrap();
        assert_eq!(names(&page), ["3", "2", "1"]);
    })
    .await;
}

#[tokio::test]
async fn siblings_in_series() {
    on_all_databases(async |c| {
        let (_, _, user, books) = setup_progress(c).await;
        // the number used to sort can't be stored exactly
        for (b, number) in books.iter().zip([1.1, 1.2, 1.3]) {
            update_book_metadata(c, b, |m| m.number_sort = number).await;
        }
        let ids: Vec<&str> = books.iter().map(|b| b.id.as_str()).collect();
        for (i, id) in ids.iter().enumerate() {
            let previous = find_previous_in_series_or_null(c, id, &user.id).await.unwrap();
            let next = find_next_in_series_or_null(c, id, &user.id).await.unwrap();
            assert_eq!(
                previous.as_ref().map(|b| b.id.as_str()),
                i.checked_sub(1).map(|i| ids[i])
            );
            assert_eq!(next.as_ref().map(|b| b.id.as_str()), ids.get(i + 1).copied());
        }
        assert!(find_next_in_series_or_null(c, "x", &user.id).await.unwrap().is_none());
    })
    .await;
}

#[tokio::test]
async fn siblings_in_read_list() {
    on_all_databases(async |c| {
        let (library, _, user, books) = setup_progress(c).await;
        let other_library = create_library(c, "other").await;
        let other_series = create_series(c, make_series("Other", &other_library)).await;
        let hidden = add_book(c, &other_series, "hidden").await;
        update_series_metadata(c, &other_series, |m| m.age_rating = Some(18)).await;
        for (b, year) in [(&books[0], 2002), (&hidden, 2001), (&books[2], 2000)] {
            update_book_metadata(c, b, |m| m.release_date = chrono::NaiveDate::from_ymd_opt(year, 1, 1)).await;
        }
        let list = |ordered| ReadList {
            ordered,
            book_ids: [(0, &books[0]), (3, &hidden), (5, &books[2]), (7, &books[1])]
                .map(|(i, b)| (i, b.id.clone()))
                .into(),
            ..ReadList::new("list")
        };
        let all = SearchContext::new(&user);
        let one_library = SearchContext {
            library_ids: Some(vec![library.id.clone()]),
            ..all.clone()
        };
        let age = AgeRestriction {
            age: 18,
            restriction: AllowExclude::Exclude,
        };
        let restricted = SearchContext {
            restrictions: ContentRestrictions::new(Some(age), [""], [""]),
            ..all.clone()
        };
        for (ordered, context, expected) in [
            (true, &all, vec!["1", "hidden", "3", "2"]),
            (true, &one_library, vec!["1", "3", "2"]),
            (true, &restricted, vec!["1", "3", "2"]),
            // sorted by release date, books without date are first
            (false, &all, vec!["2", "3", "hidden", "1"]),
            (false, &one_library, vec!["2", "3", "1"]),
            (false, &restricted, vec!["2", "3", "1"]),
        ] {
            let list = list(ordered);
            dao::read_list::insert(c, &list).await.unwrap();
            let id = |name: &str| {
                if name == "hidden" {
                    &hidden.id
                } else {
                    &books.iter().find(|b| b.name == name).unwrap().id
                }
            };
            for (i, name) in expected.iter().enumerate() {
                let previous = find_previous_in_read_list_or_null(c, &list, id(name), context)
                    .await
                    .unwrap();
                let next = find_next_in_read_list_or_null(c, &list, id(name), context)
                    .await
                    .unwrap();
                assert_eq!(
                    previous.as_ref().map(|b| b.name.as_str()),
                    i.checked_sub(1).map(|i| expected[i])
                );
                assert_eq!(next.as_ref().map(|b| b.name.as_str()), expected.get(i + 1).copied());
            }
            assert!(
                find_next_in_read_list_or_null(c, &list, "x", context)
                    .await
                    .unwrap()
                    .is_none()
            );
            assert!(
                find_next_in_read_list_or_null(c, &list, "x", &SearchContext::empty())
                    .await
                    .is_err()
            );
            dao::read_list::delete(c, &list.id).await.unwrap();
        }
    })
    .await;
}

#[tokio::test]
async fn duplicates() {
    on_all_databases(async |c| {
        let (_, series, user) = setup_series(c).await;
        let book = |name: &str, hash: &str, file_size| Book {
            file_hash: hash.into(),
            file_size,
            ..make_book(name, &series)
        };
        let books = [
            book("Book 1", "same", 10),
            book("Book 2", "same", 10),
            book("Book 3", "size", 10),
            book("Book 4", "size", 12),
            book("Book 5", "", 1),
            book("Book 6", "", 1),
        ];
        add_books(c, &series, &books).await;
        let sort = |p: Pageable| p.sorted("name", false);
        let found = find_all_duplicates(c, &user.id, &sort(Pageable::unpaged()))
            .await
            .unwrap();
        assert_eq!((names(&found), found.total), (vec!["Book 2", "Book 1"], 2));
        let found = find_all_duplicates(c, &user.id, &sort(Pageable::paged(1, 1)))
            .await
            .unwrap();
        assert_eq!((names(&found), found.total), (vec!["Book 1"], 2));
        let found = find_all_duplicates(c, &user.id, &Pageable::paged(0, 0)).await.unwrap();
        assert_eq!((names(&found), found.total), (vec![], 2));
    })
    .await;
}
