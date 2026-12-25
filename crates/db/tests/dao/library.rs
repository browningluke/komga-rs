use super::*;
use dao::library::*;

#[tokio::test]
async fn insert_and_update() {
    on_all_databases(async |c| {
        let library = Library::new("Library", "file:/library/");
        insert(c, &library).await.unwrap();
        let created = find_by_id(c, &library.id).await.unwrap();
        assert_close(created.created_date, now());
        assert_close(created.last_modified_date, now());
        let same_dates = |l: &Library, from: &Library| Library {
            created_date: from.created_date,
            last_modified_date: from.last_modified_date,
            ..l.clone()
        };
        assert_eq!(created, same_dates(&library, &created));

        let updated = Library {
            name: "LibraryUpdated".into(),
            root: "file:/library2/".into(),
            import_comicinfo_book: false,
            import_comicinfo_series: false,
            import_comicinfo_collection: false,
            import_comicinfo_readlist: false,
            import_comicinfo_series_append_volume: false,
            import_epub_book: false,
            import_epub_series: false,
            import_mylar_series: false,
            import_local_artwork: false,
            import_barcode_isbn: false,
            scan_force_modified_time: true,
            scan_on_startup: true,
            scan_interval: ScanInterval::Daily,
            scan_cbx: false,
            scan_pdf: false,
            scan_epub: false,
            scan_directory_exclusions: ids(&["a", "b"]),
            repair_extensions: true,
            convert_to_cbz: true,
            empty_trash_after_scan: true,
            series_cover: SeriesCover::Last,
            hash_files: false,
            hash_pages: true,
            hash_koreader: true,
            analyze_dimensions: false,
            oneshots_directory: Some("oneshots".into()),
            unavailable_date: Some(date("2020-01-01T00:00:00.5")),
            ..created.clone()
        };
        update(c, &updated).await.unwrap();
        let modified = find_by_id(c, &library.id).await.unwrap();
        assert_close(modified.last_modified_date, now());
        assert_ne!(modified.last_modified_date, updated.last_modified_date);
        assert_eq!(modified, same_dates(&updated, &modified));
        assert_eq!(modified.created_date, created.created_date);

        update(
            c,
            &Library {
                scan_directory_exclusions: vec![],
                ..modified
            },
        )
        .await
        .unwrap();
        assert!(
            find_by_id(c, &library.id)
                .await
                .unwrap()
                .scan_directory_exclusions
                .is_empty()
        );
    })
    .await;
}

#[tokio::test]
async fn find_and_delete() {
    on_all_databases(async |c| {
        let names = |l: Vec<Library>| sorted(l.into_iter().map(|l| l.name));
        let [a, mut b] = ["Library", "Library2"].map(|n| Library::new(n, "file:/l/"));
        b.scan_directory_exclusions = ids(&["x", "y"]);
        insert(c, &a).await.unwrap();
        insert(c, &b).await.unwrap();
        assert_eq!(count(c).await.unwrap(), 2);
        assert_eq!(names(find_all(c).await.unwrap()), ["Library", "Library2"]);
        let both = [a.id.clone(), b.id.clone()];
        assert_eq!(names(find_all_by_ids(c, &both).await.unwrap()), ["Library", "Library2"]);
        assert_eq!(names(find_all_by_ids(c, &both[1..]).await.unwrap()), ["Library2"]);
        assert!(find_all_by_ids(c, &[]).await.unwrap().is_empty());
        assert!(find_by_id_or_null(c, "1287386").await.unwrap().is_none());
        assert!(find_by_id(c, "1287386").await.is_err());

        // the order does not change after an update
        let order: Vec<String> = find_all(c).await.unwrap().into_iter().map(|l| l.id).collect();
        update(c, &a).await.unwrap();
        assert_eq!(
            find_all(c).await.unwrap().into_iter().map(|l| l.id).collect::<Vec<_>>(),
            order
        );

        delete(c, &b.id).await.unwrap();
        assert_eq!(names(find_all(c).await.unwrap()), ["Library"]);
        delete_all(c).await.unwrap();
        assert_eq!(count(c).await.unwrap(), 0);
    })
    .await;
}
