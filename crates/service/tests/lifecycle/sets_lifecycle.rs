//! Collections and read lists. The original only tests them through the controllers.
use super::*;
use komga_core::Error;
use komga_core::search::SearchContext;
use komga_media::image::analyzer::get_dimension;
use komga_service::{book_lifecycle, read_list_lifecycle as read_lists, series_collection_lifecycle as collections};

#[tokio::test]
async fn collections_are_created_and_updated() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let (series1, _) = add_series(&s, &library, "1", &[]).await;
        let (series2, _) = add_series(&s, &library, "2", &[]).await;
        let mut events = s.events.subscribe();
        for series in [&series1, &series2, &series2] {
            collections::add_series_to_collection(&s, "Name", series).await.unwrap();
        }
        assert_eq!(kinds(&received(&mut events)), ["CollectionAdded", "CollectionUpdated"]);
        let find = async || {
            dao::series_collection::find_by_name_or_null(&mut conn(&s).await, "name")
                .await
                .unwrap()
        };
        let mut collection = find().await.unwrap();
        assert_eq!(collection.series_ids, [series1.id.clone(), series2.id.clone()]);

        let duplicate = collections::add_collection(&s, &SeriesCollection::new("NAME")).await;
        assert!(matches!(duplicate, Err(Error::DuplicateName { .. })));
        let other = collections::add_collection(&s, &SeriesCollection::new("other"))
            .await
            .unwrap();
        let renamed = SeriesCollection {
            name: "name".to_owned(),
            ..other.clone()
        };
        let duplicate = collections::update_collection(&s, renamed, true).await;
        assert!(matches!(duplicate, Err(Error::DuplicateName { .. })));
        // only the case changes
        collection.name = "NAME".to_owned();
        collections::update_collection(&s, collection.clone(), true)
            .await
            .unwrap();
        let missing = collections::update_collection(&s, SeriesCollection::new("missing"), true).await;
        assert!(matches!(missing, Err(Error::InvalidArgument(_))));

        received(&mut events);
        collections::delete_empty_collections(&s).await.unwrap();
        collections::delete_empty_collections(&s).await.unwrap();
        let events = received(&mut events);
        assert!(matches!(&*events[0], DomainEvent::CollectionDeleted(c) if c.id == other.id));
        assert_eq!(events.len(), 1);
        collections::delete_collection(&s, collection).await.unwrap();
        assert!(find().await.is_none());
    })
    .await;
}

#[tokio::test]
async fn books_are_added_to_read_lists_at_their_number_or_at_the_end() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let (_, books) = add_series(&s, &library, "series", &["1", "2", "3", "4", "5"]).await;
        for (book, number) in books.iter().zip([Some(5), Some(2), Some(5), None, Some(-1)]) {
            for _ in 0..2 {
                read_lists::add_book_to_read_list(&s, "Name", book, number)
                    .await
                    .unwrap();
            }
        }
        let find = async |name| {
            dao::read_list::find_by_name_or_null(&mut conn(&s).await, name)
                .await
                .unwrap()
        };
        let read_list = find("name").await.unwrap();
        let id = |i: usize| books[i].id.clone();
        let expected = [(-1, id(4)), (2, id(1)), (5, id(0)), (6, id(2)), (7, id(3))];
        assert_eq!(read_list.book_ids, expected.into());

        read_lists::add_read_list(&s, &ReadList::new("empty")).await.unwrap();
        read_lists::add_book_to_read_list(&s, "empty", &books[0], None)
            .await
            .unwrap();
        assert_eq!(find("empty").await.unwrap().book_ids, [(0, id(0))].into());
        read_lists::add_book_to_read_list(&s, "new", &books[0], None)
            .await
            .unwrap();
        assert_eq!(find("new").await.unwrap().book_ids, [(0, id(0))].into());

        let duplicate = read_lists::add_read_list(&s, &ReadList::new("NAME")).await;
        assert!(matches!(duplicate, Err(Error::DuplicateName { .. })));
        let renamed = ReadList {
            name: "new".to_owned(),
            ..read_list.clone()
        };
        let duplicate = read_lists::update_read_list(&s, renamed, true).await;
        assert!(matches!(duplicate, Err(Error::DuplicateName { .. })));
        read_lists::delete_read_list(&s, read_list).await.unwrap();
        assert!(find("name").await.is_none());
        read_lists::add_read_list(&s, &ReadList::new("empty 2")).await.unwrap();
        read_lists::delete_empty_read_lists(&s).await.unwrap();
        assert!(find("empty 2").await.is_none() && find("new").await.is_some());
    })
    .await;
}

#[tokio::test]
async fn posters_are_uploaded_or_made_from_the_content() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let (series, books) = add_series(&s, &library, "series", &["1", "2"]).await;
        for book in &books {
            let thumbnail = Thumbnail {
                thumbnail: Some(png(30, 40)),
                ..uploaded_thumbnail(&book.id)
            };
            book_lifecycle::add_thumbnail_for_book(&s, thumbnail, MarkSelectedPreference::Yes)
                .await
                .unwrap();
        }
        let mut collection = SeriesCollection::new("collection");
        let mut read_list = ReadList::new("read list");
        // the original never answers when they are empty
        for _ in 0..2 {
            let posters = [
                collections::get_thumbnail_bytes(&s, &collection, "user").await.unwrap(),
                read_lists::get_thumbnail_bytes(&s, &read_list).await.unwrap(),
            ];
            for poster in posters {
                assert_eq!(
                    get_dimension(&poster),
                    Some(Dimension {
                        width: 212,
                        height: 300
                    })
                );
            }
            collection.series_ids = vec![series.id.clone()];
            read_list.book_ids = (0..).zip(books.iter().map(|b| b.id.clone())).collect();
        }

        let collection = collections::add_collection(&s, &collection).await.unwrap();
        let read_list = read_lists::add_read_list(&s, &read_list).await.unwrap();
        let mut events = s.events.subscribe();
        for selected in [true, false] {
            for (id, is_collection) in [(&collection.id, true), (&read_list.id, false)] {
                let thumbnail = Thumbnail {
                    thumbnail: Some(vec![u8::from(selected)]),
                    selected,
                    ..uploaded_thumbnail(id)
                };
                let added = match is_collection {
                    true => collections::add_thumbnail(&s, thumbnail).await,
                    false => read_lists::add_thumbnail(&s, thumbnail).await,
                };
                assert!(added.unwrap().thumbnail.is_none());
            }
        }
        let posters = async || {
            [
                collections::get_thumbnail_bytes(&s, &collection, "user").await.unwrap(),
                read_lists::get_thumbnail_bytes(&s, &read_list).await.unwrap(),
            ]
        };
        assert_eq!(posters().await, [vec![1], vec![1]]);

        // the other one is selected instead
        use dao::thumbnail::{ThumbnailOwner, find_all_by_owner_id};
        for (owner, id) in [
            (ThumbnailOwner::Collection, &collection.id),
            (ThumbnailOwner::ReadList, &read_list.id),
        ] {
            let all = find_all_by_owner_id(&mut conn(&s).await, owner, id).await.unwrap();
            let selected = all.into_iter().find(|t| t.selected).unwrap();
            match owner {
                ThumbnailOwner::Collection => collections::delete_thumbnail(&s, selected).await.unwrap(),
                _ => read_lists::delete_thumbnail(&s, selected).await.unwrap(),
            }
        }
        assert_eq!(posters().await, [vec![0], vec![0]]);
        let added = "ThumbnailCollectionAdded";
        let expected = [
            added,
            "ThumbnailReadListAdded",
            added,
            "ThumbnailReadListAdded",
            "ThumbnailCollectionDeleted",
            "ThumbnailReadListDeleted",
        ];
        assert_eq!(kinds(&received(&mut events)), expected);
        let context = SearchContext::empty();
        let found = dao::read_list::find_by_id_or_null(&mut conn(&s).await, &read_list.id, &context).await;
        assert!(found.unwrap().is_some());
    })
    .await;
}
