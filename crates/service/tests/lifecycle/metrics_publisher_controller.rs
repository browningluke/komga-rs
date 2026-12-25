//! `MetricsPublisherController.kt` has no tests in Kotlin.
use super::tasks::wait_for_tasks;
use super::*;
use komga_service::metrics_publisher_controller::{EntityCounts, push_all_metrics};
use komga_service::{library_lifecycle, read_list_lifecycle, search_index_lifecycle, series_collection_lifecycle};
use std::collections::HashMap;

/// Waits until the background job has counted.
async fn wait_for(s: &Services, expected: &EntityCounts) {
    for _ in 0..200 {
        if s.entity_metrics.get() == *expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(s.entity_metrics.get(), *expected);
}

fn by_library(values: &[(&Library, i64)]) -> HashMap<String, i64> {
    values.iter().map(|(l, v)| (l.id.clone(), *v)).collect()
}

#[tokio::test]
async fn entities_are_counted_by_library() {
    on_all_databases(async |s, dir| {
        push_all_metrics(&s).await.unwrap();
        assert_eq!(s.entity_metrics.get(), EntityCounts::default());

        let first = insert_library(&s, &dir.join("first")).await;
        let second = insert_library(&s, &dir.join("second")).await;
        let empty = insert_library(&s, &dir.join("empty")).await;
        write(&dir.join("first/a/1.cbz"), "12345");
        write(&dir.join("first/a/2.cbz"), "123");
        write(&dir.join("first/a/cover.jpg"), "x");
        write(&dir.join("second/b/1.cbz"), "1");
        for library in [&first, &second, &empty] {
            scan(&s, library).await;
        }
        push_all_metrics(&s).await.unwrap();
        let expected = EntityCounts {
            libraries: 3,
            series: by_library(&[(&first, 1), (&second, 1)]),
            books: by_library(&[(&first, 2), (&second, 1)]),
            books_filesize: by_library(&[(&first, 8), (&second, 1)]),
            sidecars: by_library(&[(&first, 1)]),
            ..Default::default()
        };
        assert_eq!(s.entity_metrics.get(), expected);
    })
    .await;
}

#[tokio::test]
async fn metrics_are_updated_by_events() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let (series, books) = add_series(&s, &library, "series", &["1", "2"]).await;
        search_index_lifecycle::rebuild_index(&s, None).await.unwrap();
        clear_tasks(&s).await;
        s.start().await.unwrap();
        wait_for_tasks(&s).await;
        let mut expected = EntityCounts {
            libraries: 1,
            series: by_library(&[(&library, 1)]),
            books: by_library(&[(&library, 2)]),
            books_filesize: by_library(&[(&library, 0)]),
            ..Default::default()
        };
        wait_for(&s, &expected).await;

        let collection = SeriesCollection {
            series_ids: vec![series.id.clone()],
            ..SeriesCollection::new("collection")
        };
        series_collection_lifecycle::add_collection(&s, &collection)
            .await
            .unwrap();
        let read_list = ReadList {
            book_ids: [(0, books[0].id.clone())].into(),
            ..ReadList::new("list")
        };
        read_list_lifecycle::add_read_list(&s, &read_list).await.unwrap();
        (expected.collections, expected.read_lists) = (1, 1);
        wait_for(&s, &expected).await;
        series_collection_lifecycle::delete_collection(&s, collection)
            .await
            .unwrap();
        expected.collections = 0;
        wait_for(&s, &expected).await;

        // the read list stays, without its book
        library_lifecycle::delete_library(&s, &library).await.unwrap();
        let expected = EntityCounts {
            read_lists: 1,
            ..Default::default()
        };
        wait_for(&s, &expected).await;
    })
    .await;
}
