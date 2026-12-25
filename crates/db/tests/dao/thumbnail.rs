use super::*;
use dao::thumbnail::{ThumbnailOwner::*, *};

const DIMENSION: Dimension = Dimension { width: 10, height: 20 };

fn generated(owner_id: &str) -> Thumbnail {
    Thumbnail {
        thumbnail: Some(vec![1, 2, 3]),
        file_size: 3,
        ..Thumbnail::new(owner_id, ThumbnailType::Generated, "image/jpeg", DIMENSION)
    }
}

#[tokio::test]
async fn all_owners() {
    on_all_databases(async |c| {
        let (_, series, [book]) = setup_books::<1>(c).await;
        c.execute_script(
            "insert into collection (id, name, ordered, series_count) values ('c', 'c', false, 0);
             insert into readlist (id, name, book_count) values ('r', 'r', 0);",
        )
        .await
        .unwrap();
        for (owner, id) in [
            (Book, book.id.as_str()),
            (Series, series.id.as_str()),
            (Collection, "c"),
            (ReadList, "r"),
        ] {
            let first = Thumbnail {
                selected: true,
                ..generated(id)
            };
            let mut second = Thumbnail {
                kind: ThumbnailType::UserUploaded,
                ..generated(id)
            };
            insert(c, owner, &first).await.unwrap();
            insert(c, owner, &second).await.unwrap();
            let found = find_by_id_or_null(c, owner, &first.id).await.unwrap().unwrap();
            assert_close(found.created_date, now());
            let expected = Thumbnail {
                created_date: found.created_date,
                last_modified_date: found.last_modified_date,
                ..first.clone()
            };
            assert_eq!(found, expected);
            assert!(exists_by_id(c, owner, &first.id).await.unwrap());
            assert!(!exists_by_id(c, owner, "x").await.unwrap());

            mark_selected(c, owner, &second).await.unwrap();
            let selected = find_selected_by_owner_id_or_null(c, owner, id).await.unwrap().unwrap();
            assert_eq!(selected.id, second.id);
            assert!(!find_by_id_or_null(c, owner, &first.id).await.unwrap().unwrap().selected);

            second.file_size = 5;
            second.dimension = Dimension { width: 1, height: 2 };
            update(c, owner, &second).await.unwrap();
            let updated = find_by_id_or_null(c, owner, &second.id).await.unwrap().unwrap();
            assert_eq!(
                (updated.file_size, updated.dimension, updated.selected),
                (5, second.dimension, false)
            );
            assert!(find_selected_by_owner_id_or_null(c, owner, id).await.unwrap().is_none());

            let types = [ThumbnailType::UserUploaded, ThumbnailType::Sidecar];
            let uploaded = find_all_by_owner_id_and_type(c, owner, id, &types).await.unwrap();
            assert_eq!(uploaded.len(), 1);
            delete(c, owner, &second.id).await.unwrap();
            assert_eq!(find_all_by_owner_id(c, owner, id).await.unwrap().len(), 1);
            delete_by_owner_id(c, owner, id).await.unwrap();
            insert(c, owner, &first).await.unwrap();
            delete_by_owner_ids(c, owner, &ids(&[id])).await.unwrap();
            assert!(find_all_by_owner_id(c, owner, id).await.unwrap().is_empty());
        }
    })
    .await;
}

#[tokio::test]
async fn books_and_series() {
    on_all_databases(async |c| {
        let (library, series, [book]) = setup_books::<1>(c).await;
        let sidecar = |id: &str| Thumbnail {
            url: Some("file:/a.jpg".into()),
            ..Thumbnail::new(id, ThumbnailType::Sidecar, "image/jpeg", DIMENSION)
        };
        let (of_book, of_series) = (sidecar(&book.id), sidecar(&series.id));
        insert(c, Book, &of_book).await.unwrap();
        insert(c, Series, &of_series).await.unwrap();
        for (owner, id) in [(Book, &of_book.id), (Series, &of_series.id)] {
            let found = find_by_id_or_null(c, owner, id).await.unwrap().unwrap();
            assert_eq!((found.url.as_deref(), found.thumbnail), (Some("file:/a.jpg"), None));
        }
        let (library_id, series_id) = (Some(library.id), Some(series.id));
        assert_eq!(
            get_library_id_by_book_thumbnail_or_null(c, &of_book.id).await.unwrap(),
            library_id
        );
        assert_eq!(
            get_series_id_by_book_thumbnail_or_null(c, &of_book.id).await.unwrap(),
            series_id
        );
        assert_eq!(
            get_library_id_by_series_thumbnail_or_null(c, &of_series.id)
                .await
                .unwrap(),
            library_id
        );
        assert_eq!(
            get_series_id_by_series_thumbnail_or_null(c, &of_series.id)
                .await
                .unwrap(),
            series_id
        );
        assert_eq!(get_series_id_by_series_thumbnail_or_null(c, "x").await.unwrap(), None);

        let smaller = find_all_book_ids_by_thumbnail_type_and_dimension_smaller_than;
        let found = smaller(c, ThumbnailType::Sidecar, 21).await.unwrap();
        assert_eq!(found, std::slice::from_ref(&book.id));
        assert!(smaller(c, ThumbnailType::Sidecar, 20).await.unwrap().is_empty());
        assert!(smaller(c, ThumbnailType::Generated, 21).await.unwrap().is_empty());
        delete_by_book_id_and_type(c, &book.id, ThumbnailType::Generated)
            .await
            .unwrap();
        assert!(exists_by_id(c, Book, &of_book.id).await.unwrap());
        delete_by_book_id_and_type(c, &book.id, ThumbnailType::Sidecar)
            .await
            .unwrap();
        assert!(!exists_by_id(c, Book, &of_book.id).await.unwrap());
    })
    .await;
}
