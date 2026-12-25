//! Ports `ReadListDaoTest.kt`, and tests the functions which are only used by services.
use super::*;
use dao::read_list::*;
use komga_core::page::Pageable;
use komga_core::search::SearchContext;

fn list(name: &str, books: &[&Book]) -> ReadList {
    ReadList {
        book_ids: (0..).zip(books.iter().map(|b| b.id.clone())).collect(),
        ..ReadList::new(name)
    }
}

fn of_library(library: &Library) -> SearchContext {
    SearchContext {
        library_ids: Some(vec![library.id.clone()]),
        ..SearchContext::anonymous()
    }
}

#[tokio::test]
async fn insert_update_and_remove_books() {
    on_all_databases(async |c| {
        let (_, _, books) = setup_books::<10>(c).await;
        let all: Vec<&Book> = books.iter().collect();
        let empty = SearchContext::empty();
        let mut read_list = ReadList {
            summary: "summary".into(),
            ..list("MyReadList", &all)
        };
        insert(c, &read_list).await.unwrap();
        let created = find_by_id_or_null(c, &read_list.id, &empty).await.unwrap().unwrap();
        assert_close(created.created_date, now());
        assert_eq!(created.created_date, created.last_modified_date);
        read_list.created_date = created.created_date;
        read_list.last_modified_date = created.last_modified_date;
        assert_eq!(created, read_list);

        let other = list("Other", &all[..5]);
        insert(c, &other).await.unwrap();
        remove_book_from_all(c, &books[0].id).await.unwrap();
        for (id, count) in [(&read_list.id, 9), (&other.id, 4)] {
            let found = find_by_id_or_null(c, id, &empty).await.unwrap().unwrap();
            assert_eq!(found.book_ids.len(), count);
            assert!(!found.book_ids.values().any(|b| *b == books[0].id));
        }
        remove_books_from_all(c, &[books[1].id.clone(), books[2].id.clone()])
            .await
            .unwrap();
        let found = find_by_id_or_null(c, &other.id, &empty).await.unwrap().unwrap();
        assert_eq!(
            found.book_ids,
            [(3, books[3].id.clone()), (4, books[4].id.clone())].into()
        );

        let updated = ReadList {
            id: read_list.id.clone(),
            summary: "changed".into(),
            ordered: false,
            ..list("Updated", &all[..5])
        };
        update(c, &updated).await.unwrap();
        let found = find_by_id_or_null(c, &updated.id, &empty).await.unwrap().unwrap();
        assert_ne!(found.created_date, found.last_modified_date);
        assert_eq!(
            (found.name.as_str(), found.summary.as_str(), found.ordered),
            ("Updated", "changed", false)
        );
        assert_eq!(found.book_ids, updated.book_ids);

        assert_eq!(
            find_by_name_or_null(c, "UPDATED").await.unwrap().unwrap().id,
            updated.id
        );
        assert!(find_by_name_or_null(c, "x").await.unwrap().is_none());
        assert!(exists_by_name(c, "oTHER").await.unwrap() && !exists_by_name(c, "x").await.unwrap());
        assert!(find_all_empty(c).await.unwrap().is_empty());
        let empty_list = list("Empty", &[]);
        insert(c, &empty_list).await.unwrap();
        let found = find_all_empty(c).await.unwrap();
        assert_eq!(
            (found.len(), &found[0].id, found[0].filtered),
            (1, &empty_list.id, false)
        );
        assert_eq!(count(c).await.unwrap(), 3);
        delete(c, &empty_list.id).await.unwrap();
        delete_by_ids(c, std::slice::from_ref(&other.id)).await.unwrap();
        assert_eq!(count(c).await.unwrap(), 1);
        delete_all(c).await.unwrap();
        assert_eq!(count(c).await.unwrap(), 0);
    })
    .await;
}

#[tokio::test]
async fn libraries() {
    on_all_databases(async |c| {
        let libraries = [create_library(c, "1").await, create_library(c, "2").await];
        let mut books = vec![];
        for library in &libraries {
            let series = create_series(c, make_series(&library.name, library)).await;
            books.push(add_book(c, &series, &format!("Book{}", library.name)).await);
        }
        let lists = [
            list("readList1", &[&books[0]]),
            list("readList2", &[&books[1]]),
            list("readListBoth", &[&books[0], &books[1]]),
        ];
        for l in &lists {
            insert(c, l).await.unwrap();
        }
        let all = SearchContext::anonymous();
        let [id1, id2] = [0, 1].map(|i: usize| vec![libraries[i].id.clone()]);
        let both = [id1.clone(), id2.clone()].concat();
        // context, libraries, names, and books of the list with both
        for (context, belongs_to, expected, in_both) in [
            (
                of_library(&libraries[0]),
                &id1,
                vec!["readList1", "readListBoth"],
                vec![0],
            ),
            (all.clone(), &id1, vec!["readList1", "readListBoth"], vec![0, 1]),
            (
                of_library(&libraries[1]),
                &id2,
                vec!["readList2", "readListBoth"],
                vec![1],
            ),
            (all.clone(), &id2, vec!["readList2", "readListBoth"], vec![0, 1]),
            (
                all.clone(),
                &both,
                vec!["readList1", "readList2", "readListBoth"],
                vec![0, 1],
            ),
        ] {
            for pageable in [Pageable::unpaged(), Pageable::paged(0, 20)] {
                let found = find_all(c, &context, &pageable, Some(belongs_to), None).await.unwrap();
                assert_eq!(found.total, expected.len() as u64);
                let names: Vec<&str> = found.content.iter().map(|r| r.name.as_str()).collect();
                assert_eq!(names, expected);
                let found = found.content.last().unwrap();
                let book_ids: Vec<&String> = found.book_ids.values().collect();
                assert_eq!(book_ids, in_both.iter().map(|i| &books[*i].id).collect::<Vec<_>>());
                assert_eq!(found.filtered, in_both.len() == 1);
            }
        }
        // without filters, empty lists are returned
        insert(c, &list("empty", &[])).await.unwrap();
        assert_eq!(
            find_all(c, &all, &Pageable::paged(0, 1), None, None)
                .await
                .unwrap()
                .total,
            4
        );
        let first = of_library(&libraries[0]);
        assert_eq!(
            find_all(c, &first, &Pageable::paged(0, 1), None, None)
                .await
                .unwrap()
                .total,
            2
        );
        assert!(find_by_id_or_null(c, &lists[1].id, &first).await.unwrap().is_none());
        assert!(
            find_by_id_or_null(c, &lists[2].id, &first)
                .await
                .unwrap()
                .unwrap()
                .filtered
        );

        let containing = find_all_containing_book_id(c, &books[1].id, &all).await.unwrap();
        assert_eq!(containing.len(), 2);
        // like in the original, a list is found with a book from a library that the user can't see
        let containing = find_all_containing_book_id(c, &books[1].id, &first).await.unwrap();
        assert_eq!((containing.len(), &containing[0].id), (1, &lists[2].id));
    })
    .await;
}

#[tokio::test]
async fn restrictions_and_search() {
    on_all_databases(async |c| {
        let library = create_library(c, "1").await;
        let mut books = vec![];
        for (name, age) in [("a", None), ("b", Some(18))] {
            let series = create_series(c, make_series(name, &library)).await;
            update_series_metadata(c, &series, |m| m.age_rating = age).await;
            books.push(add_book(c, &series, name).await);
        }
        let lists = [
            list("Éa", &[&books[0]]),
            list("zb", &[&books[1]]),
            list("eb", &[&books[1], &books[0]]),
            list("empty", &[]),
        ];
        for l in &lists {
            insert(c, l).await.unwrap();
        }
        let none: [&str; 0] = [];
        let age = |restriction| SearchContext {
            restrictions: ContentRestrictions::new(Some(AgeRestriction { age: 18, restriction }), none, none),
            ..SearchContext::anonymous()
        };
        let by_name = Pageable::paged(0, 20).sorted("name", true);
        let names = |p: komga_core::page::Page<ReadList>| p.content.into_iter().map(|r| r.name).collect::<Vec<_>>();
        // like in the original, empty lists are visible when an age is excluded
        for (restriction, expected) in [
            (AllowExclude::Exclude, vec!["Éa", "eb", "empty"]),
            (AllowExclude::AllowOnly, vec!["eb", "zb"]),
        ] {
            let context = age(restriction);
            let found = find_all(c, &context, &by_name, None, None).await.unwrap();
            assert_eq!(found.total, expected.len() as u64);
            let both = found.content.iter().find(|r| r.name == "eb").unwrap();
            assert!(both.filtered && both.book_ids.len() == 1);
            assert_eq!(names(found), expected);
        }
        let excluded = age(AllowExclude::Exclude);
        assert!(
            find_all_containing_book_id(c, &books[1].id, &excluded)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            find_all_containing_book_id(c, &books[0].id, &excluded)
                .await
                .unwrap()
                .len(),
            2
        );

        let all = SearchContext::anonymous();
        let found = Some(vec![lists[1].id.clone(), lists[0].id.clone(), "x".into()]);
        for (pageable, expected) in [
            (Pageable::unpaged().sorted("relevance", true), ["zb", "Éa"]),
            (Pageable::unpaged().sorted("relevance", false), ["Éa", "zb"]),
            (Pageable::unpaged().sorted("name", false), ["zb", "Éa"]),
        ] {
            let page = find_all(c, &all, &pageable, None, found.clone()).await.unwrap();
            assert_eq!(page.pageable.sort, pageable.sort);
            assert_eq!(names(page), expected);
        }
        assert_eq!(find_all(c, &all, &by_name, None, Some(vec![])).await.unwrap().total, 0);
        for property in ["createdDate", "lastModifiedDate"] {
            let pageable = Pageable::paged(0, 1).sorted(property, true);
            assert_eq!(find_all(c, &all, &pageable, None, None).await.unwrap().total, 4);
        }
    })
    .await;
}
