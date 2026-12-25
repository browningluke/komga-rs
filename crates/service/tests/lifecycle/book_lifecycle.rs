//! Ports `BookLifecycleTest.kt`.
use super::*;
use chrono::{TimeDelta, Utc};
use dao::thumbnail::ThumbnailOwner;
use komga_core::Error;
use komga_media::image::ImageType;
use komga_media::image::analyzer::get_dimension;
use komga_service::book_lifecycle::*;

async fn progress(s: &Services, book: &Book, user: &KomgaUser) -> ReadProgress {
    let mut c = conn(s).await;
    let found = dao::read_progress::find_by_book_id_and_user_id_or_null(&mut c, &book.id, &user.id).await;
    found.unwrap().unwrap()
}

/// A book which was analyzed when it had 10 pages, and has 2 or 10 now.
async fn analyze_outdated_book(pages: i32, then: impl AsyncFn(ReadProgress, ReadProgress)) {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let (user1, user2) = (insert_user(&s, "user1").await, insert_user(&s, "user2").await);
        write_cbz(&dir.join("library/series/1.cbz"), pages, &[]);
        scan(&s, &library).await;
        let book = all_books(&s).await.remove(0);
        edit(&s, async |c| {
            let mut media = dao::media::find_by_id(c, &book.id).await?;
            media.status = MediaStatus::Outdated;
            media.page_count = 10;
            dao::media::update(c, &media).await
        })
        .await;
        mark_read_progress_completed(&s, &book.id, &user1).await.unwrap();
        mark_read_progress(&s, &book, &user2, 4).await.unwrap();

        let actions = analyze_and_persist(&s, &book).await.unwrap();
        assert_eq!(actions, [BookAction::GenerateThumbnail, BookAction::RefreshMetadata]);
        then(progress(&s, &book, &user1).await, progress(&s, &book, &user2).await).await;
    })
    .await;
}

#[tokio::test]
async fn given_outdated_book_with_different_number_of_pages_when_analyzing_then_read_progress_is_adjusted() {
    analyze_outdated_book(2, async |completed, incomplete| {
        assert_eq!((completed.page, completed.completed), (2, true));
        assert_eq!((incomplete.page, incomplete.completed), (1, false));
    })
    .await;
}

#[tokio::test]
async fn given_outdated_book_with_same_number_of_pages_when_analyzing_then_read_progress_is_kept() {
    analyze_outdated_book(10, async |completed, incomplete| {
        assert_eq!((completed.page, completed.completed), (10, true));
        assert_eq!((incomplete.page, incomplete.completed), (4, false));
    })
    .await;
}

/// A book in `series/book1.cbz`, with images which may not exist.
async fn insert_book_with_sidecars(s: &Services, dir: &Path, sidecars: &[&str]) -> Book {
    let library = insert_library(s, &dir.join("root")).await;
    write(&dir.join("root/series/book1.cbz"), "");
    scan(s, &library).await;
    let book = all_books(s).await.remove(0);
    for sidecar in sidecars {
        let thumbnail = Thumbnail {
            kind: ThumbnailType::Sidecar,
            thumbnail: None,
            url: Some(path_to_url(&dir.join("root/series").join(sidecar), false)),
            ..uploaded_thumbnail(&book.id)
        };
        edit(s, async |c| {
            dao::thumbnail::insert(c, ThumbnailOwner::Book, &thumbnail).await
        })
        .await;
    }
    book
}

async fn history(s: &Services) -> Vec<HistoricalEvent> {
    let pageable = komga_core::page::Pageable::unpaged();
    let events = dao::historical_event::find_all(&mut conn(s).await, &pageable).await;
    let mut events = events.unwrap().content;
    events.sort_by(|a, b| a.id.cmp(&b.id));
    events
}

#[tokio::test]
async fn given_a_book_with_sidecars_when_deleting_book_then_all_files_and_the_directory_are_deleted() {
    on_all_databases(async |s, dir| {
        // the second one doesn't exist
        let book = insert_book_with_sidecars(&s, dir, &["sidecar1.png", "sidecar2.png"]).await;
        write(&dir.join("root/series/sidecar1.png"), "");
        delete_book_files(&s, &book).await.unwrap();
        assert!(!dir.join("root/series").exists());
        assert_eq!(partition_books(&all_books(&s).await), (vec![], vec!["book1"]));

        let events = history(&s).await;
        let kinds: Vec<_> = events.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(kinds, ["BookFileDeleted", "SeriesFolderDeleted"]);
        assert_eq!(events[0].book_id.as_ref(), Some(&book.id));
        assert!((local_now() - events[0].timestamp).num_seconds().abs() < 60);
    })
    .await;
}

#[tokio::test]
async fn given_a_non_existent_book_file_when_deleting_book_then_it_returns() {
    on_all_databases(async |s, dir| {
        let book = insert_book_with_sidecars(&s, dir, &[]).await;
        std::fs::remove_file(book.path()).unwrap();
        delete_book_files(&s, &book).await.unwrap();
        assert_eq!(partition_books(&all_books(&s).await), (vec!["book1"], vec![]));
        assert!(history(&s).await.is_empty());
    })
    .await;
}

#[tokio::test]
async fn given_unrelated_files_in_directory_when_deleting_book_then_parent_directory_is_not_deleted() {
    on_all_databases(async |s, dir| {
        let book = insert_book_with_sidecars(&s, dir, &[]).await;
        let other = write(&dir.join("root/series/file.txt"), "");
        delete_book_files(&s, &book).await.unwrap();
        assert!(other.exists() && !book.path().exists());
        assert_eq!(history(&s).await.len(), 1);
    })
    .await;
}

// Progression

const RESOURCES: [&str; 3] = ["ch1.xhtml", "ch 2.xhtml", "ch3.xhtml"];

fn positions() -> Vec<R2Locator> {
    let locator = |i: usize| R2Locator {
        href: RESOURCES[i / 10].to_owned(),
        media_type: "application/xhtml+xml".to_owned(),
        locations: Some(R2Location {
            position: Some(i as i32 + 1),
            progression: Some((i % 10) as f32 + 1.0),
            total_progression: Some((i + 1) as f32 / 30.0),
            ..Default::default()
        }),
        kobo_span: Some(format!("kobo.{i}")),
        ..Default::default()
    };
    (0..30).map(locator).collect()
}

fn progression(locator: R2Locator) -> R2Progression {
    R2Progression {
        modified: Utc::now().fixed_offset(),
        device: R2Device {
            id: "abc".to_owned(),
            name: "device".to_owned(),
        },
        locator,
    }
}

fn at_position(position: i32) -> R2Locator {
    R2Locator {
        locations: Some(R2Location {
            position: Some(position),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// A book with 10 pages.
async fn on_media(
    media_type: &str,
    extension: Option<MediaExtensionEpub>,
    test: impl AsyncFn(Services, Book, KomgaUser),
) {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let (_, books) = add_series(&s, &library, "series", &["1"]).await;
        let to_file = |name: &str| MediaFile {
            file_name: name.to_owned(),
            media_type: Some("application/xhtml+xml".to_owned()),
            sub_type: None,
            file_size: None,
        };
        let media = Media {
            book_id: books[0].id.clone(),
            status: MediaStatus::Ready,
            media_type: Some(media_type.to_owned()),
            page_count: 10,
            files: RESOURCES.map(to_file).into(),
            extension: extension.clone().map(|e| MediaExtension::Epub(Box::new(e))),
            ..Default::default()
        };
        edit(&s, async |c| dao::media::update(c, &media).await).await;
        let user = insert_user(&s, "user").await;
        test(s, books[0].clone(), user).await;
    })
    .await;
}

fn epub(is_fixed_layout: bool) -> Option<MediaExtensionEpub> {
    Some(MediaExtensionEpub {
        positions: positions(),
        is_fixed_layout,
        ..Default::default()
    })
}

const EPUB: &str = "application/epub+zip";

#[tokio::test]
async fn given_book_when_marking_progress_older_than_saved_then_it_fails() {
    on_media("application/zip", None, async |s, book, user| {
        let new = progression(at_position(5));
        mark_progression(&s, &book, &user, new.clone()).await.unwrap();
        let old = R2Progression {
            modified: new.modified - TimeDelta::hours(1),
            ..new.clone()
        };
        let error = mark_progression(&s, &book, &user, old).await.unwrap_err();
        assert!(matches!(error, Error::IllegalState(_)));
        assert!(error.to_string().contains("older than existing"));

        let saved = progress(&s, &book, &user).await;
        assert_eq!((saved.page, saved.completed), (5, false));
        assert_eq!(
            (saved.device_id.as_str(), saved.device_name.as_str()),
            ("abc", "device")
        );
        assert!((saved.read_date - new.modified.naive_utc()).num_milliseconds().abs() < 2);
        let last = progression(at_position(10));
        mark_progression(&s, &book, &user, last).await.unwrap();
        assert!(progress(&s, &book, &user).await.completed);
    })
    .await;
}

async fn fails(s: &Services, book: &Book, user: &KomgaUser, locator: R2Locator, message: &str) {
    let error = mark_progression(s, book, user, progression(locator)).await.unwrap_err();
    assert!(matches!(error, Error::InvalidArgument(_)));
    assert!(error.to_string().contains(message), "{error}");
}

#[tokio::test]
async fn given_divina_or_pdf_book_when_marking_progress_over_the_page_count_then_it_fails() {
    for media_type in ["application/zip", "application/pdf"] {
        on_media(media_type, None, async |s, book, user| {
            for position in [15, 0] {
                let message = format!("Page argument ({position}) must be within 1 and book page count (10)");
                fails(&s, &book, &user, at_position(position), &message).await;
            }
            fails(&s, &book, &user, R2Locator::default(), "Page argument (null)").await;
        })
        .await;
    }
}

fn at_progression(href: &str, progression: f32) -> R2Locator {
    R2Locator {
        href: href.to_owned(),
        locations: Some(R2Location {
            progression: Some(progression),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[tokio::test]
async fn given_epub_book_when_marking_invalid_progress_then_it_fails() {
    on_media(EPUB, epub(false), async |s, book, user| {
        let missing = "Resource does not exist in book: ch5.xhtml";
        fails(&s, &book, &user, at_progression("ch5.xhtml", 0.3), missing).await;
        let mut locator = at_position(15);
        locator.href = "ch1.xhtml".to_owned();
        fails(&s, &book, &user, locator, "location.progression is required").await;
        // before the first position
        fails(
            &s,
            &book,
            &user,
            at_progression("ch1.xhtml", 0.3),
            "Invalid progression",
        )
        .await;
    })
    .await;
}

#[tokio::test]
async fn given_epub_book_without_extension_when_marking_progress_then_it_fails() {
    on_media(EPUB, None, async |s, book, user| {
        fails(
            &s,
            &book,
            &user,
            at_progression("ch1.xhtml", 0.3),
            "extension not found",
        )
        .await;
    })
    .await;
}

#[tokio::test]
async fn given_epub_book_when_marking_progress_with_exact_position_then_it_succeeds() {
    on_media(EPUB, epub(false), async |s, book, user| {
        let locator = positions().remove(0);
        mark_progression(&s, &book, &user, progression(locator.clone()))
            .await
            .unwrap();
        let saved = progress(&s, &book, &user).await;
        assert_eq!(saved.locator, Some(locator));
        // 10 pages x 1/30
        assert_eq!((saved.page, saved.completed), (0, false));

        let last = R2Locator {
            media_type: "wrong".to_owned(),
            kobo_span: Some("mine".to_owned()),
            ..at_progression("ch3.xhtml#anchor", 10.0)
        };
        mark_progression(&s, &book, &user, progression(last)).await.unwrap();
        let saved = progress(&s, &book, &user).await;
        assert_eq!((saved.page, saved.completed), (10, true));
        let locator = saved.locator.unwrap();
        assert_eq!(locator.href, "ch3.xhtml#anchor");
        assert_eq!(locator.media_type, "application/xhtml+xml");
        assert_eq!(locator.kobo_span.as_deref(), Some("mine"));
        assert_eq!(locator.locations.unwrap().total_progression, Some(1.0));
    })
    .await;
}

#[tokio::test]
async fn given_epub_book_when_marking_progress_with_skewed_position_then_it_succeeds() {
    on_media(EPUB, epub(false), async |s, book, user| {
        // the name in the address is encoded
        let locator = at_progression("ch%202.xhtml", 1.5);
        mark_progression(&s, &book, &user, progression(locator)).await.unwrap();
        let saved = progress(&s, &book, &user).await.locator.unwrap();
        assert_eq!(saved.href, "ch%202.xhtml");
        let locations = saved.locations.unwrap();
        assert_eq!(locations.progression, Some(1.5));
        // the ones of the position before
        assert_eq!(locations.total_progression, Some(11.0 / 30.0));
        assert_eq!(saved.kobo_span.as_deref(), Some("kobo.10"));
    })
    .await;
}

#[tokio::test]
async fn given_fixed_layout_book_with_a_single_position_then_any_progression_matches() {
    let extension = MediaExtensionEpub {
        positions: positions().into_iter().step_by(10).collect(),
        is_fixed_layout: true,
        ..Default::default()
    };
    on_media(EPUB, Some(extension), async |s, book, user| {
        mark_progression(&s, &book, &user, progression(at_progression("ch1.xhtml", 0.0)))
            .await
            .unwrap();
        let saved = progress(&s, &book, &user).await;
        assert_eq!(saved.locator.unwrap().kobo_span.as_deref(), Some("kobo.0"));
    })
    .await;
}

// Cases which the original doesn't test

#[tokio::test]
async fn read_progress_of_pages() {
    on_media("application/zip", None, async |s, book, user| {
        let mut events = s.events.subscribe();
        for page in [0, 11] {
            let error = mark_read_progress(&s, &book, &user, page).await.unwrap_err();
            assert!(matches!(error, Error::InvalidArgument(_)));
        }
        mark_read_progress(&s, &book, &user, 10).await.unwrap();
        assert!(progress(&s, &book, &user).await.completed);
        delete_read_progress(&s, &book, &user).await.unwrap();
        delete_read_progress(&s, &book, &user).await.unwrap();
        assert_eq!(
            kinds(&received(&mut events)),
            ["ReadProgressChanged", "ReadProgressDeleted"]
        );
    })
    .await;
    // only for books made of images
    on_media(EPUB, epub(true), async |s, book, user| {
        let error = mark_read_progress(&s, &book, &user, 1).await.unwrap_err();
        assert!(error.to_string().contains("not Divina compatible"));
        edit(&s, async |c| {
            let mut media = dao::media::find_by_id(c, &book.id).await?;
            media.epub_divina_compatible = true;
            dao::media::update(c, &media).await
        })
        .await;
        mark_read_progress(&s, &book, &user, 2).await.unwrap();
        let saved = progress(&s, &book, &user).await;
        assert_eq!(saved.locator, Some(positions().remove(1)));
    })
    .await;
}

#[tokio::test]
async fn thumbnails() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        write_cbz(&dir.join("library/series/1.cbz"), 1, &[]);
        scan(&s, &library).await;
        let book = all_books(&s).await.remove(0);
        // not analyzed yet, which is not an error
        generate_thumbnail_and_persist(&s, &book).await.unwrap();
        assert!(get_thumbnail(&s, &book.id).await.unwrap().is_none());
        assert!(get_thumbnail_bytes(&s, &book.id, None).await.unwrap().is_none());

        analyze_and_persist(&s, &book).await.unwrap();
        let mut events = s.events.subscribe();
        for _ in 0..2 {
            generate_thumbnail_and_persist(&s, &book).await.unwrap();
        }
        for event in received(&mut events) {
            let DomainEvent::ThumbnailBookAdded(t) = &*event else {
                panic!("{event:?}")
            };
            assert!(t.selected && t.thumbnail.is_none() && t.file_size > 0);
        }
        let all = async || {
            let mut c = conn(&s).await;
            dao::thumbnail::find_all_by_owner_id(&mut c, ThumbnailOwner::Book, &book.id)
                .await
                .unwrap()
        };
        assert_eq!(all().await.len(), 1);
        let small = get_thumbnail_bytes(&s, &book.id, Some(50)).await.unwrap().unwrap();
        assert_eq!(small.media_type, "image/jpeg");
        assert_eq!(get_dimension(&small.bytes).unwrap().height, 50);
        let original = get_thumbnail_bytes_original(&s, &book.id).await.unwrap().unwrap();
        assert_eq!(original.media_type, "image/png");

        // the generated one is replaced, but not the others
        let image = write(&dir.join("library/series/1.png"), png(3, 4));
        let sidecar = Thumbnail {
            kind: ThumbnailType::Sidecar,
            thumbnail: None,
            url: Some(path_to_url(&image, false)),
            media_type: "image/png".to_owned(),
            ..uploaded_thumbnail(&book.id)
        };
        let added = add_thumbnail_for_book(&s, sidecar, MarkSelectedPreference::IfNoneOrGenerated).await;
        assert!(added.unwrap().selected);
        generate_thumbnail_and_persist(&s, &book).await.unwrap();
        let selected = get_thumbnail(&s, &book.id).await.unwrap().unwrap();
        assert_eq!(selected.kind, ThumbnailType::Sidecar);
        let bytes = get_thumbnail_bytes_by_thumbnail_id(&s, &selected.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(bytes.bytes, png(3, 4));

        // another one is selected when the file disappears
        std::fs::remove_file(&image).unwrap();
        let selected = get_thumbnail(&s, &book.id).await.unwrap().unwrap();
        assert_eq!(selected.kind, ThumbnailType::Generated);
        assert_eq!(all().await.len(), 1);
        assert!(delete_thumbnail_for_book(&s, selected).await.is_err());

        let uploaded = add_thumbnail_for_book(&s, uploaded_thumbnail(&book.id), MarkSelectedPreference::Yes)
            .await
            .unwrap();
        delete_thumbnail_for_book(&s, uploaded).await.unwrap();
        let selected = get_thumbnail(&s, &book.id).await.unwrap().unwrap();
        assert_eq!(selected.kind, ThumbnailType::Generated);

        let ids = std::slice::from_ref(&book.id);
        assert!(find_book_thumbnails_to_regenerate(&s, true).await.unwrap() == ids);
        assert!(find_book_thumbnails_to_regenerate(&s, false).await.unwrap() == ids);
        s.settings
            .update(|s| s.thumbnail_size = ThumbnailSize::Default)
            .await
            .unwrap();
    })
    .await;
}

#[tokio::test]
async fn pages_can_be_converted_or_resized() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        write_cbz(&dir.join("library/series/1.cbz"), 2, &[]);
        scan(&s, &library).await;
        let book = all_books(&s).await.remove(0);
        assert!(matches!(
            get_book_page(&s, with_media(&s, &book).await.unwrap(), 1, None, None).await,
            Err(Error::MediaNotReady)
        ));
        analyze_and_persist(&s, &book).await.unwrap();
        let page = async |number, convert_to, resize_to| {
            let page = get_book_page(&s, with_media(&s, &book).await?, number, convert_to, resize_to).await?;
            Ok::<_, Error>((page.media_type, get_dimension(&page.bytes).unwrap()))
        };
        let size = |width, height| Dimension { width, height };
        assert_eq!(
            page(2, None, None).await.unwrap(),
            ("image/png".to_owned(), size(102, 150))
        );
        let png = page(1, Some(ImageType::Png), None).await.unwrap();
        assert_eq!(png, ("image/png".to_owned(), size(101, 150)));
        let jpeg = page(1, Some(ImageType::Jpeg), None).await.unwrap();
        assert_eq!(jpeg, ("image/jpeg".to_owned(), size(101, 150)));
        assert_eq!(page(1, None, Some(75)).await.unwrap().0, "image/jpeg");
        assert!(matches!(page(3, None, None).await, Err(Error::IndexOutOfBounds(_))));

        edit(&s, async |c| {
            let mut media = dao::media::find_by_id(c, &book.id).await?;
            media.pages[0].media_type = "image/unknown".to_owned();
            dao::media::update(c, &media).await
        })
        .await;
        let error = page(1, Some(ImageType::Jpeg), None).await.unwrap_err();
        assert!(matches!(error, Error::ImageConversion { .. }));
    })
    .await;
}

/// A scan can change a book while a task reads its file.
#[tokio::test]
async fn hashes_are_not_saved_when_the_book_has_changed() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        write(&dir.join("library/series/1.cbz"), "1");
        scan(&s, &library).await;
        let old = all_books(&s).await.remove(0);
        write(&dir.join("library/series/1.cbz"), "12");
        scan(&s, &library).await;
        hash_and_persist(&s, &old).await.unwrap();
        let book = all_books(&s).await.remove(0);
        assert_eq!((book.file_size, book.file_hash.as_str()), (2, ""));
        hash_and_persist(&s, &book).await.unwrap();
        assert!(!all_books(&s).await[0].file_hash.is_empty());

        // disabled by default for this one
        hash_koreader_and_persist(&s, &book).await.unwrap();
        assert_eq!(all_books(&s).await[0].file_hash_koreader, "");
        edit(&s, async |c| {
            let library = Library {
                hash_koreader: true,
                ..library.clone()
            };
            dao::library::update(c, &library).await
        })
        .await;
        hash_koreader_and_persist(&s, &book).await.unwrap();
        let book = all_books(&s).await.remove(0);
        assert!(!book.file_hash_koreader.is_empty() && !book.file_hash.is_empty());
    })
    .await;
}
