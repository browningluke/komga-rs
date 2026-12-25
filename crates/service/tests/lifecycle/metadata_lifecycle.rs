//! `BookMetadataLifecycle`, `SeriesMetadataLifecycle`, and `LocalArtworkLifecycle`, which the original doesn't test.
use super::*;
use komga_core::search::SearchContext;
use komga_service::book_lifecycle::analyze_and_persist;
use komga_service::book_metadata_lifecycle::refresh_metadata as refresh_book;
use komga_service::series_metadata_lifecycle::{aggregate_metadata, refresh_metadata as refresh_series};
use komga_service::{local_artwork_lifecycle, series_lifecycle};

fn comic_info(title: &str, number: i32) -> String {
    format!(
        "<ComicInfo><Title>{title}</Title><Series>Series</Series><Number>{number}</Number><Count>{number}</Count>
         <Writer>Writer {number}</Writer><Genre>Genre {number}, Same</Genre><Tags>tag {number}</Tags>
         <SeriesGroup>Group</SeriesGroup><StoryArc>Arc</StoryArc><StoryArcNumber>{number}</StoryArcNumber></ComicInfo>"
    )
}

async fn on_analyzed_library(
    change: impl Fn(&mut Library),
    test: impl AsyncFn(&Services, &Library, Series, Vec<Book>),
) {
    on_all_databases(async |s, dir| {
        let mut library = insert_library(&s, &dir.join("library")).await;
        change(&mut library);
        edit(&s, async |c| dao::library::update(c, &library).await).await;
        for i in 1..=2 {
            let path = dir.join(format!("library/series/{i}.cbz"));
            write_cbz(&path, 1, &[("ComicInfo.xml", &comic_info(&format!("Title {i}"), i))]);
        }
        // invalid, but the others are still used
        write_cbz(
            &dir.join("library/series/3.cbz"),
            1,
            &[("ComicInfo.xml", "<ComicInfo><Title>")],
        );
        write(&dir.join("library/series/cover.png"), png(3, 4));
        write(&dir.join("library/series/1.png"), png(5, 6));
        scan(&s, &library).await;
        let books = all_books(&s).await;
        for book in &books {
            analyze_and_persist(&s, book).await.unwrap();
        }
        let series = all_series(&s).await.remove(0);
        test(&s, &library, series, books).await;
    })
    .await;
}

#[tokio::test]
async fn metadata_of_books_and_series_is_imported() {
    on_analyzed_library(
        |_| {},
        async |s, _, series, books| {
            let mut events = s.events.subscribe();
            for book in &books {
                refresh_book(s, book, BookMetadataPatchCapability::ALL).await.unwrap();
            }
            let count = |kind: &str, kinds: &[String]| kinds.iter().filter(|k| *k == kind).count();
            let published = kinds(&received(&mut events));
            assert_eq!(count("BookUpdated", &published), 3);
            assert_eq!(count("ReadListAdded", &published), 1);
            assert_eq!(count("ReadListUpdated", &published), 1);

            let ids: Vec<String> = books.iter().map(|b| b.id.clone()).collect();
            let mut c = conn(s).await;
            let titles = dao::book_metadata::find_all_by_ids(&mut c, &ids).await.unwrap();
            let titles = sorted(titles.into_iter().map(|m| m.title));
            assert_eq!(titles, ["3", "Title 1", "Title 2"]);
            let read_list = dao::read_list::find_by_name_or_null(&mut c, "Arc")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(read_list.book_ids, [(1, ids[0].clone()), (2, ids[1].clone())].into());
            drop(c);

            refresh_series(s, &series).await.unwrap();
            aggregate_metadata(s, &series).await.unwrap();
            assert_eq!(
                kinds(&received(&mut events)),
                ["CollectionAdded", "SeriesUpdated", "SeriesUpdated"]
            );
            let mut c = conn(s).await;
            let metadata = dao::series_metadata::find_by_id(&mut c, &series.id).await.unwrap();
            assert_eq!(metadata.title, "Series");
            assert_eq!(metadata.total_book_count, Some(2));
            assert_eq!(sorted(metadata.genres), ["genre 1", "genre 2", "same"]);
            let collection = dao::series_collection::find_by_name_or_null(&mut c, "Group")
                .await
                .unwrap();
            assert_eq!(collection.unwrap().series_ids, std::slice::from_ref(&series.id));
            let aggregation = dao::book_metadata_aggregation::find_by_id(&mut c, &series.id)
                .await
                .unwrap();
            assert_eq!(sorted(aggregation.tags), ["tag 1", "tag 2"]);
            assert_eq!(aggregation.authors.len(), 2);
        },
    )
    .await;
}

#[tokio::test]
async fn only_what_was_requested_and_allowed_is_imported() {
    let disabled = |l: &mut Library| {
        l.import_comicinfo_book = false;
        l.import_comicinfo_series = false;
        l.import_epub_book = false;
        l.import_barcode_isbn = false;
        l.import_local_artwork = false;
    };
    on_analyzed_library(disabled, async |s, library, series, books| {
        let mut events = s.events.subscribe();
        refresh_book(s, &books[0], BookMetadataPatchCapability::ALL)
            .await
            .unwrap();
        // read lists are still allowed, but the book is the same
        assert_eq!(kinds(&received(&mut events)), ["ReadListAdded"]);
        refresh_series(s, &series).await.unwrap();
        local_artwork_lifecycle::refresh_book_local_artwork(s, &books[0])
            .await
            .unwrap();
        local_artwork_lifecycle::refresh_series_local_artwork(s, &series)
            .await
            .unwrap();
        let published = kinds(&received(&mut events));
        assert!(!published.iter().any(|k| k.starts_with("Thumbnail")), "{published:?}");
        let mut c = conn(s).await;
        let metadata = dao::book_metadata::find_by_id(&mut c, &books[0].id).await.unwrap();
        assert_eq!(metadata.title, "1");
        let metadata = dao::series_metadata::find_by_id(&mut c, &series.id).await.unwrap();
        assert_eq!(metadata.title, "series");
        drop(c);

        // only the providers of ISBN
        edit(s, async |c| {
            dao::library::update(
                c,
                &Library::clone(&Library {
                    import_comicinfo_book: true,
                    ..library.clone()
                }),
            )
            .await
        })
        .await;
        received(&mut events);
        refresh_book(s, &books[0], &[BookMetadataPatchCapability::Thumbnails])
            .await
            .unwrap();
        assert!(received(&mut events).is_empty());
    })
    .await;
}

#[tokio::test]
async fn local_artwork_is_imported() {
    on_analyzed_library(
        |_| {},
        async |s, _, series, books| {
            for _ in 0..2 {
                local_artwork_lifecycle::refresh_book_local_artwork(s, &books[0])
                    .await
                    .unwrap();
                local_artwork_lifecycle::refresh_series_local_artwork(s, &series)
                    .await
                    .unwrap();
            }
            let of_book = komga_service::book_lifecycle::get_thumbnail(s, &books[0].id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(of_book.dimension, Dimension { width: 5, height: 6 });
            let of_series = series_lifecycle::get_selected_thumbnail(s, &series.id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(of_series.dimension, Dimension { width: 3, height: 4 });
            use dao::thumbnail::{ThumbnailOwner, find_all_by_owner_id};
            let mut c = conn(s).await;
            for (owner, id) in [
                (ThumbnailOwner::Book, &books[0].id),
                (ThumbnailOwner::Series, &series.id),
            ] {
                assert_eq!(find_all_by_owner_id(&mut c, owner, id).await.unwrap().len(), 1);
            }
        },
    )
    .await;
}

#[tokio::test]
async fn oneshots_use_the_metadata_of_their_book() {
    on_all_databases(async |s, dir| {
        let mut library = insert_library(&s, &dir.join("library")).await;
        library.oneshots_directory = Some("oneshots".to_owned());
        edit(&s, async |c| dao::library::update(c, &library).await).await;
        write_cbz(
            &dir.join("library/oneshots/1.cbz"),
            1,
            &[("ComicInfo.xml", &comic_info("Title", 1))],
        );
        scan(&s, &library).await;
        let book = all_books(&s).await.remove(0);
        analyze_and_persist(&s, &book).await.unwrap();
        refresh_book(&s, &book, BookMetadataPatchCapability::ALL).await.unwrap();
        let series = all_series(&s).await.remove(0);
        refresh_series(&s, &series).await.unwrap();
        let mut c = conn(&s).await;
        let metadata = dao::series_metadata::find_by_id(&mut c, &series.id).await.unwrap();
        assert_eq!(
            (metadata.title.as_str(), metadata.status),
            ("Title", SeriesStatus::Ended)
        );
        let context = SearchContext::empty();
        let found = dao::series_collection::find_all_containing_series_id(&mut c, &series.id, &context).await;
        assert_eq!(found.unwrap().len(), 1);
    })
    .await;
}
