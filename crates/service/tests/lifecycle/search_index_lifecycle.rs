//! Ports `SearchIndexLifecycleTest.kt`.
use super::*;
use komga_core::task::LuceneEntity;
use komga_service::search_index_lifecycle::rebuild_index;
use komga_service::{book_lifecycle, read_list_lifecycle, series_collection_lifecycle, series_lifecycle};

/// Waits until the index has the expected results, because it's updated in the background.
async fn finds(s: &Services, text: &str, entity: LuceneEntity, expected: &[&str]) {
    let mut found = vec![];
    for _ in 0..200 {
        s.search_index.commit().unwrap();
        found = s.search_index.search_entities_ids(Some(text), entity).unwrap();
        if found == expected {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{entity} {text}: {found:?} instead of {expected:?}");
}

/// The index is empty and complete, so nothing is rebuilt.
async fn on_started(test: impl AsyncFn(Services, Library)) {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        rebuild_index(&s, None).await.unwrap();
        s.start().await.unwrap();
        test(s, library).await;
    })
    .await;
}

#[tokio::test]
async fn books_are_added_updated_and_deleted() {
    on_started(async |s, library| {
        let (_, books) = add_series(&s, &library, "Series", &["book"]).await;
        let id = books[0].id.as_str();
        finds(&s, "book", LuceneEntity::Book, &[id]).await;
        edit(&s, async |c| {
            let mut metadata = dao::book_metadata::find_by_id(c, id).await?;
            metadata.title = "updated".to_owned();
            dao::book_metadata::update(c, &metadata).await
        })
        .await;
        s.events.publish(DomainEvent::BookUpdated(books[0].clone()));
        finds(&s, "updated", LuceneEntity::Book, &[id]).await;
        finds(&s, "book", LuceneEntity::Book, &[]).await;
        book_lifecycle::delete_one(&s, books[0].clone()).await.unwrap();
        finds(&s, "updated", LuceneEntity::Book, &[]).await;
    })
    .await;
}

#[tokio::test]
async fn series_are_added_updated_and_deleted() {
    on_started(async |s, library| {
        let (series, _) = add_series(&s, &library, "Series", &[]).await;
        let id = series.id.as_str();
        finds(&s, "series", LuceneEntity::Series, &[id]).await;
        edit(&s, async |c| {
            let mut metadata = dao::series_metadata::find_by_id(c, id).await?;
            metadata.title = "updated".to_owned();
            metadata.title_sort = "updated".to_owned();
            dao::series_metadata::update(c, &metadata).await
        })
        .await;
        s.events.publish(DomainEvent::SeriesUpdated(series.clone()));
        finds(&s, "updated", LuceneEntity::Series, &[id]).await;
        finds(&s, "series", LuceneEntity::Series, &[]).await;
        series_lifecycle::delete_many(&s, vec![series.clone()]).await.unwrap();
        finds(&s, "updated", LuceneEntity::Series, &[]).await;
    })
    .await;
}

#[tokio::test]
async fn collections_and_read_lists_are_added_updated_and_deleted() {
    on_started(async |s, _| {
        let mut collection = SeriesCollection::new("collection");
        let mut read_list = ReadList::new("readlist");
        series_collection_lifecycle::add_collection(&s, &collection)
            .await
            .unwrap();
        read_list_lifecycle::add_read_list(&s, &read_list).await.unwrap();
        finds(&s, "collection", LuceneEntity::Collection, &[&collection.id]).await;
        finds(&s, "readlist", LuceneEntity::ReadList, &[&read_list.id]).await;
        collection.name = "updated".to_owned();
        read_list.name = "updated".to_owned();
        series_collection_lifecycle::update_collection(&s, collection.clone(), true)
            .await
            .unwrap();
        read_list_lifecycle::update_read_list(&s, read_list.clone(), true)
            .await
            .unwrap();
        finds(&s, "updated", LuceneEntity::Collection, &[&collection.id]).await;
        finds(&s, "collection", LuceneEntity::Collection, &[]).await;
        finds(&s, "updated", LuceneEntity::ReadList, &[&read_list.id]).await;
        finds(&s, "readlist", LuceneEntity::ReadList, &[]).await;
        series_collection_lifecycle::delete_collection(&s, collection)
            .await
            .unwrap();
        read_list_lifecycle::delete_read_list(&s, read_list).await.unwrap();
        finds(&s, "updated", LuceneEntity::Collection, &[]).await;
        finds(&s, "updated", LuceneEntity::ReadList, &[]).await;
    })
    .await;
}

#[tokio::test]
async fn the_index_is_built_from_the_database() {
    on_all_databases(async |s, dir| {
        let mut library = insert_library(&s, &dir.join("library")).await;
        library.oneshots_directory = Some("oneshots".to_owned());
        edit(&s, async |c| dao::library::update(c, &library).await).await;
        write(&dir.join("library/oneshots/single.cbz"), "");
        write(&dir.join("library/series/book.cbz"), "");
        scan(&s, &library).await;
        let single = book_named(&s, "single").await;
        edit(&s, async |c| {
            let mut metadata = dao::series_metadata::find_by_id(c, &single.series_id).await?;
            metadata.publisher = "publisher".to_owned();
            dao::series_metadata::update(c, &metadata).await
        })
        .await;
        assert_eq!(s.search_index.version(), None);

        // not enough to be complete
        rebuild_index(&s, Some(&[LuceneEntity::Series])).await.unwrap();
        assert_eq!(s.search_index.version(), None);
        for _ in 0..2 {
            rebuild_index(&s, None).await.unwrap();
        }
        assert_eq!(s.search_index.version(), Some(8));
        // oneshot books have fields of their series
        finds(&s, "publisher:publisher", LuceneEntity::Book, &[&single.id]).await;
        finds(&s, "oneshot:true", LuceneEntity::Book, &[&single.id]).await;
        finds(&s, "book", LuceneEntity::Book, &[&book_named(&s, "book").await.id]).await;
        finds(&s, "oneshot:true", LuceneEntity::Series, &[&single.series_id]).await;
    })
    .await;
}

/// What was published before the shutdown is still found after a restart.
#[tokio::test]
async fn changes_are_written_at_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let settings = vec![("komga.lucene.commit-delay", "1h".to_owned())];
    let s = open(&settings, dir.path()).await;
    let library = insert_library(&s, &dir.path().join("library")).await;
    s.start().await.unwrap();
    let names: Vec<String> = (0..100).map(|i| format!("book{i:03}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let (_, books) = add_series(&s, &library, "series", &names).await;
    s.shutdown().await;

    let s = open(&settings, dir.path()).await;
    let found = s
        .search_index
        .search_entities_ids(Some("book099"), LuceneEntity::Book)
        .unwrap();
    assert_eq!(found, [books[99].id.clone()]);
    s.shutdown().await;
}
