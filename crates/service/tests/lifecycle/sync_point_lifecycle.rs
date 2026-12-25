//! Ports `SyncPointLifecycleTest.kt`. The functions named `take...` there are [`take`] here: one function finds the
//! items of all kinds, and another one marks them as synced.
use super::*;
use komga_core::page::Pageable;
use komga_service::sync_point_lifecycle::{SyncItems, create_sync_point, find_items_to_sync, mark_synced};
use komga_service::{book_lifecycle, series_lifecycle};
use std::collections::BTreeSet;

const EPUB: &str = "application/epub+zip";

async fn set_media(s: &Services, book: &Book, status: MediaStatus, media_type: &str) {
    let mut media = media_of(s, book).await;
    media.status = status;
    media.media_type = Some(media_type.to_owned());
    edit(s, async |c| dao::media::update(c, &media).await).await;
}

/// Books which can be synced.
async fn add_epubs(s: &Services, library: &Library, name: &str, books: &[&str]) -> (Series, Vec<Book>) {
    let (series, books) = add_series(s, library, name, books).await;
    for book in &books {
        set_media(s, book, MediaStatus::Ready, EPUB).await;
    }
    (series, books)
}

async fn edit_book(s: &Services, book: &Book, change: impl FnOnce(&mut Book)) {
    let mut c = conn(s).await;
    let mut book = dao::book::find_by_id_or_null(&mut c, &book.id).await.unwrap().unwrap();
    drop(c);
    change(&mut book);
    edit(s, async |c| dao::book::update(c, &book).await).await;
}

async fn edit_series_metadata(s: &Services, series: &Series, change: impl FnOnce(&mut SeriesMetadata)) {
    let mut metadata = dao::series_metadata::find_by_id(&mut conn(s).await, &series.id)
        .await
        .unwrap();
    change(&mut metadata);
    edit(s, async |c| dao::series_metadata::update(c, &metadata).await).await;
}

async fn sync_point(s: &Services, user: &KomgaUser, library: &Library) -> String {
    let libraries = [library.id.clone()];
    create_sync_point(s, user, None, Some(&libraries)).await.unwrap().id
}

async fn find(s: &Services, from: Option<&str>, to: &str, limit: usize) -> SyncItems {
    find_items_to_sync(&mut conn(s).await, from, to, limit).await.unwrap()
}

async fn take(s: &Services, from: Option<&str>, to: &str, limit: usize) -> SyncItems {
    let items = find(s, from, to, limit).await;
    let mut c = s.begin().await.unwrap();
    mark_synced(&mut c, to, &items).await.unwrap();
    c.commit().await.unwrap();
    items
}

fn ids(books: &[SyncPointBook]) -> Vec<&str> {
    sorted(books.iter().map(|b| b.book_id.as_str()))
}

fn ids_of<'a>(books: impl IntoIterator<Item = &'a Book>) -> Vec<&'a str> {
    sorted(books.into_iter().map(|b| b.id.as_str()))
}

/// Kinds and ids of all the items.
fn all(items: &SyncItems) -> Vec<(&'static str, &str)> {
    let mut all = vec![];
    for (kind, books) in [
        ("added", &items.books_added),
        ("changed", &items.books_changed),
        ("removed", &items.books_removed),
        ("read", &items.books_read_progress_changed),
    ] {
        all.extend(books.iter().map(|b| (kind, b.book_id.as_str())));
    }
    for (kind, lists) in [
        ("list added", &items.read_lists_added),
        ("list changed", &items.read_lists_changed),
        ("list removed", &items.read_lists_removed),
    ] {
        all.extend(lists.iter().map(|r| (kind, r.read_list_id.as_str())));
    }
    all
}

#[tokio::test]
async fn given_user_when_creating_syncpoint_then_all_in_scope_books_are_included() {
    on_all_databases(async |s, dir| {
        let [library1, library2, library3] = [
            insert_library(&s, &dir.join("1")).await,
            insert_library(&s, &dir.join("2")).await,
            insert_library(&s, &dir.join("3")).await,
        ];
        let user = KomgaUser {
            shared_all_libraries: false,
            shared_libraries_ids: [library1.id.clone(), library2.id.clone()].into(),
            restrictions: ContentRestrictions::new(
                Some(AgeRestriction {
                    age: 18,
                    restriction: AllowExclude::Exclude,
                }),
                [""; 0],
                ["exclude"],
            ),
            ..KomgaUser::new("user1@example.org", "")
        };
        edit(&s, async |c| dao::komga_user::insert(c, &user).await).await;

        let names = ["deleted", "media not ready", "not epub", "valid"];
        let (_, books) = add_epubs(&s, &library1, "series1", &names).await;
        let named = |name: &str| books.iter().find(|b| b.name == name).unwrap();
        edit_book(&s, named("valid"), |b| {
            b.file_hash = "hash".to_owned();
            b.file_size = 12;
        })
        .await;
        edit_book(&s, named("deleted"), |b| b.deleted_date = Some(local_now())).await;
        set_media(&s, named("media not ready"), MediaStatus::Error, EPUB).await;
        set_media(&s, named("not epub"), MediaStatus::Ready, "application/zip").await;
        let (age, _) = add_epubs(&s, &library1, "age restricted", &["age"]).await;
        edit_series_metadata(&s, &age, |m| m.age_rating = Some(20)).await;
        let (label, _) = add_epubs(&s, &library1, "label restricted", &["label"]).await;
        edit_series_metadata(&s, &label, |m| m.sharing_labels = ["exclude".to_owned()].into()).await;
        let (_, other_library) = add_epubs(&s, &library2, "series2", &["not in list"]).await;
        add_epubs(&s, &library3, "series3", &["unauthorized"]).await;

        let libraries = [library1.id.clone()];
        let created = create_sync_point(&s, &user, None, Some(&libraries)).await.unwrap();
        assert_eq!(created.user_id, user.id);
        let unpaged = Pageable::unpaged();
        let books = dao::sync_point::find_books_by_id(&mut conn(&s).await, &created.id, false, &unpaged).await;
        let books = books.unwrap().content;
        let valid = dao::book::find_by_id_or_null(&mut conn(&s).await, &named("valid").id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ids(&books), [valid.id.as_str()]);
        assert_eq!((books[0].file_hash.as_str(), books[0].file_size), ("hash", 12));
        assert_eq!(books[0].file_last_modified, valid.file_last_modified);

        // the key, and all the libraries of the user
        let created = create_sync_point(&s, &user, Some("key"), None).await.unwrap();
        assert_eq!(created.api_key_id.as_deref(), Some("key"));
        let items = find(&s, None, &created.id, 10).await;
        assert_eq!(ids(&items.books_added), ids_of([&valid, &other_library[0]]));
    })
    .await;
}

#[tokio::test]
async fn given_syncpoint_when_adding_new_books_then_syncpoint_diff_contains_new_books() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("1")).await;
        let user = insert_user(&s, "user1").await;
        add_epubs(&s, &library, "series1", &["valid"]).await;
        let first = sync_point(&s, &user, &library).await;
        let (_, added) = add_epubs(&s, &library, "series2", &["valid 2", "valid 3"]).await;
        let second = sync_point(&s, &user, &library).await;
        let from = Some(first.as_str());

        assert_eq!(ids(&find(&s, from, &second, 10).await.books_added), ids_of(&added));
        let (page1, page2) = (take(&s, from, &second, 1).await, take(&s, from, &second, 1).await);
        assert_eq!((page1.should_continue, page2.should_continue), (true, false));
        assert_eq!((page1.books_added.len(), page2.books_added.len()), (1, 1));
        let both = [page1.books_added, page2.books_added].concat();
        assert_eq!(ids(&both), ids_of(&added));
        assert_eq!(all(&take(&s, from, &second, 1).await), []);
    })
    .await;
}

#[tokio::test]
async fn given_syncpoint_when_deleting_books_then_syncpoint_diff_contains_removed_books() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("1")).await;
        let user = insert_user(&s, "user1").await;
        let (_, books) = add_epubs(&s, &library, "series1", &["1", "2", "3"]).await;
        let first = sync_point(&s, &user, &library).await;
        book_lifecycle::soft_delete_many(&s, vec![books[1].clone()])
            .await
            .unwrap();
        book_lifecycle::delete_one(&s, books[2].clone()).await.unwrap();
        let second = sync_point(&s, &user, &library).await;
        let from = Some(first.as_str());

        assert_eq!(
            ids(&find(&s, from, &second, 10).await.books_removed),
            ids_of(&books[1..])
        );
        let (page1, page2) = (take(&s, from, &second, 1).await, take(&s, from, &second, 1).await);
        assert_eq!((page1.should_continue, page2.should_continue), (true, false));
        let both = [page1.books_removed, page2.books_removed].concat();
        assert_eq!(ids(&both), ids_of(&books[1..]));
        assert_eq!(all(&take(&s, from, &second, 1).await), []);
    })
    .await;
}

#[tokio::test]
async fn given_syncpoint_when_changing_books_then_syncpoint_diff_contains_changed_books() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("1")).await;
        let user = insert_user(&s, "user1").await;
        let (_, books) = add_epubs(&s, &library, "series1", &["1", "2", "3", "4"]).await;
        edit_book(&s, &books[1], |b| b.file_hash = "hash1".to_owned()).await;
        let first = sync_point(&s, &user, &library).await;

        edit_book(&s, &books[0], |b| {
            b.file_last_modified = "2020-01-01T01:01:00".parse().unwrap()
        })
        .await;
        edit_book(&s, &books[1], |b| b.file_hash = "hash2".to_owned()).await;
        let mut metadata = dao::book_metadata::find_by_id(&mut conn(&s).await, &books[2].id)
            .await
            .unwrap();
        metadata.title = "changed".to_owned();
        tokio::time::sleep(Duration::from_millis(5)).await;
        edit(&s, async |c| dao::book_metadata::update(c, &metadata).await).await;
        let second = sync_point(&s, &user, &library).await;
        let from = Some(first.as_str());

        let changed = ids_of(&books[..3]);
        assert_eq!(ids(&find(&s, from, &second, 10).await.books_changed), changed);
        let mut found = vec![];
        for should_continue in [true, true, false] {
            let page = take(&s, from, &second, 1).await;
            assert_eq!((page.books_changed.len(), page.should_continue), (1, should_continue));
            found.extend(page.books_changed);
        }
        assert_eq!(ids(&found), changed);
        assert_eq!(all(&take(&s, from, &second, 1).await), []);
    })
    .await;
}

#[tokio::test]
async fn given_syncpoint_when_books_are_read_then_syncpoint_diff_contains_on_deck_read_list() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("1")).await;
        let user = insert_user(&s, "user1").await;
        let (_, books) = add_epubs(&s, &library, "series1", &["book 1", "book 2", "book 3"]).await;
        let on_deck = async |sync_point: &str| {
            let lists = [SYNC_POINT_ON_DECK_ID.to_owned()];
            let mut c = conn(&s).await;
            let books = dao::sync_point::find_book_ids_by_read_list_ids(&mut c, sync_point, &lists).await;
            books.unwrap().into_iter().map(|b| b.book_id).collect::<Vec<_>>()
        };
        let mut from = sync_point(&s, &user, &library).await;
        assert!(find(&s, None, &from, 10).await.read_lists_added.is_empty());

        // the next book is in the list, until the whole series is read
        for (read, kind, next) in [
            (&books[0], "list added", Some(&books[1])),
            (&books[1], "list changed", Some(&books[2])),
            (&books[2], "list removed", None),
        ] {
            tokio::time::sleep(Duration::from_millis(5)).await;
            book_lifecycle::mark_read_progress_completed(&s, &read.id, &user)
                .await
                .unwrap();
            let to = sync_point(&s, &user, &library).await;
            let items = take(&s, Some(&from), &to, 10).await;
            let lists: Vec<_> = all(&items).into_iter().filter(|(k, _)| *k != "read").collect();
            assert_eq!(lists, [(kind, SYNC_POINT_ON_DECK_ID)]);
            assert_eq!(
                on_deck(&to).await,
                next.map(|b| b.id.clone()).into_iter().collect::<Vec<_>>()
            );
            assert_eq!(all(&take(&s, Some(&from), &to, 10).await), []);
            from = to;
        }
    })
    .await;
}

/// Every kind of change at once: with any limit, each one is sent exactly once, and in the same order.
#[tokio::test]
async fn nothing_is_lost_or_repeated_with_any_limit() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("1")).await;
        let user = insert_user(&s, "user1").await;
        let (series, books) = add_epubs(&s, &library, "series1", &["1", "2", "3", "4", "5"]).await;
        let thumbnails = async |books: &[Book]| {
            for book in books {
                let thumbnail = Thumbnail {
                    selected: true,
                    ..uploaded_thumbnail(&book.id)
                };
                let owner = dao::thumbnail::ThumbnailOwner::Book;
                edit(&s, async |c| dao::thumbnail::insert(c, owner, &thumbnail).await).await;
            }
        };
        thumbnails(&books).await;
        // the first sync ends with the list
        book_lifecycle::mark_read_progress_completed(&s, &books[0].id, &user)
            .await
            .unwrap();
        let first = sync_point(&s, &user, &library).await;
        for limit in 1..=7 {
            let sync_point = sync_point(&s, &user, &library).await;
            let mut found = BTreeSet::new();
            for page in 1.. {
                let items = take(&s, None, &sync_point, limit).await;
                let count = all(&items).len();
                assert_eq!(count, limit.min(6 - (page - 1) * limit), "limit {limit}, page {page}");
                found.extend(all(&items).into_iter().map(|(k, id)| (k, id.to_owned())));
                if !items.should_continue {
                    break;
                }
            }
            assert_eq!(found.len(), 6, "limit {limit}");
            assert!(found.contains(&("list added", SYNC_POINT_ON_DECK_ID.to_owned())));
        }

        let new = make_book("6", &library);
        series_lifecycle::add_books(&s, &series, vec![new.clone()])
            .await
            .unwrap();
        set_media(&s, &new, MediaStatus::Ready, EPUB).await;
        edit_book(&s, &books[1], |b| b.file_size = 100).await;
        book_lifecycle::soft_delete_many(&s, vec![books[2].clone()])
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
        book_lifecycle::mark_read_progress_completed(&s, &books[3].id, &user)
            .await
            .unwrap();
        let expected = [
            ("added", new.id.as_str()),
            ("changed", books[1].id.as_str()),
            ("removed", books[2].id.as_str()),
            ("read", books[3].id.as_str()),
            ("list changed", SYNC_POINT_ON_DECK_ID),
        ];
        for limit in 1..=6 {
            let second = sync_point(&s, &user, &library).await;
            let mut found = vec![];
            loop {
                let items = take(&s, Some(&first), &second, limit).await;
                assert!(all(&items).len() <= limit);
                found.extend(all(&items).into_iter().map(|(k, id)| (k, id.to_owned())));
                if !items.should_continue {
                    break;
                }
            }
            let found: Vec<_> = found.iter().map(|(k, id)| (*k, id.as_str())).collect();
            assert_eq!(found, expected, "limit {limit}");
        }
    })
    .await;
}
