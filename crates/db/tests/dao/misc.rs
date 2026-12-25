use super::*;
use dao::client_settings::{self, ClientSettingDto};
use dao::{authentication_activity, book_projection, historical_event, read_list_request, server_settings, sidecar};
use indexmap::IndexMap;
use komga_core::page::Pageable;

#[tokio::test]
async fn server_settings() {
    on_all_databases(async |c| {
        use server_settings::*;
        // written by the migrations
        assert_eq!(
            get_boolean_by_key(c, "DELETE_EMPTY_COLLECTIONS").await.unwrap(),
            Some(true)
        );
        assert_eq!(get_int_by_key(c, "REMEMBER_ME_DURATION").await.unwrap(), Some(365));
        assert_eq!(
            get_setting_by_key(c, "REMEMBER_ME_KEY").await.unwrap().unwrap().len(),
            64
        );

        save_setting(c, "setting", "value").await.unwrap();
        assert_eq!(
            get_setting_by_key(c, "setting").await.unwrap().as_deref(),
            Some("value")
        );
        assert_eq!(get_boolean_by_key(c, "setting").await.unwrap(), None);
        assert_eq!(get_int_by_key(c, "setting").await.unwrap(), None);
        save_setting(c, "setting", 12).await.unwrap();
        assert_eq!(get_int_by_key(c, "setting").await.unwrap(), Some(12));
        save_setting(c, "setting", false).await.unwrap();
        assert_eq!(get_boolean_by_key(c, "setting").await.unwrap(), Some(false));
        assert_eq!(
            get_setting_by_key(c, "setting").await.unwrap().as_deref(),
            Some("false")
        );
        delete_setting(c, "setting").await.unwrap();
        assert_eq!(get_setting_by_key(c, "setting").await.unwrap(), None);
        delete_all(c).await.unwrap();
        assert_eq!(get_setting_by_key(c, "REMEMBER_ME_KEY").await.unwrap(), None);
    })
    .await;
}

#[tokio::test]
async fn client_settings() {
    on_all_databases(async |c| {
        use client_settings::*;
        let setting = |value: &str, allow_unauthorized| ClientSettingDto {
            value: value.into(),
            allow_unauthorized,
        };
        save_global(c, "setting1", "value1", true).await.unwrap();
        save_global(c, "setting2", "value2", false).await.unwrap();
        // the access is not changed
        save_global(c, "setting1", "updated", false).await.unwrap();
        let first = ("setting1".to_string(), setting("updated", Some(true)));
        let second = ("setting2".to_string(), setting("value2", Some(false)));
        assert_eq!(
            find_all_global(c, false).await.unwrap(),
            IndexMap::from([first.clone(), second])
        );
        assert_eq!(find_all_global(c, true).await.unwrap(), IndexMap::from([first]));
        delete_global_by_keys(c, &ids(&["setting1", "x"])).await.unwrap();
        assert_eq!(find_all_global(c, false).await.unwrap().len(), 1);

        let users = [1, 2].map(|i| KomgaUser::new(format!("user{i}@example.org"), ""));
        for u in &users {
            dao::komga_user::insert(c, u).await.unwrap();
            save_for_user(c, &u.id, "setting1", "value1").await.unwrap();
            save_for_user(c, &u.id, "setting2", &u.email).await.unwrap();
        }
        let id = users[0].id.as_str();
        save_for_user(c, id, "setting1", "updated").await.unwrap();
        let expected = [
            ("setting1".to_string(), setting("updated", None)),
            ("setting2".to_string(), setting("user1@example.org", None)),
        ];
        assert_eq!(find_all_user(c, id).await.unwrap(), IndexMap::from(expected));
        delete_by_user_id_and_keys(c, id, &ids(&["setting1"])).await.unwrap();
        assert_eq!(find_all_user(c, id).await.unwrap().len(), 1);
        delete_by_user_id(c, id).await.unwrap();
        assert!(find_all_user(c, id).await.unwrap().is_empty());
        assert_eq!(find_all_user(c, &users[1].id).await.unwrap().len(), 2);
        delete_all(c).await.unwrap();
        assert!(find_all_user(c, &users[1].id).await.unwrap().is_empty());
        assert!(find_all_global(c, false).await.unwrap().is_empty());
    })
    .await;
}

#[tokio::test]
async fn sidecars() {
    on_all_databases(async |c| {
        use sidecar::*;
        let sidecar = |url: &str, parent: &str| Sidecar {
            url: url.into(),
            parent_url: parent.into(),
            last_modified_time: date("2020-01-01T10:00:00.123"),
            kind: SidecarType::Artwork,
            source: SidecarSource::Book,
        };
        for url in ["a", "b", "c"] {
            save(c, "l1", &sidecar(url, "p")).await.unwrap();
        }
        save(c, "l2", &sidecar("c", "p2")).await.unwrap();
        assert_eq!(
            count_grouped_by_library_id(c).await.unwrap(),
            [("l1".into(), 2), ("l2".into(), 1)].into()
        );
        let all = find_all(c).await.unwrap();
        let expected = SidecarStored {
            url: "c".into(),
            parent_url: "p2".into(),
            last_modified_time: date("2020-01-01T10:00:00.123"),
            library_id: "l2".into(),
        };
        assert!(all.contains(&expected), "{all:?}");
        delete_by_library_id_and_urls(c, "l1", &ids(&["a", "c"])).await.unwrap();
        assert_eq!(
            count_grouped_by_library_id(c).await.unwrap(),
            [("l1".into(), 1), ("l2".into(), 1)].into()
        );
        delete_by_library_id(c, "l1").await.unwrap();
        assert_eq!(find_all(c).await.unwrap().len(), 1);
    })
    .await;
}

#[tokio::test]
async fn historical_events() {
    on_all_databases(async |c| {
        let (_, series, books) = setup_books::<2>(c).await;
        let events = [
            HistoricalEvent::book_file_deleted(&books[0], "reason"),
            HistoricalEvent {
                properties: IndexMap::new(),
                ..HistoricalEvent::series_folder_deleted(&series.id, &series.path(), "reason")
            },
            HistoricalEvent::book_converted(&books[1], &books[0]),
        ];
        for e in &events {
            historical_event::insert(c, e).await.unwrap();
        }
        let pageable = Pageable::paged(0, 2).sorted("type", false);
        let page = historical_event::find_all(c, &pageable).await.unwrap();
        assert_eq!((page.total, &page.pageable), (3, &pageable));
        let kinds: Vec<&str> = page.content.iter().map(|e| e.kind.as_str()).collect();
        assert_eq!(kinds, ["SeriesFolderDeleted", "BookFileDeleted"]);
        assert!(page.content[0].properties.is_empty());
        let deleted = &page.content[1];
        assert_eq!(
            (&deleted.id, &deleted.properties),
            (&events[0].id, &events[0].properties)
        );
        assert_eq!(
            (&deleted.book_id, &deleted.series_id),
            (&events[0].book_id, &events[0].series_id)
        );
        assert_close(deleted.timestamp, events[0].timestamp);

        let all = historical_event::find_all(c, &Pageable::unpaged().sorted("unknown", true))
            .await
            .unwrap();
        assert_eq!((all.content.len(), all.pageable), (3, Pageable::paged(0, 20)));
    })
    .await;
}

#[tokio::test]
async fn authentication_activity() {
    on_all_databases(async |c| {
        use authentication_activity::*;
        let user = KomgaUser::new("user@example.org", "");
        dao::komga_user::insert(c, &user).await.unwrap();
        let activity = |user_id: Option<&str>, email: Option<&str>, api_key_id: Option<&str>| AuthenticationActivity {
            user_id: user_id.map(str::to_string),
            email: email.map(str::to_string),
            api_key_id: api_key_id.map(str::to_string),
            api_key_comment: api_key_id.map(|_| "comment".into()),
            ip: Some("127.0.0.1".into()),
            user_agent: None,
            success: user_id.is_some(),
            error: user_id.is_none().then(|| "Bad credentials".into()),
            date_time: now(),
            source: Some("Password".into()),
        };
        let all = [
            activity(Some(&user.id), Some(&user.email), None),
            activity(None, Some(&user.email), None),
            activity(None, Some("other@example.org"), None),
            activity(Some(&user.id), None, Some("key")),
        ];
        for a in &all {
            insert(c, a).await.unwrap();
        }
        let page = find_all(c, &Pageable::paged(0, 3).sorted("email", true)).await.unwrap();
        assert_eq!((page.total, page.content.len()), (4, 3));
        assert_eq!(page.content[0].email, None);
        assert_eq!(page.content[1].email.as_deref(), Some("other@example.org"));
        assert_close(page.content[0].date_time, now());
        assert_eq!(
            page.content[0],
            AuthenticationActivity {
                date_time: page.content[0].date_time,
                ..all[3].clone()
            }
        );
        assert_eq!(find_all_by_user(c, &user, &Pageable::unpaged()).await.unwrap().total, 3);
        for sort in ["dateTime", "success", "ip", "error", "userId", "userAgent"] {
            let page = find_all(c, &Pageable::paged(1, 2).sorted(sort, false)).await.unwrap();
            assert_eq!(page.content.len(), 2, "{sort}");
        }

        assert!(find_most_recent_by_user(c, &user, None).await.unwrap().is_some());
        let recent = find_most_recent_by_user(c, &user, Some("key")).await.unwrap().unwrap();
        assert_eq!(recent.api_key_id.as_deref(), Some("key"));
        assert!(find_most_recent_by_user(c, &user, Some("x")).await.unwrap().is_none());

        delete_older_than(c, now() - chrono::TimeDelta::hours(1)).await.unwrap();
        assert_eq!(find_all(c, &Pageable::unpaged()).await.unwrap().total, 4);
        delete_by_user(c, &user).await.unwrap();
        assert_eq!(find_all(c, &Pageable::unpaged()).await.unwrap().total, 1);
        delete_older_than(c, now() + chrono::TimeDelta::hours(1)).await.unwrap();
        assert_eq!(find_all(c, &Pageable::unpaged()).await.unwrap().total, 0);
    })
    .await;
}

#[tokio::test]
async fn book_projections() {
    on_all_databases(async |c| {
        let (_, _, books) = setup_books::<2>(c).await;
        let size = async |c: &mut Conn| {
            let rows = c
                .fetch_all(&komga_db::sql::select_all("book_projection"))
                .await
                .unwrap();
            rows.iter()
                .map(|r| r.get::<i64>("file_size").unwrap())
                .collect::<Vec<_>>()
        };
        for (book, file_size) in [(&books[0], 1), (&books[0], 2), (&books[1], 3)] {
            let projection = BookProjection {
                book_id: book.id.clone(),
                profile: KEPUB_DEFAULT.into(),
                file_size,
                created_date: now(),
                last_modified_date: now(),
            };
            book_projection::save(c, &projection).await.unwrap();
        }
        assert_eq!(sorted(size(c).await), [1, 3]);
        book_projection::delete(c, &books[0].id).await.unwrap();
        assert_eq!(size(c).await, [3]);
        book_projection::delete_by_book_ids(c, &[books[1].id.clone()])
            .await
            .unwrap();
        assert!(size(c).await.is_empty());
    })
    .await;
}

#[tokio::test]
async fn read_list_requests() {
    on_all_databases(async |c| {
        let (_, series, books) = setup_books::<2>(c).await;
        insert_metadata(c, &books).await;
        let metadata = SeriesMetadata {
            series_id: series.id.clone(),
            ..SeriesMetadata::new("Batman")
        };
        dao::series_metadata::insert(c, &metadata).await.unwrap();
        let request = |series: &[&str], number: &str| ReadListRequestBook {
            series: series.iter().map(|s| s.to_string()).collect(),
            number: number.into(),
        };
        let requests = vec![
            request(&["other", "BATMAN"], "001"),
            request(&["other"], "1"),
            request(&["batman"], "2"),
            request(&["batman"], "3"),
        ];
        let matches = read_list_request::match_book_requests(c, requests.clone())
            .await
            .unwrap();
        assert_eq!(matches.iter().map(|m| m.request.clone()).collect::<Vec<_>>(), requests);
        let expected = |book: &Book| {
            let series = ReadListRequestBookMatchSeries {
                id: series.id.clone(),
                title: "Batman".into(),
                release_date: None,
            };
            let book = ReadListRequestBookMatchBook {
                id: book.id.clone(),
                number: book.number.to_string(),
                title: book.name.clone(),
            };
            vec![(series, vec![book])]
        };
        assert_eq!(matches[0].matches, expected(&books[0]));
        assert!(matches[1].matches.is_empty());
        assert_eq!(matches[2].matches, expected(&books[1]));
        assert!(matches[3].matches.is_empty());
        assert!(
            read_list_request::match_book_requests(c, vec![])
                .await
                .unwrap()
                .is_empty()
        );
    })
    .await;
}
