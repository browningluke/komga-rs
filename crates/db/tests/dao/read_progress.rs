use super::*;
use dao::read_progress::*;
use komga_db::sql;
use sea_query::{Expr, ExprTrait};

async fn setup_users<const N: usize>(c: &mut Conn) -> (Series, [Book; N], [KomgaUser; 2]) {
    let (_, series, books) = setup_books(c).await;
    let users = [1, 2].map(|i| KomgaUser::new(format!("user{i}@example.org"), ""));
    for u in &users {
        dao::komga_user::insert(c, u).await.unwrap();
    }
    (series, books, users)
}

/// Books which are read, and in progress.
async fn counts(c: &mut Conn, user: &KomgaUser) -> Option<(i32, i32)> {
    let query = sql::select_all("read_progress_series")
        .and_where(Expr::col("user_id").eq(user.id.as_str()))
        .take();
    let row = c.fetch_optional(&query).await.unwrap()?;
    assert!(
        row.get::<Option<NaiveDateTime>>("most_recent_read_date")
            .unwrap()
            .is_some()
    );
    assert_close(row.get("last_modified_date").unwrap(), now());
    Some((row.get("read_count").unwrap(), row.get("in_progress_count").unwrap()))
}

#[tokio::test]
async fn save_and_update() {
    on_all_databases(async |c| {
        let (_, [book], [user, _]) = setup_users(c).await;
        let progress = ReadProgress {
            device_id: "id".into(),
            device_name: "name".into(),
            locator: Some(R2Locator {
                href: "chapter.html".into(),
                media_type: "text/html".into(),
                locations: Some(R2Location {
                    progression: Some(0.25),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            read_date: date("2020-01-01T10:00:00.5"),
            ..ReadProgress::new(&book.id, &user.id, 5, false)
        };
        save(c, &progress).await.unwrap();
        let created = find_by_book_id_and_user_id_or_null(c, &book.id, &user.id)
            .await
            .unwrap()
            .unwrap();
        assert_close(created.created_date, now());
        let same_dates = |p: &ReadProgress, from: &ReadProgress| ReadProgress {
            created_date: from.created_date,
            last_modified_date: from.last_modified_date,
            ..p.clone()
        };
        assert_eq!(created, same_dates(&progress, &created));

        let updated = ReadProgress {
            read_date: date("2019-01-01T10:00:00"),
            ..ReadProgress::new(&book.id, &user.id, 10, true)
        };
        save(c, &updated).await.unwrap();
        let all = find_all_by_user_id(c, &user.id).await.unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0], same_dates(&updated, &all[0]));
        assert_eq!(all[0].created_date, created.created_date);
        assert_ne!(all[0].last_modified_date, created.last_modified_date);
        assert_close(all[0].last_modified_date, now());
    })
    .await;
}

#[tokio::test]
async fn series_counts_are_updated() {
    on_all_databases(async |c| {
        let (series, books, [user1, user2]) = setup_users::<4>(c).await;
        let progress = |b: usize, u: &KomgaUser, completed| ReadProgress::new(&books[b].id, &u.id, 1, completed);
        save(c, &progress(0, &user1, false)).await.unwrap();
        assert_eq!(counts(c, &user1).await, Some((0, 1)));
        // the last one wins for the same book
        let all = [
            progress(0, &user1, false),
            progress(0, &user1, true),
            progress(1, &user1, true),
            progress(2, &user1, false),
            progress(0, &user2, true),
            progress(3, &user2, true),
        ];
        save_all(c, &all).await.unwrap();
        assert_eq!(counts(c, &user1).await, Some((2, 1)));
        assert_eq!(counts(c, &user2).await, Some((2, 0)));
        assert_eq!(find_all(c).await.unwrap().len(), 5);
        assert_eq!(find_all_by_book_id(c, &books[0].id).await.unwrap().len(), 2);
        let some = [books[0].id.clone(), books[3].id.clone()];
        assert_eq!(
            find_all_by_book_ids_and_user_id(c, &some, &user1.id)
                .await
                .unwrap()
                .len(),
            1
        );

        delete(c, &books[1].id, &user1.id).await.unwrap();
        assert_eq!(counts(c, &user1).await, Some((1, 1)));
        delete_by_book_ids_and_user_id(c, &some, &user1.id).await.unwrap();
        assert_eq!(counts(c, &user1).await, Some((0, 1)));
        assert_eq!(counts(c, &user2).await, Some((2, 0)));
        delete_by_book_id(c, &books[3].id).await.unwrap();
        assert_eq!(counts(c, &user2).await, Some((1, 0)));
        delete_by_book_ids(c, &[books[0].id.clone(), books[2].id.clone()])
            .await
            .unwrap();
        assert_eq!(counts(c, &user1).await, None);
        assert_eq!(counts(c, &user2).await, None);

        save_all(c, &all).await.unwrap();
        delete_by_user_id(c, &user1.id).await.unwrap();
        assert_eq!((counts(c, &user1).await, counts(c, &user2).await), (None, Some((2, 0))));
        delete_by_series_ids(c, &[series.id]).await.unwrap();
        assert_eq!(counts(c, &user2).await, None);
        delete_all(c).await.unwrap();
        assert!(find_all(c).await.unwrap().is_empty());
        save_all(c, &[]).await.unwrap();
    })
    .await;
}
