use super::*;
use dao::series::*;

#[tokio::test]
async fn insert_and_update() {
    on_all_databases(async |c| {
        let library = Library::new("Library", "file:/library/");
        dao::library::insert(c, &library).await.unwrap();
        let series = Series {
            deleted_date: Some(date("2021-02-03T04:05:06.123456")),
            oneshot: true,
            ..make_series("Series", &library)
        };
        insert(c, &series).await.unwrap();
        let created = find_by_id_or_null(c, &series.id).await.unwrap().unwrap();
        assert_close(created.created_date, now());
        let same_dates = |s: &Series, from: &Series| Series {
            created_date: from.created_date,
            last_modified_date: from.last_modified_date,
            ..s.clone()
        };
        assert_eq!(created, same_dates(&series, &created));

        let updated = Series {
            name: "Updated".into(),
            url: "file:/updated/".into(),
            file_last_modified: date("2022-01-01T00:00:00"),
            book_count: 5,
            deleted_date: None,
            oneshot: false,
            ..created.clone()
        };
        update(c, &updated, false).await.unwrap();
        assert_eq!(find_by_id_or_null(c, &series.id).await.unwrap().unwrap(), updated);
        update(c, &updated, true).await.unwrap();
        let modified = find_by_id_or_null(c, &series.id).await.unwrap().unwrap();
        assert_ne!(modified.last_modified_date, updated.last_modified_date);
        assert_close(modified.last_modified_date, now());
        assert_eq!(modified, same_dates(&updated, &modified));
    })
    .await;
}

#[tokio::test]
async fn find() {
    on_all_databases(async |c| {
        let (library, series) = setup(c).await;
        let deleted = Series {
            deleted_date: Some(now()),
            ..make_series("Deleted", &library)
        };
        insert(c, &deleted).await.unwrap();
        let names = |s: Vec<Series>| sorted(s.into_iter().map(|s| s.name));
        let id = library.id.as_str();
        assert_eq!(names(find_all(c).await.unwrap()), ["Deleted", "Series"]);
        assert_eq!(
            names(find_all_by_library_id(c, id).await.unwrap()),
            ["Deleted", "Series"]
        );
        assert!(find_all_by_library_id(c, "other").await.unwrap().is_empty());
        assert_eq!(find_all_ids_by_library_id(c, id).await.unwrap().len(), 2);
        assert_eq!(get_library_id(c, &series.id).await.unwrap().as_deref(), Some(id));
        assert_eq!(get_library_id(c, "other").await.unwrap(), None);
        assert!(find_by_id_or_null(c, "1287746").await.unwrap().is_none());
        assert_eq!(count(c).await.unwrap(), 2);
        assert_eq!(
            count_grouped_by_library_id(c).await.unwrap(),
            [(library.id.clone(), 2)].into()
        );

        let not_in = async |c: &mut Conn, urls: &[&str]| {
            names(
                find_all_not_deleted_by_library_id_and_url_not_in(c, id, &ids(urls))
                    .await
                    .unwrap(),
            )
        };
        assert_eq!(not_in(c, &["file:/other/"]).await, ["Series"]);
        assert_eq!(not_in(c, &[]).await, ["Series"]);
        assert!(not_in(c, &[&series.url]).await.is_empty());

        let by_url = find_not_deleted_by_library_id_and_url_or_null;
        assert_eq!(by_url(c, id, &series.url).await.unwrap().unwrap().name, "Series");
        assert!(by_url(c, id, "file:/other/").await.unwrap().is_none());
        assert!(by_url(c, "other", &series.url).await.unwrap().is_none());
        assert!(by_url(c, id, &deleted.url).await.unwrap().is_none());
    })
    .await;
}

#[tokio::test]
async fn find_by_title() {
    on_all_databases(async |c| {
        let (library, _) = setup(c).await;
        for title in ["100% Batman", "Superman_1"] {
            let series = make_series(title, &library);
            insert(c, &series).await.unwrap();
            let metadata = SeriesMetadata {
                series_id: series.id,
                ..SeriesMetadata::new(title)
            };
            dao::series_metadata::insert(c, &metadata).await.unwrap();
        }
        for (search, expected) in [("MAN", 2), ("batman", 1), ("%", 1), ("0%", 1), ("_", 1), ("!", 0)] {
            let found = find_all_by_title_containing(c, search).await.unwrap();
            assert_eq!(found.len(), expected, "{search}");
        }
    })
    .await;
}

#[tokio::test]
async fn delete_series() {
    on_all_databases(async |c| {
        let (library, first) = setup(c).await;
        let others = ["a", "b", "c"].map(|n| make_series(n, &library));
        for s in &others {
            insert(c, s).await.unwrap();
        }
        delete(c, &first.id).await.unwrap();
        assert_eq!(count(c).await.unwrap(), 3);
        // duplicates are allowed
        let deleted = [others[0].id.clone(), others[1].id.clone(), others[1].id.clone()];
        delete_by_ids(c, &deleted).await.unwrap();
        assert_eq!(
            find_all_ids_by_library_id(c, &library.id).await.unwrap(),
            [others[2].id.clone()]
        );
        delete_all(c).await.unwrap();
        assert_eq!(count(c).await.unwrap(), 0);
    })
    .await;
}
