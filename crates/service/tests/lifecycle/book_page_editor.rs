//! `BookPageEditor`, which the original doesn't test.
use super::*;
use komga_core::Error;
use komga_core::task::DEFAULT_PRIORITY;
use komga_media::zip_file::ZipFile;
use komga_service::book_lifecycle::{analyze_and_persist, hash_pages_and_persist};
use komga_service::book_page_editor::remove_hashed_pages;
use komga_service::page_hash_lifecycle::create_or_update;

async fn hashed_book(s: &Services, dir: &Path, pages: i32) -> (Library, Book) {
    let library = Library {
        hash_pages: true,
        ..insert_library(s, &dir.join("library")).await
    };
    edit(s, async |c| dao::library::update(c, &library).await).await;
    write_cbz(
        &dir.join("library/series/a.cbz"),
        pages,
        &[("ComicInfo.xml", "<ComicInfo/>")],
    );
    scan(s, &library).await;
    let book = all_books(s).await.remove(0);
    analyze_and_persist(s, &book).await.unwrap();
    hash_pages_and_persist(s, &book).await.unwrap();
    (library, book)
}

fn numbered(media: &Media, numbers: &[i32]) -> Vec<BookPageNumbered> {
    let page = |n: &i32| BookPageNumbered {
        page: media.pages[*n as usize - 1].clone(),
        page_number: *n,
    };
    numbers.iter().map(page).collect()
}

fn known(page: &BookPageNumbered, action: PageHashAction) -> PageHashKnown {
    PageHashKnown {
        hash: page.page.file_hash.clone(),
        size: page.page.file_size,
        action,
        delete_count: 0,
        match_count: 0,
        created_date: now(),
        last_modified_date: now(),
    }
}

/// Names and contents.
fn entries(path: &Path) -> Vec<(String, Vec<u8>)> {
    let zip = ZipFile::open(path).unwrap();
    let read = |e| (ZipFile::read_verified(&zip, e).unwrap(), e.name.clone());
    zip.entries
        .iter()
        .map(read)
        .map(|(content, name)| (name, content))
        .collect()
}

#[tokio::test]
async fn pages_are_removed() {
    for (numbers, expected) in [(vec![2], None), (vec![1, 4], Some(BookAction::GenerateThumbnail))] {
        on_all_databases(async |s, dir| {
            let (library, book) = hashed_book(&s, dir, 4).await;
            let before = media_of(&s, &book).await;
            let to_delete = numbered(&before, &numbers);
            for page in &to_delete {
                create_or_update(&s, &known(page, PageHashAction::DeleteManual))
                    .await
                    .unwrap();
            }
            let content = entries(&book.path());
            let mut events = s.events.subscribe();
            assert_eq!(remove_hashed_pages(&s, &book, &to_delete).await.unwrap(), expected);

            assert_eq!(files_in(&dir.join("library/series")), ["a.cbz"]);
            let deleted: Vec<_> = to_delete.iter().map(|p| p.page.file_name.clone()).collect();
            let kept: Vec<_> = content
                .into_iter()
                .filter(|(name, _)| !deleted.contains(name))
                .collect();
            assert_eq!(entries(&book.path()), kept);
            let after = media_of(&s, &book).await;
            let pages: Vec<_> = before
                .pages
                .iter()
                .filter(|p| !deleted.contains(&p.file_name))
                .cloned()
                .collect();
            assert_eq!(after.page_count as usize, pages.len());
            assert_eq!((&after.pages, &after.files), (&pages, &before.files));
            assert_eq!(kinds(&received(&mut events)), ["BookUpdated"]);
            assert_eq!(history(&s).await, vec!["DuplicatePageDeleted"; numbers.len()]);
            for page in &to_delete {
                let hash = dao::page_hash::find_known(&mut conn(&s).await, &page.page.file_hash).await;
                assert_eq!(hash.unwrap().unwrap().delete_count, 1);
            }
            // nothing is new for the next scan
            let edited = all_books(&s).await.remove(0);
            assert_eq!((&edited.id, &edited.url), (&book.id, &book.url));
            scan(&s, &library).await;
            assert_eq!(media_of(&s, &book).await.status, MediaStatus::Ready);
            assert_eq!(all_books(&s).await[0].number, 1);
        })
        .await;
    }
}

#[tokio::test]
async fn nothing_changes_when_pages_can_not_be_removed() {
    on_all_databases(async |s, dir| {
        let (library, book) = hashed_book(&s, dir, 3).await;
        let ready = media_of(&s, &book).await;
        let content = std::fs::read(book.path()).unwrap();
        let set_media = async |media: Media| edit(&s, async |c| dao::media::update(c, &media).await).await;
        let page = numbered(&ready, &[2]);

        // these don't match the book anymore
        for change in [
            |p: &mut BookPageNumbered| p.page_number = 1,
            |p: &mut BookPageNumbered| p.page.file_hash = "x".to_owned(),
            |p: &mut BookPageNumbered| p.page.file_name = "x".to_owned(),
            |p: &mut BookPageNumbered| p.page.media_type = "x".to_owned(),
        ] {
            let mut other = page.clone();
            change(&mut other[0]);
            assert_eq!(remove_hashed_pages(&s, &book, &other).await.unwrap(), None);
        }
        set_media(Media {
            status: MediaStatus::Outdated,
            ..ready.clone()
        })
        .await;
        assert!(matches!(
            remove_hashed_pages(&s, &book, &page).await,
            Err(Error::MediaNotReady)
        ));
        set_media(Media {
            media_type: Some("application/epub+zip".to_owned()),
            ..ready.clone()
        })
        .await;
        let refused = remove_hashed_pages(&s, &book, &page).await;
        assert!(matches!(refused, Err(Error::MediaUnsupported { .. })));
        set_media(ready.clone()).await;

        // a book needs at least a page, and it's not tried again
        let all = remove_hashed_pages(&s, &book, &numbered(&ready, &[1, 2, 3])).await;
        assert!(matches!(all, Err(Error::BookConversion(_))));
        assert_eq!(remove_hashed_pages(&s, &book, &page).await.unwrap(), None);
        assert_eq!(files_in(&dir.join("library/series")), ["a.cbz"]);
        assert_eq!(std::fs::read(book.path()).unwrap(), content);
        assert_eq!(all_books(&s).await, std::slice::from_ref(&book));
        assert!(history(&s).await.is_empty());
        scan(&s, &library).await;
        assert_eq!(media_of(&s, &book).await.status, MediaStatus::Ready);
    })
    .await;
}

/// The original writes the damaged page with a valid checksum, or loses one of the pages.
#[tokio::test]
async fn unusual_archives_are_not_changed() {
    for damaged in [true, false] {
        on_all_databases(async |s, dir| {
            let (library, book) = hashed_book(&s, dir, 3).await;
            if damaged {
                let mut content = std::fs::read(book.path()).unwrap();
                // a pixel of the last page, which is not compressed
                let at = content.len() * 9 / 10;
                content[at] ^= 1;
                write(&book.path(), content);
            } else {
                let mut zip = ZipWriter::new(File::create(book.path()).unwrap());
                for (name, width) in [("1.png", 10), ("2.png", 20), ("2.png", 30)] {
                    zip.add(name, png(width, 10).as_slice()).unwrap();
                }
                zip.finish().unwrap();
                set_date(&book.path(), next_date());
                set_date(&dir.join("library/series"), next_date());
            }
            scan(&s, &library).await;
            let book = all_books(&s).await.remove(0);
            analyze_and_persist(&s, &book).await.unwrap();
            hash_pages_and_persist(&s, &book).await.unwrap();
            let content = std::fs::read(book.path()).unwrap();
            let page = numbered(&media_of(&s, &book).await, &[1]);
            remove_hashed_pages(&s, &book, &page).await.unwrap_err();
            assert_eq!(files_in(&dir.join("library/series")), ["a.cbz"]);
            assert_eq!(std::fs::read(book.path()).unwrap(), content);
        })
        .await;
    }
}

#[tokio::test]
async fn tasks_remove_duplicate_pages() {
    on_all_databases(async |s, dir| {
        let (library, book) = hashed_book(&s, dir, 3).await;
        let page = numbered(&media_of(&s, &book).await, &[1]);
        create_or_update(&s, &known(&page[0], PageHashAction::DeleteAuto))
            .await
            .unwrap();
        s.start().await.unwrap();
        s.task_emitter
            .scan_library(&library.id, false, DEFAULT_PRIORITY)
            .await
            .unwrap();
        super::tasks::wait_for_tasks(&s).await;
        assert_eq!(media_of(&s, &book).await.page_count, 2);
        assert_eq!(history(&s).await, ["DuplicatePageDeleted"]);
        assert_eq!(s.task_metrics.get()["RemoveHashedPages"].failures, 0);
        assert!(s.task_metrics.get().contains_key("GenerateBookThumbnail"));
    })
    .await;
}
