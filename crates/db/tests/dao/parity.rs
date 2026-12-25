//! Ports the tests of `DatabaseParityTest.kt` which are not covered by the tests of each module.
use super::*;
use komga_core::page::{Page, Pageable};
use komga_core::search::{SearchContext, SeriesSearch};

const NAMES: [&str; 5] = ["éclair", "Zorro", "Eclipse", "abc", "_1"];

async fn setup_parity(c: &mut Conn) -> (Vec<Series>, Vec<Book>, KomgaUser) {
    let library = create_library(c, "library").await;
    let user = create_user(c, KomgaUser::new("parity@example.org", "")).await;
    let (mut series, mut books) = (vec![], vec![]);
    for (i, name) in NAMES.iter().enumerate() {
        let s = create_series(c, make_series(name, &library)).await;
        let book = add_book(c, &s, &format!("book {name}")).await;
        update_series_metadata(c, &s, |m| m.age_rating = (*name != "abc").then_some(10)).await;
        update_book_metadata(c, &book, |m| {
            m.release_date = if i < 2 {
                None
            } else {
                chrono::NaiveDate::from_ymd_opt(2000 + i as i32, 1, 1)
            };
            m.authors = vec![
                Author::new("Émile Zola", "writer"),
                Author::new(&format!("bob {i}"), "writer"),
            ];
        })
        .await;
        series.push(s);
        books.push(book);
    }
    (series, books, user)
}

#[tokio::test]
async fn authors_ignore_case_and_accents() {
    on_all_databases(async |c| {
        let (_, _, user) = setup_parity(c).await;
        let context = SearchContext::new(&user);
        let all = Pageable::unpaged();
        let find = dao::referential::find_authors_names;
        for search in ["emile", "ÉMILE", "émile z", "ZOLA"] {
            let found = find(c, &context, Some(search), None, None, &all).await.unwrap();
            assert_eq!(found.content, ["Émile Zola"], "{search}");
        }
        let found = find(c, &context, None, None, None, &all).await.unwrap();
        assert_eq!(
            found.content,
            ["bob 0", "bob 1", "bob 2", "bob 3", "bob 4", "Émile Zola"]
        );
    })
    .await;
}

#[tokio::test]
async fn sort_by_name_and_nullable_fields() {
    on_all_databases(async |c| {
        let (_, books, user) = setup_parity(c).await;
        let context = SearchContext::new(&user);
        let search = SeriesSearch::default();
        let names = |p: Page<komga_core::dto::SeriesDto>| p.content.into_iter().map(|s| s.name).collect::<Vec<_>>();
        let page = Pageable::paged(0, 20).sorted("name", true);
        let found = dao::series_dto::find_all(c, &search, &context, &page, None)
            .await
            .unwrap();
        assert_eq!(names(found), ["_1", "abc", "éclair", "Eclipse", "Zorro"]);

        for (ascending, expected) in [
            (true, [None, None, Some(2002), Some(2003), Some(2004)]),
            (false, [Some(2004), Some(2003), Some(2002), None, None]),
        ] {
            let page = Pageable::paged(0, 20).sorted("metadata.releaseDate", ascending);
            let found = dao::book_dto::find_all(c, None, &context, &page, None).await.unwrap();
            let years = found.content.iter().map(|b| b.metadata.release_date);
            let years: Vec<_> = years.map(|d| d.map(|d| chrono::Datelike::year(&d))).collect();
            assert_eq!(years, expected);
        }
        let ages = dao::referential::find_age_ratings(c, &context, None, &Pageable::unpaged())
            .await
            .unwrap();
        assert_eq!(ages.content, [10]);

        read(c, &books[3], &user, true).await;
        let page = Pageable::paged(0, 20).sorted("readDate", false);
        let found = dao::series_dto::find_all(c, &search, &context, &page, None)
            .await
            .unwrap();
        assert_eq!(
            (found.content[0].name.as_str(), found.content[0].books_read_count),
            ("abc", 1)
        );
    })
    .await;
}

/// Ids of all the elements, with pages of 2 elements.
macro_rules! browse {
    ($pageable:expr, $find:expr) => {{
        let mut ids = vec![];
        for number in 0.. {
            let mut pageable: Pageable = $pageable;
            pageable.page = Some((number, 2));
            let page = $find(pageable).await.unwrap();
            if page.content.is_empty() {
                break;
            }
            ids.extend(page.content.into_iter().map(|e| e.id));
        }
        ids
    }};
}

#[tokio::test]
async fn ties_are_sorted_by_id() {
    on_all_databases(async |c| {
        let (series, books, user) = setup_parity(c).await;
        let context = &SearchContext::new(&user);
        let series_ids = sorted(series.iter().map(|s| s.id.clone()));
        let book_ids = sorted(books.iter().map(|b| b.id.clone()));
        let (mut collections, mut read_lists) = (vec![], vec![]);
        for i in 0..30 {
            let collection = SeriesCollection {
                series_ids: series_ids.clone(),
                ..SeriesCollection::new(format!("tie {i}"))
            };
            dao::series_collection::insert(c, &collection).await.unwrap();
            collections.push(collection);
            let read_list = ReadList::new(format!("tie {i}"));
            dao::read_list::insert(c, &read_list).await.unwrap();
            read_lists.push(read_list);
        }
        // PostgreSQL moves updated rows, and would return them in a different order
        for s in series.iter().rev() {
            let series = dao::series::find_by_id_or_null(c, &s.id).await.unwrap().unwrap();
            dao::series::update(c, &series, true).await.unwrap();
        }
        for b in books.iter().rev() {
            dao::book::update(c, b).await.unwrap();
        }
        for (collection, read_list) in collections.iter().zip(&read_lists).rev() {
            dao::series_collection::update(c, collection).await.unwrap();
            dao::read_list::update(c, read_list).await.unwrap();
        }

        let by = |property| Pageable::unpaged().sorted(property, true);
        let search = &SeriesSearch::default();
        let found = browse!(by("media.status"), async |p| {
            dao::book_dto::find_all(c, None, context, &p, None).await
        });
        assert_eq!(found, book_ids);
        let found = browse!(by("booksCount"), async |p| {
            dao::series_dto::find_all(c, search, context, &p, None).await
        });
        assert_eq!(found, series_ids);
        let found = browse!(Pageable::unpaged(), async |p| {
            dao::series_collection::find_all(c, context, &p, None, None).await
        });
        assert_eq!(found, sorted(collections.iter().map(|c| c.id.clone())));
        let found = browse!(Pageable::unpaged(), async |p| {
            dao::read_list::find_all(c, context, &p, None, None).await
        });
        assert_eq!(found, sorted(read_lists.iter().map(|r| r.id.clone())));
    })
    .await;
}
