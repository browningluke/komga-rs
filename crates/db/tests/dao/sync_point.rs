use super::*;
use dao::sync_point::*;
use komga_core::page::{Page, Pageable};
use komga_core::search::SearchContext;
use sea_query::{Condition, Expr, ExprTrait};

const UNPAGED: Pageable = Pageable {
    page: None,
    sort: vec![],
};

async fn setup_sync<const N: usize>(c: &mut Conn) -> (Library, Series, [Book; N], KomgaUser) {
    let (library, series, books) = setup_books::<N>(c).await;
    insert_metadata(c, &books).await;
    let metadata = SeriesMetadata {
        series_id: series.id.clone(),
        age_rating: Some(10),
        sharing_labels: ["kids".to_string()].into(),
        ..SeriesMetadata::new("Series")
    };
    dao::series_metadata::insert(c, &metadata).await.unwrap();
    for b in &books {
        let media = Media {
            book_id: b.id.clone(),
            ..Media::default()
        };
        dao::media::insert(c, &media).await.unwrap();
        let thumbnail = Thumbnail {
            selected: true,
            ..Thumbnail::new(&b.id, ThumbnailType::Generated, "", Dimension { width: 1, height: 1 })
        };
        dao::thumbnail::insert(c, dao::thumbnail::ThumbnailOwner::Book, &thumbnail)
            .await
            .unwrap();
    }
    let series = Series {
        book_count: N as i32,
        ..series
    };
    dao::series::update(c, &series, false).await.unwrap();
    let user = KomgaUser::new("user@example.org", "");
    dao::komga_user::insert(c, &user).await.unwrap();
    (library, series, books, user)
}

fn except(book: &Book) -> Condition {
    Condition::all().add(Expr::col(("book", "id")).ne(book.id.as_str()))
}

fn book_ids(page: Page<SyncPointBook>) -> Vec<String> {
    sorted(page.content.into_iter().map(|b| b.book_id))
}

#[tokio::test]
async fn books() {
    on_all_databases(async |c| {
        let (_, _, books, user) = setup_sync::<5>(c).await;
        let [removed, added, changed, read, same] = &books;
        let from = create(c, Some("key"), &user.id, except(added)).await.unwrap();
        let found = find_by_id_or_null(c, &from.id).await.unwrap().unwrap();
        assert_eq!((&found.user_id, found.api_key_id.as_deref()), (&user.id, Some("key")));
        assert!(find_by_id_or_null(c, "x").await.unwrap().is_none());

        let page = find_books_by_id(c, &from.id, false, &Pageable::paged(0, 3))
            .await
            .unwrap();
        assert_eq!((page.total, page.content.len()), (4, 3));
        let all = find_books_by_id(c, &from.id, false, &UNPAGED).await.unwrap().content;
        let book = all.iter().find(|b| b.book_id == same.id).unwrap();
        assert_eq!(
            (book.file_last_modified, book.file_size),
            (same.file_last_modified, same.file_size)
        );
        assert!(book.thumbnail_id.is_some() && !book.synced);

        dao::book::update(
            c,
            &Book {
                file_size: 100,
                ..changed.clone()
            },
        )
        .await
        .unwrap();
        dao::read_progress::save(c, &ReadProgress::new(&read.id, &user.id, 1, false))
            .await
            .unwrap();
        let to = create(c, None, &user.id, except(removed)).await.unwrap();

        let (from, to) = (from.id.as_str(), to.id.as_str());
        for (only_not_synced, synced) in [(false, false), (true, false), (false, true), (true, true)] {
            if synced && !only_not_synced {
                let present: Vec<String> = books[1..].iter().map(|b| b.id.clone()).collect();
                mark_books_synced(c, to, false, &present).await.unwrap();
                mark_books_synced(c, to, true, std::slice::from_ref(&removed.id))
                    .await
                    .unwrap();
                mark_books_synced(c, to, true, std::slice::from_ref(&removed.id))
                    .await
                    .unwrap();
                mark_books_synced(c, to, false, &[]).await.unwrap();
            }
            let expected = |book: &Book| {
                if synced && only_not_synced {
                    vec![]
                } else {
                    vec![book.id.clone()]
                }
            };
            let n = only_not_synced;
            assert_eq!(
                book_ids(find_books_added(c, from, to, n, &UNPAGED).await.unwrap()),
                expected(added)
            );
            assert_eq!(
                book_ids(find_books_removed(c, from, to, n, &UNPAGED).await.unwrap()),
                expected(removed)
            );
            assert_eq!(
                book_ids(find_books_changed(c, from, to, n, &UNPAGED).await.unwrap()),
                expected(changed)
            );
            let progress = find_books_read_progress_changed(c, from, to, n, &UNPAGED)
                .await
                .unwrap();
            assert_eq!(book_ids(progress), expected(read));
        }
        assert_eq!(find_books_by_id(c, to, true, &UNPAGED).await.unwrap().total, 0);
        assert_eq!(find_books_by_id(c, from, true, &UNPAGED).await.unwrap().total, 4);

        delete_by_user_id_and_api_key_ids(c, &user.id, &ids(&["key"]))
            .await
            .unwrap();
        assert!(find_by_id_or_null(c, from).await.unwrap().is_none());
        delete_by_user_id(c, "other").await.unwrap();
        assert!(find_by_id_or_null(c, to).await.unwrap().is_some());
        delete_one(c, to).await.unwrap();
        assert!(find_by_id_or_null(c, to).await.unwrap().is_none());
        create(c, None, &user.id, Condition::all()).await.unwrap();
        delete_by_user_id(c, &user.id).await.unwrap();
        delete_all(c).await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn on_deck() {
    on_all_databases(async |c| {
        let (library, _, books, user) = setup_sync::<3>(c).await;
        let context = SearchContext::new(&user);
        let point = create(c, None, &user.id, Condition::all()).await.unwrap().id;
        let on_deck = ids(&[SYNC_POINT_ON_DECK_ID]);

        // nothing was read
        add_on_deck(c, &point, &context, None).await.unwrap();
        assert_eq!(
            find_read_lists_by_id(c, &point, false, &UNPAGED).await.unwrap().total,
            0
        );

        let progress = ReadProgress {
            read_date: date("2024-01-01T10:00:00.5"),
            ..ReadProgress::new(&books[0].id, &user.id, 1, true)
        };
        dao::read_progress::save(c, &progress).await.unwrap();
        let restricted = |age, restriction, allow: &[&str], exclude: &[&str]| SearchContext {
            restrictions: ContentRestrictions::new(Some(AgeRestriction { age, restriction }), allow, exclude),
            ..context.clone()
        };
        let library_ids = [library.id.clone()];
        let other_ids = ids(&["other"]);
        for (context, libraries, expected) in [
            (context.clone(), None, true),
            (context.clone(), Some(library_ids.as_slice()), true),
            (context.clone(), Some(other_ids.as_slice()), false),
            (restricted(9, AllowExclude::AllowOnly, &[], &[]), None, false),
            (restricted(9, AllowExclude::AllowOnly, &["kids"], &[]), None, true),
            (restricted(10, AllowExclude::AllowOnly, &[], &["kids"]), None, false),
            (restricted(10, AllowExclude::Exclude, &[], &[]), None, false),
            (restricted(11, AllowExclude::Exclude, &["other"], &[]), None, false),
            (restricted(11, AllowExclude::Exclude, &["kids"], &[]), None, true),
        ] {
            let point = create(c, None, &user.id, Condition::all()).await.unwrap().id;
            add_on_deck(c, &point, &context, libraries).await.unwrap();
            let found = find_book_ids_by_read_list_ids(c, &point, &on_deck).await.unwrap();
            let found: Vec<String> = found.into_iter().map(|b| b.book_id).collect();
            let expected = if expected { vec![books[1].id.clone()] } else { vec![] };
            assert_eq!(found, expected, "{context:?} {libraries:?}");
        }
        assert!(add_on_deck(c, &point, &SearchContext::empty(), None).await.is_err());

        // the first book read is not on deck anymore when another one is in progress
        add_on_deck(c, &point, &context, None).await.unwrap();
        let lists = find_read_lists_by_id(c, &point, true, &UNPAGED).await.unwrap().content;
        assert_eq!((lists.len(), lists[0].read_list_name.as_str()), (1, "On Deck"));
        assert_eq!(lists[0].last_modified_date, progress.read_date);
        let in_progress = ReadProgress::new(&books[1].id, &user.id, 1, false);
        dao::read_progress::save(c, &in_progress).await.unwrap();
        let next = create(c, None, &user.id, Condition::all()).await.unwrap().id;
        add_on_deck(c, &next, &context, None).await.unwrap();
        assert_eq!(find_read_lists_by_id(c, &next, false, &UNPAGED).await.unwrap().total, 0);
        delete_all(c).await.unwrap();
    })
    .await;
}

#[tokio::test]
async fn read_lists() {
    on_all_databases(async |c| {
        let (_, _, _, user) = setup_sync::<1>(c).await;
        let from = create(c, None, &user.id, Condition::all()).await.unwrap().id;
        let to = create(c, None, &user.id, Condition::all()).await.unwrap().id;
        for (point, id, name) in [
            (&from, "removed", "a"),
            (&from, "renamed", "a"),
            (&from, "same", "a"),
            (&to, "added", "a"),
            (&to, "renamed", "b"),
            (&to, "same", "a"),
        ] {
            let date = "2020-01-01 00:00:00";
            c.execute_script(&format!(
                "insert into sync_point_readlist values ('{point}', '{id}', '{name}', '{date}', '{date}', false)"
            ))
            .await
            .unwrap();
        }
        let (from, to) = (from.as_str(), to.as_str());
        let list_ids = |p: Page<SyncPointReadList>| p.content.into_iter().map(|r| r.read_list_id).collect::<Vec<_>>();
        for (only_not_synced, synced) in [(false, false), (true, false), (false, true), (true, true)] {
            if synced && !only_not_synced {
                mark_read_lists_synced(c, to, false, &ids(&["added", "renamed"]))
                    .await
                    .unwrap();
                mark_read_lists_synced(c, to, true, &ids(&["removed"])).await.unwrap();
            }
            let expected = |id: &str| if synced && only_not_synced { vec![] } else { ids(&[id]) };
            let n = only_not_synced;
            assert_eq!(
                list_ids(find_read_lists_added(c, from, to, n, &UNPAGED).await.unwrap()),
                expected("added")
            );
            assert_eq!(
                list_ids(find_read_lists_changed(c, from, to, n, &UNPAGED).await.unwrap()),
                expected("renamed")
            );
            assert_eq!(
                list_ids(find_read_lists_removed(c, from, to, n, &UNPAGED).await.unwrap()),
                expected("removed")
            );
        }
        assert_eq!(
            list_ids(find_read_lists_by_id(c, to, true, &UNPAGED).await.unwrap()),
            ["same"]
        );
    })
    .await;
}
