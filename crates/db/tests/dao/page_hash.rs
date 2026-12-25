use super::*;
use dao::page_hash::*;
use komga_core::page::Pageable;

fn known(hash: &str, size: Option<i64>, action: PageHashAction) -> PageHashKnown {
    PageHashKnown {
        hash: hash.into(),
        size,
        action,
        delete_count: 0,
        match_count: 0,
        created_date: now(),
        last_modified_date: now(),
    }
}

/// Each book has 10 pages, with the hashes `hash-1` to `hash-9`, and `hash-0`.
async fn setup_pages(c: &mut Conn) -> (Library, [Book; 2]) {
    let (library, _, books) = setup_books::<2>(c).await;
    for book in &books {
        let pages = (0..10).map(|i| BookPage {
            file_name: format!("{i}.jpg"),
            media_type: "image/jpeg".into(),
            dimension: None,
            file_hash: format!("hash-{i}"),
            file_size: Some(10 - i),
        });
        let media = Media {
            book_id: book.id.clone(),
            pages: pages.collect(),
            ..Media::default()
        };
        dao::media::insert(c, &media).await.unwrap();
    }
    (library, books)
}

#[tokio::test]
async fn known_hashes() {
    on_all_databases(async |c| {
        setup_pages(c).await;
        insert(c, &known("hash-1", Some(10), PageHashAction::Ignore), None)
            .await
            .unwrap();
        insert(
            c,
            &known("hash-2", Some(-1), PageHashAction::DeleteAuto),
            Some(vec![1, 2]),
        )
        .await
        .unwrap();
        insert(c, &known("other", None, PageHashAction::DeleteManual), None)
            .await
            .unwrap();
        let found = find_known(c, "hash-1").await.unwrap().unwrap();
        assert_close(found.created_date, now());
        assert_eq!(
            (found.size, found.action, found.match_count),
            (Some(10), PageHashAction::Ignore, 0)
        );
        assert!(find_known(c, "x").await.unwrap().is_none());
        assert_eq!(get_known_thumbnail(c, "hash-2").await.unwrap(), Some(vec![1, 2]));
        assert_eq!(get_known_thumbnail(c, "hash-1").await.unwrap(), None);

        update(
            c,
            &PageHashKnown {
                delete_count: 3,
                ..found
            },
        )
        .await
        .unwrap();
        let page = find_all_known(c, None, &Pageable::paged(0, 2).sorted("deleteSize", false))
            .await
            .unwrap();
        assert_eq!((page.total, page.content.len()), (3, 2));
        let first = &page.content[0];
        assert_eq!(
            (first.hash.as_str(), first.delete_count, first.match_count),
            ("hash-1", 3, 2)
        );
        let page = find_all_known(c, None, &Pageable::unpaged().sorted("matchCount", true))
            .await
            .unwrap();
        assert_eq!(page.content[0].hash, "other");
        assert_eq!(page.content[0].match_count, 0);

        let some = [PageHashAction::DeleteAuto, PageHashAction::DeleteManual];
        let page = find_all_known(c, Some(&some), &Pageable::unpaged().sorted("hash", true))
            .await
            .unwrap();
        let hashes: Vec<(&str, Option<i64>)> = page.content.iter().map(|p| (p.hash.as_str(), p.size)).collect();
        assert_eq!(hashes, [("hash-2", None), ("other", None)]);
        for sort in [
            "deleteCount",
            "fileSize",
            "size",
            "createdDate",
            "created",
            "lastModifiedDate",
            "lastModified",
            "x",
        ] {
            let page = find_all_known(c, None, &Pageable::paged(0, 20).sorted(sort, true))
                .await
                .unwrap();
            assert_eq!(page.content.len(), 3, "{sort}");
            assert_eq!(page.pageable.sort.is_empty(), sort == "x");
        }
    })
    .await;
}

#[tokio::test]
async fn unknown_hashes() {
    on_all_databases(async |c| {
        setup_pages(c).await;
        insert(c, &known("hash-1", Some(1), PageHashAction::Ignore), None)
            .await
            .unwrap();
        insert(c, &known("hash-2", None, PageHashAction::Ignore), None)
            .await
            .unwrap();
        let unknown = find_all_unknown(c, &Pageable::unpaged()).await.unwrap();
        let hashes = sorted(unknown.content.iter().map(|u| u.hash.clone()));
        let expected = [
            "hash-0", "hash-3", "hash-4", "hash-5", "hash-6", "hash-7", "hash-8", "hash-9",
        ];
        assert_eq!(hashes, expected);
        assert!(unknown.content.iter().all(|u| u.match_count == 2));
        for (sort, first) in [
            ("hash", "hash-0"),
            ("fileSize", "hash-9"),
            ("size", "hash-9"),
            ("totalSize", "hash-9"),
        ] {
            let page = find_all_unknown(c, &Pageable::paged(0, 3).sorted(sort, true))
                .await
                .unwrap();
            assert_eq!((page.total, page.content.len()), (8, 3));
            assert_eq!(page.content[0].hash, first, "{sort}");
        }
        let page = find_all_unknown(c, &Pageable::paged(0, 20).sorted("matchCount", true))
            .await
            .unwrap();
        assert_eq!(page.content.len(), 8);
    })
    .await;
}

#[tokio::test]
async fn matches() {
    on_all_databases(async |c| {
        let (library, books) = setup_pages(c).await;
        let page = find_matches_by_hash(c, "hash-3", &Pageable::paged(0, 1).sorted("url", false))
            .await
            .unwrap();
        assert_eq!(page.total, 2);
        let expected = PageHashMatch {
            book_id: books[1].id.clone(),
            url: books[1].url.clone(),
            page_number: 4,
            file_name: "3.jpg".into(),
            file_size: 7,
            media_type: "image/jpeg".into(),
        };
        assert_eq!(page.content, [expected]);

        insert(c, &known("hash-1", None, PageHashAction::DeleteAuto), None)
            .await
            .unwrap();
        insert(c, &known("hash-2", None, PageHashAction::Ignore), None)
            .await
            .unwrap();
        for (library_id, count) in [(None, 2), (Some(library.id.as_str()), 2), (Some("x"), 0)] {
            let actions = [PageHashAction::DeleteAuto];
            let found = find_matches_by_known_hash_action(c, &actions, library_id)
                .await
                .unwrap();
            assert_eq!(found.len(), count);
            for pages in found.values() {
                assert_eq!(
                    (pages.len(), pages[0].page_number, pages[0].page.file_hash.as_str()),
                    (1, 2, "hash-1")
                );
            }
        }
    })
    .await;
}
