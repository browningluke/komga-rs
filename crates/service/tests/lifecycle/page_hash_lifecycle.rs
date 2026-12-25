//! `PageHashLifecycle`, which the original doesn't test.
use super::*;
use komga_core::page::Pageable;
use komga_media::image::analyzer::get_dimension;
use komga_service::book_lifecycle::{analyze_and_persist, hash_pages_and_persist};
use komga_service::page_hash_lifecycle::*;

#[tokio::test]
async fn pages_are_hashed_and_duplicates_are_found() {
    on_all_databases(async |s, dir| {
        let mut library = insert_library(&s, &dir.join("library")).await;
        // the first and last 3 pages are hashed
        write_cbz(&dir.join("library/series/1.cbz"), 8, &[]);
        write_cbz(&dir.join("library/series/2.cbz"), 1, &[]);
        scan(&s, &library).await;
        let books = all_books(&s).await;
        for book in &books {
            analyze_and_persist(&s, book).await.unwrap();
            hash_pages_and_persist(&s, book).await.unwrap();
        }
        // disabled by default
        let missing = async |l: &Library| get_book_ids_with_missing_page_hash(&s, l).await.unwrap();
        assert!(missing(&library).await.is_empty());
        assert!(
            media_of(&s, &books[0])
                .await
                .pages
                .iter()
                .all(|p| p.file_hash.is_empty())
        );

        library.hash_pages = true;
        edit(&s, async |c| dao::library::update(c, &library).await).await;
        assert_eq!(
            sorted(missing(&library).await),
            sorted(books.iter().map(|b| b.id.clone()))
        );
        for book in &books {
            hash_pages_and_persist(&s, book).await.unwrap();
        }
        assert!(missing(&library).await.is_empty());
        let pages = media_of(&s, &books[0]).await.pages;
        let hashed: Vec<_> = pages.iter().map(|p| !p.file_hash.is_empty()).collect();
        assert_eq!(hashed, [true, true, true, false, false, true, true, true]);

        // the first page is the same in both books
        let hash = pages[0].file_hash.clone();
        assert!(get_page(&s, "unknown", None).await.unwrap().is_none());
        assert_eq!(
            get_page(&s, &hash, None).await.unwrap().unwrap().media_type,
            "image/png"
        );
        let mut known = PageHashKnown {
            hash: hash.clone(),
            size: pages[0].file_size,
            action: PageHashAction::Ignore,
            delete_count: 0,
            match_count: 0,
            created_date: now(),
            last_modified_date: now(),
        };
        create_or_update(&s, &known).await.unwrap();
        assert!(
            get_book_pages_to_delete_automatically(&s, &library)
                .await
                .unwrap()
                .is_empty()
        );
        let mut c = conn(&s).await;
        let thumbnail = dao::page_hash::get_known_thumbnail(&mut c, &hash)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            get_dimension(&thumbnail),
            Some(Dimension {
                width: 101,
                height: 150
            })
        );
        drop(c);

        known.action = PageHashAction::DeleteAuto;
        create_or_update(&s, &known).await.unwrap();
        let to_delete = get_book_pages_to_delete_automatically(&s, &library).await.unwrap();
        assert_eq!(to_delete.len(), 2);
        assert!(to_delete.values().all(|p| p.len() == 1 && p[0].page_number == 1));
        let mut c = conn(&s).await;
        let all = dao::page_hash::find_all_known(&mut c, None, &Pageable::unpaged())
            .await
            .unwrap();
        assert_eq!((all.content.len(), all.content[0].match_count), (1, 2));
    })
    .await;
}
