//! Ports `ReferentialDaoTest.kt`, and tests the functions for the older versions of the API.
use super::*;
use dao::referential::*;
use komga_core::page::Pageable;
use komga_core::search::SearchContext;

struct Setup {
    libraries: [Library; 2],
    /// Series 1, 2, empty, shared, and age 10.
    series: Vec<Series>,
    books: Vec<Book>,
    collection: SeriesCollection,
    read_list: ReadList,
}

struct Item {
    name: &'static str,
    library: usize,
    roles: &'static [&'static str],
    kinds: &'static [&'static str],
    date: &'static str,
    label: &'static str,
    language: &'static str,
    age: Option<i32>,
    tags: [&'static str; 2],
}

async fn setup_referential(c: &mut Conn) -> Setup {
    #[rustfmt::skip]
    let items = [
        Item { name: "item1", library: 0, roles: &["writer"], kinds: &["power"], date: "2002-01-01", label: "item1", language: "fr", age: Some(18), tags: ["bt1", "st1"] },
        Item { name: "item2", library: 1, roles: &["inker", "translator"], kinds: &["location", "team"], date: "2002-02-01", label: "item2", language: "en", age: Some(19), tags: ["bt2", "st2"] },
        Item { name: "", library: 1, roles: &[], kinds: &[], date: "", label: "", language: "", age: None, tags: ["", ""] },
        Item { name: "item_shared", library: 0, roles: &["penciller"], kinds: &["object"], date: "2003-01-01", label: "item_shared", language: "ja", age: None, tags: ["bt_shared", "st_shared"] },
        Item { name: "item_10", library: 0, roles: &["cover"], kinds: &["energy"], date: "2004-01-01", label: "item_10", language: "sp", age: Some(10), tags: ["bt_10", "st_10"] },
    ];
    let libraries = [create_library(c, "1").await, create_library(c, "2").await];
    let (mut series, mut books) = (vec![], vec![]);
    for item in &items {
        let s = create_series(
            c,
            make_series(&format!("Series {}", item.name), &libraries[item.library]),
        )
        .await;
        let book = add_book(c, &s, &format!("book {}", item.name)).await;
        update_book_metadata(c, &book, |m| {
            m.authors = item.roles.iter().map(|r| Author::new(item.name, r)).collect();
            m.notable_entities = item.kinds.iter().map(|k| NotableEntity::new(k, item.name)).collect();
            m.release_date = item.date.parse().ok();
            m.tags = tags(&[item.tags[0]]);
        })
        .await;
        update_series_metadata(c, &s, |m| {
            m.genres = tags(&[item.name]);
            m.sharing_labels = tags(&[item.label]);
            m.language = item.language.into();
            m.publisher = item.name.into();
            m.age_rating = item.age;
            m.tags = tags(&[item.tags[1]]);
        })
        .await;
        aggregate_metadata(c, &book).await;
        series.push(s);
        books.push(book);
    }
    let collection = SeriesCollection {
        series_ids: vec![series[1].id.clone(), series[4].id.clone()],
        ..SeriesCollection::new("collection")
    };
    dao::series_collection::insert(c, &collection).await.unwrap();
    let read_list = ReadList {
        book_ids: [(0, books[0].id.clone()), (1, books[1].id.clone())].into(),
        ..ReadList::new("read list")
    };
    dao::read_list::insert(c, &read_list).await.unwrap();
    Setup {
        libraries,
        series,
        books,
        collection,
        read_list,
    }
}

/// The contexts of the users, and the items they can see.
fn contexts(s: &Setup) -> Vec<(&'static str, SearchContext, [bool; 4])> {
    let none: [&str; 0] = [];
    let with = |restrictions| SearchContext {
        restrictions,
        ..SearchContext::anonymous()
    };
    let age = AgeRestriction {
        age: 10,
        restriction: AllowExclude::AllowOnly,
    };
    let libraries = |ids| SearchContext {
        library_ids: Some(ids),
        ..SearchContext::anonymous()
    };
    vec![
        ("all", SearchContext::anonymous(), [true; 4]),
        (
            "library 1",
            libraries(vec![s.libraries[0].id.clone()]),
            [true, false, true, true],
        ),
        ("no library", libraries(vec![]), [false; 4]),
        (
            "label",
            with(ContentRestrictions::new(None, ["item_shared"], none)),
            [false, false, true, false],
        ),
        (
            "age 10",
            with(ContentRestrictions::new(Some(age), none, none)),
            [false, false, false, true],
        ),
    ]
}

/// Values of the items which are visible, sorted.
fn visible(values: [&[&'static str]; 4], visible: [bool; 4]) -> Vec<String> {
    let values = values.into_iter().zip(visible).filter(|(_, v)| *v);
    sorted(values.flat_map(|(v, _)| v.iter().map(|v| v.to_string())))
}

const ITEMS: [&[&str]; 4] = [&["item1"], &["item2"], &["item_shared"], &["item_10"]];

const ALL: Pageable = Pageable {
    page: None,
    sort: vec![],
};

fn filter(entity: FilterByEntity, id: &str) -> FilterBy {
    FilterBy {
        entity,
        ids: [id.to_string()].into(),
    }
}

#[tokio::test]
async fn restricted_users() {
    on_all_databases(async |c| {
        let s = setup_referential(c).await;
        for (name, context, v) in contexts(&s) {
            let ctx = &context;
            println!("{name}");
            let authors = find_authors(c, ctx, None, None, None, &ALL).await.unwrap().content;
            let roles: [&[&str]; 4] = [&["writer"], &["inker", "translator"], &["penciller"], &["cover"]];
            assert_eq!(sorted(authors.into_iter().map(|a| a.role)), visible(roles, v));
            let found = find_authors_names(c, ctx, None, None, None, &ALL)
                .await
                .unwrap()
                .content;
            assert_eq!(sorted(found), visible(ITEMS, v));
            let found = find_authors_roles(c, ctx, None, &ALL).await.unwrap().content;
            assert_eq!(found, visible(roles, v));

            let kinds: [&[&str]; 4] = [&["power"], &["location", "team"], &["object"], &["energy"]];
            let found = find_notable_entities(c, ctx, None, None, None, &ALL)
                .await
                .unwrap()
                .content;
            assert_eq!(sorted(found.into_iter().map(|e| e.kind)), visible(kinds, v));
            let found = find_notable_entities_names(c, ctx, None, None, None, &ALL)
                .await
                .unwrap()
                .content;
            assert_eq!(sorted(found), visible(ITEMS, v));
            let found = find_notable_entities_kinds(c, ctx, None, &ALL).await.unwrap().content;
            assert_eq!(found, visible(kinds, v));

            for found in [
                find_genres(c, ctx, None, None, &ALL).await,
                find_publishers(c, ctx, None, None, &ALL).await,
                find_sharing_labels(c, ctx, None, None, &ALL).await,
            ] {
                assert_eq!(sorted(found.unwrap().content), visible(ITEMS, v));
            }
            let found = find_languages(c, ctx, None, None, &ALL).await.unwrap().content;
            assert_eq!(found, visible([&["fr"], &["en"], &["ja"], &["sp"]], v));

            for (which, values) in [
                (
                    FilterTags::Book,
                    [&["bt1"] as &[&str], &["bt2"], &["bt_shared"], &["bt_10"]],
                ),
                (FilterTags::Series, [&["st1"], &["st2"], &["st_shared"], &["st_10"]]),
                (
                    FilterTags::Both,
                    [
                        &["bt1", "st1"],
                        &["bt2", "st2"],
                        &["bt_shared", "st_shared"],
                        &["bt_10", "st_10"],
                    ],
                ),
            ] {
                let found = find_tags(c, ctx, None, None, which, &ALL).await.unwrap().content;
                assert_eq!(sorted(found), visible(values, v));
            }

            let ages = find_age_ratings(c, ctx, None, &ALL).await.unwrap().content;
            let expected: Vec<i32> = [(10, v[3]), (18, v[0]), (19, v[1])]
                .into_iter()
                .filter_map(|(age, v)| v.then_some(age))
                .collect();
            assert_eq!(ages, expected);
            let years = find_series_release_years(c, ctx, None, &ALL).await.unwrap().content;
            let expected: Vec<&str> = [("2004", v[3]), ("2003", v[2]), ("2002", v[0] || v[1])]
                .into_iter()
                .filter_map(|(year, v)| v.then_some(year))
                .collect();
            assert_eq!(years, expected);
        }
    })
    .await;
}

#[tokio::test]
async fn filters() {
    on_all_databases(async |c| {
        let s = setup_referential(c).await;
        let all = &SearchContext::anonymous();
        for (filter_by, expected) in [
            (filter(FilterByEntity::Library, &s.libraries[1].id), vec!["item2"]),
            (
                filter(FilterByEntity::Collection, &s.collection.id),
                vec!["item2", "item_10"],
            ),
            (filter(FilterByEntity::Series, &s.series[3].id), vec!["item_shared"]),
            (
                filter(FilterByEntity::ReadList, &s.read_list.id),
                vec!["item1", "item2"],
            ),
        ] {
            let f = Some(&filter_by);
            let found = find_authors_names(c, all, None, None, f, &ALL).await.unwrap().content;
            assert_eq!(sorted(found), expected);
            let found = find_notable_entities_names(c, all, None, None, f, &ALL)
                .await
                .unwrap()
                .content;
            assert_eq!(sorted(found), expected);
            for (which, prefix) in [(FilterTags::Book, "bt"), (FilterTags::Series, "st")] {
                let found = find_tags(c, all, None, f, which, &ALL).await.unwrap().content;
                let tags: Vec<String> = expected.iter().map(|e| e.replace("item", prefix)).collect();
                assert_eq!(sorted(found), tags);
            }
            assert_eq!(
                find_tags(c, all, None, f, FilterTags::Both, &ALL).await.unwrap().total,
                2 * expected.len() as u64
            );
            // others can only be filtered by library or collection
            let allowed = matches!(filter_by.entity, FilterByEntity::Library | FilterByEntity::Collection);
            for found in [
                find_genres(c, all, None, f, &ALL).await,
                find_publishers(c, all, None, f, &ALL).await,
                find_sharing_labels(c, all, None, f, &ALL).await,
            ] {
                assert_eq!(found.ok().map(|p| sorted(p.content)), allowed.then(|| ids(&expected)));
            }
            assert_eq!(find_languages(c, all, None, f, &ALL).await.is_ok(), allowed);
            assert_eq!(find_age_ratings(c, all, f, &ALL).await.is_ok(), allowed);
            assert_eq!(find_series_release_years(c, all, f, &ALL).await.is_ok(), allowed);
        }
        // together with restrictions
        let context = &contexts(&s)[1].1;
        let f = filter(FilterByEntity::ReadList, &s.read_list.id);
        let found = find_tags(c, context, None, Some(&f), FilterTags::Series, &ALL)
            .await
            .unwrap();
        assert_eq!(found.content, ["st1"]);
    })
    .await;
}

#[tokio::test]
async fn search() {
    on_all_databases(async |c| {
        setup_referential(c).await;
        let all = &SearchContext::anonymous();
        let shared = Some("ShÂred");
        for found in [
            find_authors_names(c, all, shared, None, None, &ALL).await,
            find_notable_entities_names(c, all, shared, None, None, &ALL).await,
            find_genres(c, all, shared, None, &ALL).await,
            find_publishers(c, all, shared, None, &ALL).await,
            find_sharing_labels(c, all, shared, None, &ALL).await,
        ] {
            assert_eq!(found.unwrap().content, ["item_shared"]);
        }
        let found = find_tags(c, all, shared, None, FilterTags::Both, &ALL)
            .await
            .unwrap()
            .content;
        assert_eq!(sorted(found), ["bt_shared", "st_shared"]);
        assert_eq!(
            find_languages(c, all, Some("J"), None, &ALL).await.unwrap().content,
            ["ja"]
        );

        let found = find_authors(c, all, None, Some("writer"), None, &ALL)
            .await
            .unwrap()
            .content;
        assert_eq!(found, [Author::new("item1", "writer")]);
        let found = find_authors_names(c, all, None, Some("inker"), None, &ALL)
            .await
            .unwrap()
            .content;
        assert_eq!(found, ["item2"]);
        let found = find_notable_entities(c, all, None, Some("power"), None, &ALL)
            .await
            .unwrap()
            .content;
        assert_eq!(found, [NotableEntity::new("power", "item1")]);
        let found = find_notable_entities_names(c, all, None, Some("team"), None, &ALL)
            .await
            .unwrap()
            .content;
        assert_eq!(found, ["item2"]);
    })
    .await;
}

#[tokio::test]
async fn pages() {
    on_all_databases(async |c| {
        setup_referential(c).await;
        let all = &SearchContext::anonymous();
        let requested = |number, size| Pageable::paged(number, size).sorted("ignored", true);
        let page = find_authors(c, all, None, None, None, &requested(0, 2)).await.unwrap();
        assert_eq!((page.content.len(), page.total), (2, 5));
        assert_eq!(page.pageable, Pageable::paged(0, 2).sorted("name", true));
        let page = find_authors(c, all, None, None, None, &ALL).await.unwrap();
        assert_eq!(
            (page.total, page.pageable),
            (5, Pageable::paged(0, 20).sorted("name", true))
        );
        let page = find_genres(c, all, None, None, &requested(0, 0)).await.unwrap();
        assert_eq!((page.content.len(), page.total), (0, 4));

        // the missing value is counted, but not returned
        let page = find_age_ratings(c, all, None, &requested(0, 2)).await.unwrap();
        assert_eq!((page.content, page.total), (vec![10], 4));
        assert_eq!(page.pageable.sort, Pageable::unpaged().sorted("ageRating", true).sort);
        let page = find_series_release_years(c, all, None, &requested(0, 2)).await.unwrap();
        assert_eq!(
            (page.content, page.total),
            (vec!["2004".to_string(), "2003".to_string()], 4)
        );
        assert_eq!(page.pageable.sort, Pageable::unpaged().sorted("year", false).sort);

        let page = find_all_publishers_paged(c, all, &requested(1, 3)).await.unwrap();
        assert_eq!((page.content.len(), page.total), (1, 4));
        assert_eq!(page.pageable, Pageable::paged(1, 3).sorted("name", true));
    })
    .await;
}

/// The functions without pages.
#[tokio::test]
async fn older_versions() {
    on_all_databases(async |c| {
        let s = setup_referential(c).await;
        let [lib1, lib2] = [0, 1].map(|i: usize| vec![s.libraries[i].id.clone()]);
        let both = [lib1.clone(), lib2.clone()].concat();
        let (col, list) = (s.collection.id.as_str(), s.read_list.id.as_str());
        let items = |v| visible(ITEMS, v);
        type Texts = Vec<String>;
        fn check(found: komga_db::Result<Texts>, expected: &[String]) {
            assert_eq!(sorted(found.unwrap()), expected);
        }

        for (name, context, v) in contexts(&s) {
            println!("{name}");
            let filter = &context;
            // values of the library 1, of both libraries, and of the collection
            let one = [v[0], false, v[2], v[3]];
            let in_collection = [false, v[1], false, v[3]];
            check(find_all_genres(c, filter).await, &items(v));
            check(find_all_genres_by_libraries(c, &lib1, filter).await, &items(one));
            check(find_all_genres_by_libraries(c, &both, filter).await, &items(v));
            check(
                find_all_genres_by_collection(c, col, filter).await,
                &items(in_collection),
            );
            check(find_all_publishers(c, filter).await, &items(v));
            check(find_all_publishers_by_libraries(c, &lib1, filter).await, &items(one));
            check(
                find_all_publishers_by_collection(c, col, filter).await,
                &items(in_collection),
            );
            check(find_all_sharing_labels(c, filter).await, &items(v));
            check(
                find_all_sharing_labels_by_libraries(c, &lib1, filter).await,
                &items(one),
            );
            check(
                find_all_sharing_labels_by_collection(c, col, filter).await,
                &items(in_collection),
            );
            check(find_all_authors_names_by_name(c, "ÎTEM", filter).await, &items(v));

            let languages = |v| visible([&["fr"], &["en"], &["ja"], &["sp"]], v);
            assert_eq!(find_all_languages(c, filter).await.unwrap(), languages(v));
            assert_eq!(
                find_all_languages_by_libraries(c, &lib1, filter).await.unwrap(),
                languages(one)
            );
            assert_eq!(
                find_all_languages_by_collection(c, col, filter).await.unwrap(),
                languages(in_collection)
            );
            let roles: [&[&str]; 4] = [&["writer"], &["inker", "translator"], &["penciller"], &["cover"]];
            assert_eq!(find_all_authors_roles(c, filter).await.unwrap(), visible(roles, v));

            let book_tags = |v| visible([&["bt1"], &["bt2"], &["bt_shared"], &["bt_10"]], v);
            let series_tags = |v| visible([&["st1"], &["st2"], &["st_shared"], &["st_10"]], v);
            let all_tags = |v| [book_tags(v), series_tags(v)].concat();
            check(find_all_book_tags(c, filter).await, &book_tags(v));
            check(
                find_all_book_tags_by_series(c, &s.series[0].id, filter).await,
                &book_tags([v[0], false, false, false]),
            );
            check(
                find_all_book_tags_by_read_list(c, list, filter).await,
                &book_tags([v[0], v[1], false, false]),
            );
            check(find_all_series_tags(c, filter).await, &series_tags(v));
            check(
                find_all_series_tags_by_library(c, &lib1[0], filter).await,
                &series_tags(one),
            );
            check(
                find_all_series_tags_by_collection(c, col, filter).await,
                &series_tags(in_collection),
            );
            check(find_all_series_and_book_tags(c, filter).await, &all_tags(v));
            check(
                find_all_series_and_book_tags_by_libraries(c, &lib1, filter).await,
                &all_tags(one),
            );
            check(
                find_all_series_and_book_tags_by_collection(c, col, filter).await,
                &all_tags(in_collection),
            );

            let names = |authors: komga_db::Result<Vec<Author>>| {
                let mut names: Vec<String> = authors.unwrap().into_iter().map(|a| a.name).collect();
                names.dedup();
                sorted(names)
            };
            assert_eq!(names(find_all_authors_by_name(c, "itém", filter).await), items(v));
            assert_eq!(
                names(find_all_authors_by_name_and_library(c, "item", &lib1[0], filter).await),
                items(one)
            );
            assert_eq!(
                names(find_all_authors_by_name_and_collection(c, "item", col, filter).await),
                items(in_collection)
            );
            let found = find_all_authors_by_name_and_series(c, "item", &s.series[0].id, filter).await;
            assert_eq!(names(found), items([v[0], false, false, false]));
        }

        let all = &SearchContext::anonymous();
        let of_libraries = |ids: &[String]| SearchContext {
            library_ids: Some(ids.to_vec()),
            ..SearchContext::anonymous()
        };
        let (only_lib1, in_both) = (&of_libraries(&lib1), &of_libraries(&both));
        assert_eq!(
            find_all_age_ratings(c, all).await.unwrap(),
            [None, Some(10), Some(18), Some(19)]
        );
        assert_eq!(
            find_all_age_ratings_by_libraries(c, &lib2, all).await.unwrap(),
            [None, Some(19)]
        );
        assert_eq!(
            find_all_age_ratings_by_libraries(c, &lib2, only_lib1).await.unwrap(),
            []
        );
        assert_eq!(
            find_all_age_ratings_by_collection(c, col, only_lib1).await.unwrap(),
            [Some(10)]
        );
        let dates = |d: Vec<chrono::NaiveDate>| d.iter().map(|d| d.to_string()).collect::<Vec<_>>();
        let found = find_all_series_release_dates(c, all).await.unwrap();
        assert_eq!(dates(found), ["2004-01-01", "2003-01-01", "2002-02-01", "2002-01-01"]);
        let found = find_all_series_release_dates_by_libraries(c, &lib2, all).await.unwrap();
        assert_eq!(dates(found), ["2002-02-01"]);
        let found = find_all_series_release_dates_by_collection(c, col, in_both)
            .await
            .unwrap();
        assert_eq!(dates(found), ["2004-01-01", "2002-02-01"]);
        assert_eq!(s.books.len(), 5);
    })
    .await;
}

#[tokio::test]
async fn order() {
    on_all_databases(async |c| {
        let library = create_library(c, "library").await;
        for (name, tag) in [("1", "zoé"), ("2", "Éa"), ("3", "eb"), ("4", "abc")] {
            let s = create_series(c, make_series(name, &library)).await;
            let book = add_book(c, &s, name).await;
            update_book_metadata(c, &book, |m| m.authors = vec![Author::new(tag, "writer")]).await;
            update_series_metadata(c, &s, |m| m.publisher = tag.into()).await;
            update_series_metadata(c, &s, |m| m.tags = tags(&[tag])).await;
        }
        let expected = ["abc", "Éa", "eb", "zoé"];
        let all = SearchContext::anonymous();
        assert_eq!(find_all_publishers(c, &all).await.unwrap(), expected);
        assert_eq!(find_all_authors_names_by_name(c, "", &all).await.unwrap(), expected);
        assert_eq!(
            find_authors_names(c, &all, None, None, None, &ALL)
                .await
                .unwrap()
                .content,
            expected
        );
        let expected = ["abc", "éa", "eb", "zoé"];
        assert_eq!(find_all_series_and_book_tags(c, &all).await.unwrap(), expected);
        assert_eq!(find_all_series_tags(c, &all).await.unwrap(), expected);
    })
    .await;
}
