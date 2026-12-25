//! Ports `BookSearchTest.kt`.
use super::*;
use komga_core::page::Pageable;
use komga_core::search::{BookCondition, SearchContext};

struct Setup {
    libraries: [Library; 2],
    series: [Series; 2],
    users: [KomgaUser; 2],
}

async fn setup_search(c: &mut Conn) -> Setup {
    let libraries = [create_library(c, "1").await, create_library(c, "2").await];
    let series = [
        create_series(c, make_series("Series 1", &libraries[0])).await,
        create_series(c, make_series("Series 2", &libraries[1])).await,
    ];
    let users = [
        create_user(c, KomgaUser::new("user1@example.org", "p")).await,
        create_user(c, KomgaUser::new("user2@example.org", "p")).await,
    ];
    Setup {
        libraries,
        series,
        users,
    }
}

impl Setup {
    /// The first book is in the first series, others in the second one.
    async fn add_books(&self, c: &mut Conn, count: usize) -> Vec<Book> {
        let mut books = vec![];
        for i in 0..count {
            books.push(add_book(c, &self.series[i.min(1)], &(i + 1).to_string()).await);
        }
        books
    }

    /// Checks the names of the books which match, with both DAOs.
    async fn check(&self, c: &mut Conn, condition: &str, expected: &[&str]) {
        self.check_as(c, &self.users[0], condition, expected).await;
    }

    async fn check_as(&self, c: &mut Conn, user: &KomgaUser, condition: &str, expected: &[&str]) {
        let context = SearchContext::new(user);
        let search: BookCondition = serde_json::from_str(condition).unwrap();
        for pageable in [Pageable::unpaged(), Pageable::paged(0, 20)] {
            let found = dao::book::find_all_by_condition(c, Some(&search), &context, &pageable)
                .await
                .unwrap();
            assert_eq!(found.total, expected.len() as u64, "{condition}");
            assert_eq!(
                sorted(found.content.into_iter().map(|b| b.name)),
                expected,
                "{condition}"
            );
            let found = dao::book_dto::find_all(c, Some(&search), &context, &pageable, None)
                .await
                .unwrap();
            assert_eq!(found.total, expected.len() as u64, "{condition}");
            assert_eq!(
                sorted(found.content.into_iter().map(|b| b.name)),
                expected,
                "{condition}"
            );
        }
    }
}

fn condition(name: &str, operator: &str, value: &str) -> String {
    format!(r#"{{"{name}":{{"operator":"{operator}","value":{value}}}}}"#)
}

fn all_of(conditions: &[String]) -> String {
    format!(r#"{{"allOf":[{}]}}"#, conditions.join(","))
}

fn any_of(conditions: &[String]) -> String {
    format!(r#"{{"anyOf":[{}]}}"#, conditions.join(","))
}

#[tokio::test]
async fn library_and_series() {
    on_all_databases(async |c| {
        let s = setup_search(c).await;
        s.add_books(c, 2).await;
        let library_id = format!("{:?}", s.libraries[0].id);
        s.check(c, &condition("libraryId", "is", &library_id), &["1"]).await;
        s.check(c, &condition("libraryId", "isNot", &library_id), &["2"]).await;
        let series_id = format!("{:?}", s.series[0].id);
        s.check(c, &condition("seriesId", "is", &series_id), &["1"]).await;
        s.check(c, &condition("seriesId", "isNot", &series_id), &["2"]).await;
        // empty conditions are ignored
        for empty in [
            r#"{"allOf":[]}"#,
            r#"{"anyOf":[]}"#,
            r#"{"anyOf":[{"allOf":[]},{"anyOf":[]}]}"#,
        ] {
            s.check(c, empty, &["1", "2"]).await;
        }
        let with_empty = format!(
            r#"{{"anyOf":[{{"allOf":[]}},{}]}}"#,
            condition("seriesId", "is", &series_id)
        );
        s.check(c, &with_empty, &["1"]).await;
    })
    .await;
}

#[tokio::test]
async fn context() {
    on_all_databases(async |c| {
        let s = setup_search(c).await;
        s.add_books(c, 2).await;
        update_series_metadata(c, &s.series[0], |m| {
            m.age_rating = Some(10);
            m.sharing_labels = tags(&["kids"]);
        })
        .await;
        let all = r#"{"allOf":[]}"#;
        let user = &s.users[0];
        for (shared, expected) in [(vec![], vec![]), (vec![s.libraries[1].id.clone()], vec!["2"])] {
            let user = KomgaUser {
                shared_all_libraries: false,
                shared_libraries_ids: shared.into_iter().collect(),
                ..user.clone()
            };
            s.check_as(c, &user, all, &expected).await;
        }
        let none: [&str; 0] = [];
        let age = |age, restriction| Some(AgeRestriction { age, restriction });
        for (restrictions, expected) in [
            (
                ContentRestrictions::new(age(10, AllowExclude::AllowOnly), none, none),
                vec!["1"],
            ),
            (
                ContentRestrictions::new(age(9, AllowExclude::AllowOnly), none, none),
                vec![],
            ),
            (
                ContentRestrictions::new(age(9, AllowExclude::AllowOnly), ["kids"], none),
                vec!["1"],
            ),
            (
                ContentRestrictions::new(age(10, AllowExclude::Exclude), none, none),
                vec!["2"],
            ),
            (ContentRestrictions::new(None, none, ["kids"]), vec!["2"]),
            (ContentRestrictions::new(None, ["kids"], none), vec!["1"]),
        ] {
            let user = KomgaUser {
                restrictions,
                ..user.clone()
            };
            s.check_as(c, &user, all, &expected).await;
        }
    })
    .await;
}

#[tokio::test]
async fn read_list() {
    on_all_databases(async |c| {
        let s = setup_search(c).await;
        let books = s.add_books(c, 2).await;
        let list = |name: &str, ids: &[&Book]| ReadList {
            book_ids: (1..).zip(ids.iter().map(|b| b.id.clone())).collect(),
            ..ReadList::new(name)
        };
        let single = list("single", &[&books[0]]);
        let rl1 = list("rl1", &[&books[0], &books[1]]);
        let rl2 = list("rl2", &[&books[1], &books[0]]);
        for l in [&single, &rl1, &rl2] {
            dao::read_list::insert(c, l).await.unwrap();
        }
        let is = |l: &ReadList| condition("readListId", "is", &format!("{:?}", l.id));
        s.check(c, &is(&single), &["1"]).await;
        s.check(
            c,
            &condition("readListId", "isNot", &format!("{:?}", single.id)),
            &["2"],
        )
        .await;
        s.check(c, &any_of(&[is(&rl1), is(&rl2)]), &["1", "2"]).await;
        s.check(c, &all_of(&[is(&rl1), is(&single)]), &["1"]).await;
        // ids are used as names in the query
        s.check(c, &condition("readListId", "is", r#""a\" b' ?""#), &[]).await;

        let context = SearchContext::new(&s.users[0]);
        for (list, ascending, expected) in [
            (&rl1, true, ["1", "2"]),
            (&rl1, false, ["2", "1"]),
            (&rl2, true, ["2", "1"]),
        ] {
            let search: BookCondition = serde_json::from_str(&is(list)).unwrap();
            let pageable = Pageable::unpaged().sorted("readList.number", ascending);
            let found = dao::book_dto::find_all(c, Some(&search), &context, &pageable, None)
                .await
                .unwrap();
            assert!(!found.pageable.sort.is_empty());
            let names: Vec<_> = found.content.into_iter().map(|b| b.name).collect();
            assert_eq!(names, expected);
        }
        // without a read list, the sort is ignored
        let pageable = Pageable::unpaged().sorted("readList.number", true);
        let found = dao::book_dto::find_all(c, None, &context, &pageable, None)
            .await
            .unwrap();
        assert_eq!((found.content.len(), found.pageable.sort.len()), (2, 0));
    })
    .await;
}

#[tokio::test]
async fn deleted_and_one_shot() {
    on_all_databases(async |c| {
        let s = setup_search(c).await;
        let mut books = s.add_books(c, 2).await;
        books[0].deleted_date = Some(now());
        books[0].oneshot = true;
        dao::book::update(c, &books[0]).await.unwrap();
        for name in ["deleted", "oneShot"] {
            s.check(c, &format!(r#"{{"{name}":{{"operator":"isTrue"}}}}"#), &["1"])
                .await;
            s.check(c, &format!(r#"{{"{name}":{{"operator":"isFalse"}}}}"#), &["2"])
                .await;
        }
    })
    .await;
}

#[tokio::test]
async fn title() {
    on_all_databases(async |c| {
        let s = setup_search(c).await;
        let books = s.add_books(c, 3).await;
        for (book, title) in books.iter().zip(["Book 1", "Book 2", "Été 100%_"]) {
            update_book_metadata(c, book, |m| m.title = title.into()).await;
        }
        for (operator, value, expected) in [
            ("is", "boOK 1", vec!["1"]),
            ("is", "ete 100%_", vec!["3"]),
            ("isNot", "book 1", vec!["2", "3"]),
            ("contains", "book", vec!["1", "2"]),
            ("contains", "ÊTE", vec!["3"]),
            ("contains", "0%_", vec!["3"]),
            ("contains", "%", vec!["3"]),
            ("contains", "o_k", vec![]),
            ("doesNotContain", "1", vec!["2"]),
            ("beginsWith", "book", vec!["1", "2"]),
            ("beginsWith", "ook", vec![]),
            ("doesNotBeginWith", "Book", vec!["3"]),
            ("endsWith", "1", vec!["1"]),
            ("doesNotEndWith", "1", vec!["2", "3"]),
        ] {
            s.check(c, &condition("title", operator, &format!("{value:?}")), &expected)
                .await;
        }
    })
    .await;
}

#[tokio::test]
async fn release_date() {
    on_all_databases(async |c| {
        let s = setup_search(c).await;
        let books = s.add_books(c, 2).await;
        update_book_metadata(c, &books[0], |m| m.release_date = Some(days_ago(5))).await;
        let at = |days| format!("{}T12:00:00Z", days_ago(days));
        for (operator, expected) in [
            (format!(r#""after","dateTime":"{}""#, at(10)), vec!["1"]),
            (format!(r#""after","dateTime":"{}""#, at(5)), vec![]),
            (format!(r#""before","dateTime":"{}""#, at(0)), vec!["1"]),
            (r#""isInTheLast","duration":"P10D""#.into(), vec!["1"]),
            (r#""isInTheLast","duration":"PT240H""#.into(), vec!["1"]),
            (r#""isInTheLast","duration":"P99999999999D""#.into(), vec!["1"]),
            (r#""isNotInTheLast","duration":"P10D""#.into(), vec![]),
            (r#""isNotInTheLast","duration":"P1D""#.into(), vec!["1"]),
            (r#""isNotInTheLast","duration":"-P99999999999D""#.into(), vec!["1"]),
            (r#""isNull""#.into(), vec!["2"]),
            (r#""isNotNull""#.into(), vec!["1"]),
        ] {
            s.check(c, &format!(r#"{{"releaseDate":{{"operator":{operator}}}}}"#), &expected)
                .await;
        }
    })
    .await;
}

#[tokio::test]
async fn number_sort() {
    on_all_databases(async |c| {
        let s = setup_search(c).await;
        let books = s.add_books(c, 2).await;
        update_book_metadata(c, &books[0], |m| m.number_sort = 1.1).await;
        update_book_metadata(c, &books[1], |m| m.number_sort = 10.5).await;
        let number = |operator, value| condition("numberSort", operator, value);
        for (operator, value, expected) in [
            ("is", "10.5", vec!["2"]),
            ("is", "1.1", vec!["1"]),
            ("isNot", "10.5", vec!["1"]),
            ("greaterThan", "0", vec!["1", "2"]),
            ("greaterThan", "5", vec!["2"]),
            ("greaterThan", "10.5", vec!["2"]),
            ("lessThan", "11", vec!["1", "2"]),
            ("lessThan", "1.1", vec!["1"]),
        ] {
            s.check(c, &number(operator, value), &expected).await;
        }
        let both = [number("is", "10.5"), number("is", "1.1")];
        s.check(c, &any_of(&both), &["1", "2"]).await;
        s.check(c, &all_of(&both), &[]).await;
    })
    .await;
}

#[tokio::test]
async fn tag() {
    on_all_databases(async |c| {
        let s = setup_search(c).await;
        let books = s.add_books(c, 4).await;
        update_book_metadata(c, &books[0], |m| m.tags = tags(&["fiction", "horror"])).await;
        update_book_metadata(c, &books[1], |m| m.tags = tags(&["fiction"])).await;
        update_book_metadata(c, &books[2], |m| m.tags = tags(&["fantasy"])).await;
        let tag = |operator, value: &str| condition("tag", operator, &format!("{value:?}"));
        s.check(c, &tag("is", "FICTîON"), &["1", "2"]).await;
        s.check(c, &all_of(&[tag("is", "FICTION"), tag("is", "horror")]), &["1"])
            .await;
        let any = any_of(&[tag("is", "horror"), tag("is", "notexist"), tag("is", "fantasy")]);
        s.check(c, &any, &["1", "3"]).await;
        s.check(c, &all_of(&[tag("is", "fiction"), tag("isNot", "horror")]), &["2"])
            .await;
        s.check(c, &tag("isNot", "fiction"), &["3", "4"]).await;
        s.check(c, r#"{"tag":{"operator":"isNull"}}"#, &["4"]).await;
        s.check(c, r#"{"tag":{"operator":"isNotNull"}}"#, &["1", "2", "3"])
            .await;
    })
    .await;
}

#[tokio::test]
async fn media_status_and_profile() {
    on_all_databases(async |c| {
        let s = setup_search(c).await;
        let books = s.add_books(c, 3).await;
        for (book, status, media_type) in [
            (&books[0], MediaStatus::Ready, MediaType::Zip),
            (&books[1], MediaStatus::Error, MediaType::Rar4),
            (&books[2], MediaStatus::Error, MediaType::Epub),
        ] {
            let media = Media {
                book_id: book.id.clone(),
                status,
                media_type: Some(media_type.as_str().into()),
                ..Media::default()
            };
            dao::media::update(c, &media).await.unwrap();
        }
        let status = |operator, value| condition("mediaStatus", operator, value);
        s.check(c, &status("is", r#""READY""#), &["1"]).await;
        s.check(c, &status("isNot", r#""READY""#), &["2", "3"]).await;
        let both = [status("is", r#""READY""#), status("is", r#""ERROR""#)];
        s.check(c, &all_of(&both), &[]).await;
        s.check(c, &any_of(&both), &["1", "2", "3"]).await;

        let profile = |operator, value| condition("mediaProfile", operator, value);
        s.check(c, &profile("is", r#""DIVINA""#), &["1", "2"]).await;
        s.check(c, &profile("isNot", r#""EPUB""#), &["1", "2"]).await;
        s.check(c, &profile("is", r#""EPUB""#), &["3"]).await;
        let both = [profile("is", r#""DIVINA""#), profile("is", r#""EPUB""#)];
        s.check(c, &all_of(&both), &[]).await;
        s.check(c, &any_of(&both), &["1", "2", "3"]).await;
    })
    .await;
}

#[tokio::test]
async fn read_status() {
    on_all_databases(async |c| {
        let s = setup_search(c).await;
        let books = s.add_books(c, 3).await;
        read(c, &books[0], &s.users[0], false).await;
        read(c, &books[1], &s.users[0], true).await;
        let status = |operator, value: &str| condition("readStatus", operator, &format!("{value:?}"));
        for (operator, value, expected) in [
            ("is", "IN_PROGRESS", vec!["1"]),
            ("is", "UNREAD", vec!["3"]),
            ("is", "READ", vec!["2"]),
            ("isNot", "IN_PROGRESS", vec!["2", "3"]),
            ("isNot", "UNREAD", vec!["1", "2"]),
            ("isNot", "READ", vec!["1", "3"]),
        ] {
            s.check(c, &status(operator, value), &expected).await;
        }
        s.check_as(c, &s.users[1], &status("is", "READ"), &[]).await;
        s.check_as(c, &s.users[1], &status("is", "UNREAD"), &["1", "2", "3"])
            .await;

        // without a user
        let search: BookCondition = serde_json::from_str(&status("is", "READ")).unwrap();
        let (context, all) = (SearchContext::empty(), Pageable::unpaged());
        let found = dao::book::find_all_by_condition(c, Some(&search), &context, &all)
            .await
            .unwrap();
        assert!(found.content.is_empty());
        assert!(
            dao::book_dto::find_all(c, Some(&search), &context, &all, None)
                .await
                .is_err()
        );
    })
    .await;
}

#[tokio::test]
async fn author_and_notable_entity() {
    on_all_databases(async |c| {
        let s = setup_search(c).await;
        let books = s.add_books(c, 4).await;
        for (book, values) in books.iter().zip([
            vec![("john", "writer"), ("jim", "cover")],
            vec![("john", "artist"), ("amanda", "artist")],
            vec![("jack", "writer")],
        ]) {
            update_book_metadata(c, book, |m| {
                m.authors = values.iter().map(|(name, role)| Author::new(name, role)).collect();
                m.notable_entities = values.iter().map(|(n, k)| NotableEntity::new(k, n)).collect();
            })
            .await;
        }
        for (name, role) in [("author", "role"), ("notableEntity", "kind")] {
            for (operator, value, expected) in [
                ("is", r#""name":"jÒhn""#, vec!["1", "2"]),
                ("is", r#""name":"john","ROLE":"WRÎTER""#, vec!["1"]),
                ("is", r#""ROLE":"writer""#, vec!["1", "3"]),
                ("isNot", r#""name":"john","ROLE":"writer""#, vec!["2", "3", "4"]),
                ("isNot", r#""name":"jOhn""#, vec!["3", "4"]),
                ("isNot", r#""ROLE":"writer""#, vec!["2", "4"]),
                ("is", "", vec!["1", "2", "3"]),
                ("isNot", "", vec!["4"]),
            ] {
                let value = format!("{{{}}}", value.replace("ROLE", role));
                s.check(c, &condition(name, operator, &value), &expected).await;
            }
        }
    })
    .await;
}

#[tokio::test]
async fn poster() {
    on_all_databases(async |c| {
        use ThumbnailType::*;
        let s = setup_search(c).await;
        let books = s.add_books(c, 4).await;
        for (book, posters) in books.iter().zip([
            vec![(Generated, true)],
            vec![(Generated, false), (Sidecar, true)],
            vec![(Generated, false), (UserUploaded, true)],
        ]) {
            for (kind, selected) in posters {
                let thumbnail = Thumbnail {
                    selected,
                    ..Thumbnail::new(&book.id, kind, "image/jpeg", Dimension { width: 0, height: 0 })
                };
                dao::thumbnail::insert(c, dao::thumbnail::ThumbnailOwner::Book, &thumbnail)
                    .await
                    .unwrap();
            }
        }
        for (operator, value, expected) in [
            ("is", r#"{"type":"GENERATED"}"#, vec!["1", "2", "3"]),
            ("is", r#"{"type":"GENERATED","selected":true}"#, vec!["1"]),
            ("is", r#"{"selected":false}"#, vec!["2", "3"]),
            ("isNot", r#"{"type":"SIDECAR"}"#, vec!["1", "3", "4"]),
            ("isNot", r#"{"type":"GENERATED"}"#, vec!["4"]),
            ("isNot", r#"{"selected":true}"#, vec!["4"]),
            ("is", "{}", vec!["1", "2", "3", "4"]),
            ("isNot", "{}", vec!["1", "2", "3", "4"]),
        ] {
            s.check(c, &condition("poster", operator, value), &expected).await;
        }
    })
    .await;
}

#[tokio::test]
async fn sort_and_pages() {
    on_all_databases(async |c| {
        let s = setup_search(c).await;
        let books = s.add_books(c, 5).await;
        let context = SearchContext::new(&s.users[0]);
        for (book, number) in books.iter().zip([3, 1, 2, 5, 4]) {
            let book = Book { number, ..book.clone() };
            dao::book::update(c, &book).await.unwrap();
        }
        let pageable = Pageable::paged(1, 2).sorted("number", false).sorted("unknown", true);
        let page = dao::book::find_all_by_condition(c, None, &context, &pageable)
            .await
            .unwrap();
        assert_eq!(page.content.iter().map(|b| b.number).collect::<Vec<_>>(), [3, 2],);
        assert_eq!((page.total, &page.pageable), (5, &pageable));
        let unsorted = Pageable::paged(0, 0).sorted("unknown", true);
        let page = dao::book::find_all_by_condition(c, None, &context, &unsorted)
            .await
            .unwrap();
        assert_eq!((page.content.len(), page.total), (0, 5));
        assert!(page.pageable.sort.is_empty());
    })
    .await;
}

/// Like in `SyncPointLifecycle`.
#[tokio::test]
async fn sync_point() {
    on_all_databases(async |c| {
        let s = setup_search(c).await;
        let books = s.add_books(c, 4).await;
        for (book, status, media_type) in [
            (&books[0], MediaStatus::Ready, MediaType::Epub),
            (&books[1], MediaStatus::Ready, MediaType::Epub),
            (&books[2], MediaStatus::Ready, MediaType::Zip),
            (&books[3], MediaStatus::Error, MediaType::Epub),
        ] {
            let media = Media {
                book_id: book.id.clone(),
                status,
                media_type: Some(media_type.as_str().into()),
                ..Media::default()
            };
            dao::media::update(c, &media).await.unwrap();
        }
        update_series_metadata(c, &s.series[1], |m| m.age_rating = Some(18)).await;
        let base = [
            condition("mediaStatus", "is", r#""READY""#),
            condition("mediaProfile", "is", r#""EPUB""#),
            r#"{"deleted":{"operator":"isFalse"}}"#.to_string(),
        ];
        let library = condition("libraryId", "is", &format!("{:?}", s.libraries[0].id));
        let in_library = [any_of(&[library]), all_of(&base)];
        let mut restricted = SearchContext::new(&s.users[0]);
        let none: [&str; 0] = [];
        let age = AgeRestriction {
            age: 18,
            restriction: AllowExclude::Exclude,
        };
        restricted.restrictions = ContentRestrictions::new(Some(age), none, none);
        for (search, context, expected) in [
            (all_of(&base), SearchContext::new(&s.users[0]), 2),
            (all_of(&in_library), SearchContext::new(&s.users[0]), 1),
            (all_of(&base), restricted, 1),
        ] {
            let search: BookCondition = serde_json::from_str(&search).unwrap();
            let (condition, _) = komga_db::book_search_helper::to_condition(Some(&search), &context, c.dialect());
            let point = dao::sync_point::create(c, None, &s.users[0].id, condition)
                .await
                .unwrap();
            let found = dao::sync_point::find_books_by_id(c, &point.id, false, &Pageable::unpaged())
                .await
                .unwrap();
            assert_eq!(found.total, expected);
        }
        dao::sync_point::delete_all(c).await.unwrap();
    })
    .await;
}
