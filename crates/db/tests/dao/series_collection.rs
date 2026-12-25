//! Ports `SeriesCollectionDaoTest.kt`, and tests the functions which are only used by services.
use super::*;
use dao::series_collection::*;
use komga_core::page::Pageable;
use komga_core::search::SearchContext;

fn collection(name: &str, series: &[&Series]) -> SeriesCollection {
    SeriesCollection {
        series_ids: series.iter().map(|s| s.id.clone()).collect(),
        ..SeriesCollection::new(name)
    }
}

#[tokio::test]
async fn insert_update_and_remove_series() {
    on_all_databases(async |c| {
        let library = create_library(c, "library").await;
        let mut series = vec![];
        for i in 0..10 {
            series.push(create_series(c, make_series(&format!("Series {i}"), &library)).await);
        }
        let all: Vec<&Series> = series.iter().rev().collect();
        let empty = SearchContext::empty();
        let mut first = collection("MyCollection", &all);
        insert(c, &first).await.unwrap();
        let created = find_by_id_or_null(c, &first.id, &empty).await.unwrap().unwrap();
        assert_close(created.created_date, now());
        assert_eq!(created.created_date, created.last_modified_date);
        first.created_date = created.created_date;
        first.last_modified_date = created.last_modified_date;
        assert_eq!(created, first);

        let second = collection("MyCollection2", &all[..5]);
        insert(c, &second).await.unwrap();
        remove_series_from_all(c, &all[0].id).await.unwrap();
        for (id, count) in [(&first.id, 9), (&second.id, 4)] {
            let found = find_by_id_or_null(c, id, &empty).await.unwrap().unwrap();
            assert_eq!(found.series_ids.len(), count);
            assert!(!found.series_ids.contains(&all[0].id));
        }
        remove_all_series_from_all(c, &[all[1].id.clone(), all[2].id.clone()])
            .await
            .unwrap();
        let found = find_by_id_or_null(c, &second.id, &empty).await.unwrap().unwrap();
        assert_eq!(found.series_ids, [all[3].id.clone(), all[4].id.clone()]);

        let updated = SeriesCollection {
            id: first.id.clone(),
            ordered: true,
            ..collection("Updated", &all[..5])
        };
        update(c, &updated).await.unwrap();
        let found = find_by_id_or_null(c, &updated.id, &empty).await.unwrap().unwrap();
        assert_ne!(found.created_date, found.last_modified_date);
        assert_eq!((found.name.as_str(), found.ordered), ("Updated", true));
        assert_eq!(found.series_ids, updated.series_ids);

        assert_eq!(
            find_by_name_or_null(c, "UPDATED").await.unwrap().unwrap().id,
            updated.id
        );
        assert!(find_by_name_or_null(c, "x").await.unwrap().is_none());
        assert!(exists_by_name(c, "mycollection2").await.unwrap() && !exists_by_name(c, "x").await.unwrap());
        let empty_collection = collection("Empty", &[]);
        insert(c, &empty_collection).await.unwrap();
        let found = find_all_empty(c).await.unwrap();
        assert_eq!((found.len(), &found[0].id), (1, &empty_collection.id));
        delete(c, &empty_collection.id).await.unwrap();
        delete_by_ids(c, std::slice::from_ref(&second.id)).await.unwrap();
        assert_eq!(count(c).await.unwrap(), 1);
        delete_all(c).await.unwrap();
        assert_eq!(count(c).await.unwrap(), 0);
    })
    .await;
}

#[tokio::test]
async fn libraries_restrictions_and_search() {
    on_all_databases(async |c| {
        let libraries = [create_library(c, "1").await, create_library(c, "2").await];
        let series = [
            create_series(c, make_series("Series1", &libraries[0])).await,
            create_series(c, make_series("Series2", &libraries[1])).await,
        ];
        update_series_metadata(c, &series[1], |m| m.sharing_labels = tags(&["kids"])).await;
        let collections = [
            collection("collection1", &[&series[0]]),
            collection("collection2", &[&series[1]]),
            collection("collectionBoth", &[&series[0], &series[1]]),
        ];
        for collection in &collections {
            insert(c, collection).await.unwrap();
        }
        let all = SearchContext::anonymous();
        let [id1, id2] = [0, 1].map(|i: usize| vec![libraries[i].id.clone()]);
        let both = [id1.clone(), id2.clone()].concat();
        let of = |ids: &Vec<String>| SearchContext {
            library_ids: Some(ids.clone()),
            ..all.clone()
        };
        let none: [&str; 0] = [];
        let label = SearchContext {
            restrictions: ContentRestrictions::new(None, ["kids"], none),
            ..all.clone()
        };
        for (context, belongs_to, expected, in_both) in [
            (of(&id1), Some(&id1), vec!["collection1", "collectionBoth"], vec![0]),
            (
                all.clone(),
                Some(&id1),
                vec!["collection1", "collectionBoth"],
                vec![0, 1],
            ),
            (of(&id2), Some(&id2), vec!["collection2", "collectionBoth"], vec![1]),
            (
                all.clone(),
                Some(&id2),
                vec!["collection2", "collectionBoth"],
                vec![0, 1],
            ),
            (
                all.clone(),
                Some(&both),
                vec!["collection1", "collection2", "collectionBoth"],
                vec![0, 1],
            ),
            (
                all.clone(),
                None,
                vec!["collection1", "collection2", "collectionBoth"],
                vec![0, 1],
            ),
            (label.clone(), None, vec!["collection2", "collectionBoth"], vec![1]),
        ] {
            for pageable in [Pageable::unpaged(), Pageable::paged(0, 20)] {
                let belongs_to = belongs_to.map(|b| b.as_slice());
                let found = find_all(c, &context, &pageable, belongs_to, None).await.unwrap();
                assert_eq!(found.total, expected.len() as u64);
                let names: Vec<&str> = found.content.iter().map(|r| r.name.as_str()).collect();
                assert_eq!(names, expected);
                let found = found.content.last().unwrap();
                let series_ids: Vec<&String> = in_both.iter().map(|i: &usize| &series[*i].id).collect();
                assert_eq!(found.series_ids.iter().collect::<Vec<_>>(), series_ids);
                assert_eq!(found.filtered, in_both.len() == 1);
            }
        }
        assert_eq!(
            find_all_containing_series_id(c, &series[1].id, &all)
                .await
                .unwrap()
                .len(),
            2
        );
        let containing = find_all_containing_series_id(c, &series[1].id, &of(&id1))
            .await
            .unwrap();
        assert_eq!((containing.len(), containing[0].filtered), (1, true));
        assert!(
            find_all_containing_series_id(c, &series[0].id, &label)
                .await
                .unwrap()
                .is_empty()
        );

        let found = Some([1, 2, 0].map(|i: usize| collections[i].id.clone()).to_vec());
        for (sort, ascending, expected) in [
            ("relevance", true, ["collection2", "collectionBoth", "collection1"]),
            ("name", false, ["collectionBoth", "collection2", "collection1"]),
        ] {
            let pageable = Pageable::paged(0, 5).sorted(sort, ascending);
            let page = find_all(c, &all, &pageable, None, found.clone()).await.unwrap();
            assert_eq!(page.pageable, pageable);
            assert_eq!(page.content.into_iter().map(|c| c.name).collect::<Vec<_>>(), expected);
        }
        assert_eq!(
            find_all(c, &all, &Pageable::unpaged(), None, Some(vec![]))
                .await
                .unwrap()
                .total,
            0
        );
    })
    .await;
}
