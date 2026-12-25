//! Ports `SeriesControllerTest.kt`.
use super::book::*;
use super::*;
use komga_core::event::DomainEvent;
use komga_core::model::*;
use komga_core::task::TaskKind;
use komga_db::dao;

fn titles(answer: &Answer) -> Vec<String> {
    let json = answer.json();
    let content = json["content"].as_array().unwrap().iter();
    content
        .map(|s| s["metadata"]["title"].as_str().unwrap().to_string())
        .collect()
}

async fn metadata(server: &Server, series_id: &str) -> SeriesMetadata {
    let mut c = server.state.db.read().await.unwrap();
    dao::series_metadata::find_by_id(&mut c, series_id).await.unwrap()
}

#[tokio::test]
async fn given_series_when_searching_by_regex_then_series_are_found() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    let (alpha, _) = add_series(&server, &library, "TheAlpha", &[]).await;
    edit_series_metadata(&server, &alpha.id, |m| m.title_sort = "Alpha, The".into()).await;
    add_series(&server, &library, "TheBeta", &[]).await;
    for (query, expected) in [
        ("a$,title_sort", &["TheBeta"][..]),
        ("%5Ethe,title&sort=metadata.titleSort", &["TheAlpha", "TheBeta"]),
        ("%5Ethe,other&sort=metadata.titleSort", &["TheAlpha", "TheBeta"]),
    ] {
        let path = format!("/api/v1/series?search_regex={query}");
        let answer = server.send_as(&user(DEFAULT_ROLES), Method::GET, &path, "").await;
        assert_eq!(titles(&answer), expected, "{query}");
    }
}

#[tokio::test]
async fn series_are_sorted_by_title_sort_ignoring_case() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    for name in ["C", "b", "TheAlpha", "B", "a"] {
        let (series, _) = add_series(&server, &library, name, &[]).await;
        if name == "TheAlpha" {
            edit_series_metadata(&server, &series.id, |m| m.title_sort = "Alpha, The".into()).await;
        }
    }
    let path = "/api/v1/series?sort=metadata.titleSort,asc";
    let titles = titles(&server.send_as(&user(DEFAULT_ROLES), Method::GET, path, "").await);
    assert_eq!(titles.join(" ").to_lowercase(), "a thealpha b b c");
}

#[tokio::test]
async fn given_many_books_with_unordered_index_when_requesting_via_api_then_books_are_ordered_and_paged() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    let names: Vec<String> = (1..100).step_by(2).chain([2]).map(|n| n.to_string()).collect();
    let books: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "file:/x")).collect();
    let (series, _) = add_series(&server, &library, "series", &books).await;
    let path = format!("/api/v1/series/{}/books", series.id);
    let answer = server.send_as(&user(DEFAULT_ROLES), Method::GET, &path, "").await;
    assert_eq!(book::names(&answer)[..4], ["1", "2", "3", "5"]);
    let page = answer.json();
    assert_eq!(
        (&page["size"], &page["first"], &page["number"]),
        (&20.into(), &true.into(), &0.into())
    );
    let answer = server
        .send_as(&user(DEFAULT_ROLES), Method::GET, &format!("{path}?unpaged=true"), "")
        .await;
    assert_eq!(book::names(&answer).len(), 51);
}

#[tokio::test]
async fn given_user_with_restrictions_when_getting_series_then_only_gets_series_that_satisfy_them() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    let all = add_restricted_series(&server, &library).await;
    for (user, expected) in restrictions() {
        for (series, _) in &all {
            let allowed = expected.contains(&series.name.as_str());
            let path = format!("/api/v1/series/{}", series.id);
            let answer = server.send_as(&user, Method::GET, &path, "").await;
            assert_eq!(
                answer.status,
                if allowed { 200 } else { 403 },
                "{} {:?}",
                series.name,
                user.restrictions
            );
        }
        let answer = server
            .send_as(&user, Method::GET, "/api/v1/series?sort=metadata.titleSort", "")
            .await;
        assert_eq!(names(&answer), expected, "{:?}", user.restrictions);
    }
}

#[tokio::test]
async fn users_without_access_or_role_are_refused() {
    let server = Server::new(&[]).await;
    let (library, other) = (add_library(&server, "1").await, add_library(&server, "other").await);
    let (series, _) = add_series(&server, &library, "series", &[("1", "file:/1")]).await;
    add_series(&server, &other, "otherSeries", &[("2", "file:/2")]).await;
    let one_library = KomgaUser {
        shared_libraries_ids: [library.id.clone()].into(),
        ..no_library()
    };
    let answer = server.send_as(&one_library, Method::GET, "/api/v1/series", "").await;
    assert_eq!(names(&answer), ["series"]);

    let base = format!("/api/v1/series/{}", series.id);
    for path in ["", "/thumbnail", "/thumbnails", "/books", "/collections", "/file"] {
        let answer = server
            .send_as(&no_library(), Method::GET, &format!("{base}{path}"), "")
            .await;
        assert_eq!(answer.status, 403, "{path}");
    }
    let answer = server
        .send_as(&user(&[]), Method::GET, &format!("{base}/file"), "")
        .await;
    assert_eq!(answer.status, 403);
    // there is no poster yet
    let answer = server
        .send_as(&user(DEFAULT_ROLES), Method::GET, &format!("{base}/thumbnail"), "")
        .await;
    assert_eq!(answer.status, 404);
    for (method, path, body) in [
        (Method::POST, "/analyze", ""),
        (Method::POST, "/metadata/refresh", ""),
        (Method::PATCH, "/metadata", "{}"),
        (Method::DELETE, "/file", ""),
        (Method::PUT, "/thumbnails/1/selected", ""),
        (Method::DELETE, "/thumbnails/1", ""),
    ] {
        let answer = server
            .send_as(&user(DEFAULT_ROLES), method, &format!("{base}{path}"), body)
            .await;
        assert_eq!(answer.status, 403, "{path}");
    }
}

#[tokio::test]
async fn only_administrators_can_see_the_url_of_series() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    let (series, _) = add_series(&server, &library, "series", &[]).await;
    for (user, expected) in [(user(DEFAULT_ROLES), ""), (user(&[UserRole::Admin]), "/series")] {
        for path in ["/api/v1/series", "/api/v1/series/latest", "/api/v1/series/new"] {
            let answer = server.send_as(&user, Method::GET, path, "").await;
            assert_eq!(answer.json()["content"][0]["url"], expected, "{path}");
        }
        let path = format!("/api/v1/series/{}", series.id);
        assert_eq!(
            server.send_as(&user, Method::GET, &path, "").await.json()["url"],
            expected
        );
    }
}

#[tokio::test]
async fn updates_of_metadata_are_validated() {
    let server = Server::new(&[]).await;
    let admin = user(&[UserRole::Admin]);
    for body in [
        r#"{"title":""}"#,
        r#"{"titleSort":""}"#,
        r#"{"ageRating":-1}"#,
        r#"{"totalBookCount":0}"#,
        r#"{"language":"japanese"}"#,
    ] {
        let answer = server
            .send_as(&admin, Method::PATCH, "/api/v1/series/1/metadata", body)
            .await;
        assert_eq!(answer.status, 400, "{body}");
    }
    assert_eq!(
        server
            .send_as(&admin, Method::PATCH, "/api/v1/series/1/metadata", "{}")
            .await
            .status,
        404
    );
}

#[tokio::test]
async fn given_valid_json_when_updating_metadata_then_fields_are_updated() {
    let server = Server::new(&[]).await;
    let admin = user(&[UserRole::Admin]);
    let library = add_library(&server, "1").await;
    let (series, _) = add_series(&server, &library, "series", &[]).await;
    let mut events = server.state.events.subscribe();
    let path = format!("/api/v1/series/{}/metadata", series.id);
    let body = r#"{"title":"newTitle","titleLock":true,"titleSort":"newTitleSort","titleSortLock":true,
        "status":"HIATUS","statusLock":true,"summary":"newSummary","summaryLock":true,
        "readingDirection":"LEFT_TO_RIGHT","readingDirectionLock":true,"ageRating":12,"ageRatingLock":true,
        "publisher":"newPublisher","publisherLock":true,"language":"fra","languageLock":true,"genres":["Action"],
        "genresLock":true,"tags":["tag"],"tagsLock":true,"totalBookCount":5,"totalBookCountLock":true}"#;
    assert_eq!(server.send_as(&admin, Method::PATCH, &path, body).await.status, 204);
    let m = metadata(&server, &series.id).await;
    assert_eq!(
        (m.title.as_str(), m.title_sort.as_str(), m.status),
        ("newTitle", "newTitleSort", SeriesStatus::Hiatus)
    );
    assert_eq!(
        (m.publisher.as_str(), m.summary.as_str(), m.language.as_str()),
        ("newPublisher", "newSummary", "fr")
    );
    assert_eq!(
        (m.reading_direction, m.age_rating),
        (Some(ReadingDirection::LeftToRight), Some(12))
    );
    assert!(m.genres.iter().eq(["action"]) && m.tags.iter().eq(["tag"]) && m.total_book_count == Some(5));
    let locks = [
        m.title_lock,
        m.title_sort_lock,
        m.status_lock,
        m.reading_direction_lock,
        m.publisher_lock,
    ];
    let more = [
        m.age_rating_lock,
        m.language_lock,
        m.summary_lock,
        m.genres_lock,
        m.tags_lock,
        m.total_book_count_lock,
    ];
    assert!(locks.iter().chain(&more).all(|l| *l));
    assert!(matches!(&*events.try_recv().unwrap(), DomainEvent::SeriesUpdated(s) if s.id == series.id));

    let body = r#"{"readingDirection":null,"ageRating":null,"genres":null,"tags":null,"totalBookCount":null}"#;
    assert_eq!(server.send_as(&admin, Method::PATCH, &path, body).await.status, 204);
    let m = metadata(&server, &series.id).await;
    assert!(m.reading_direction.is_none() && m.age_rating.is_none() && m.total_book_count.is_none());
    assert!(m.genres.is_empty() && m.tags.is_empty() && m.title == "newTitle");
}

#[tokio::test]
async fn read_progress_of_a_series() {
    let server = Server::new(&[]).await;
    let reader = server.add_user("reader@example.org", DEFAULT_ROLES).await;
    let library = add_library(&server, "1").await;
    let books = [("1", "file:/1"), ("2", "file:/2"), ("3", "file:/3")];
    let (series, books) = add_series(&server, &library, "series", &books).await;
    for book in &books {
        set_ready(&server, &book.id).await;
    }
    let path = format!("/api/v1/series/{}", series.id);
    // unread, read, in progress
    let counts = async || {
        let series = server.send_as(&reader, Method::GET, &path, "").await.json();
        ["booksUnreadCount", "booksReadCount", "booksInProgressCount"].map(|name| series[name].as_i64().unwrap())
    };
    let progress = format!("{path}/read-progress");
    assert_eq!(server.send_as(&reader, Method::POST, &progress, "").await.status, 204);
    assert_eq!(counts().await, [0, 3, 0]);
    assert_eq!(server.send_as(&reader, Method::DELETE, &progress, "").await.status, 204);
    assert_eq!(counts().await, [3, 0, 0]);
    for (book, body) in books
        .iter()
        .zip([r#"{"page":5,"completed":false}"#, r#"{"completed":true}"#])
    {
        let path = format!("/api/v1/books/{}/read-progress", book.id);
        assert_eq!(server.send_as(&reader, Method::PATCH, &path, body).await.status, 204);
    }
    assert_eq!(counts().await, [1, 1, 1]);

    let mihon = format!("/api/v2/series/{}/read-progress/tachiyomi", series.id);
    let body = r#"{"lastBookNumberSortRead":1.5}"#;
    assert_eq!(server.send_as(&reader, Method::PUT, &mihon, body).await.status, 204);
    let answer = server.send_as(&reader, Method::GET, &mihon, "").await.json();
    assert_eq!(
        (&answer["booksReadCount"], &answer["lastReadContinuousNumberSort"]),
        (&2.into(), &2.0.into())
    );
}

#[tokio::test]
async fn series_are_downloaded_as_an_archive() {
    let server = Server::new(&[]).await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("アキラ.cbz");
    std::fs::write(&path, "content of the book").unwrap();
    let library = add_library(&server, "1").await;
    let url = komga_core::url::path_to_url(&path, false);
    let (series, _) = add_series(&server, &library, "アキラ", &[("1", &url), ("2", "file:/missing")]).await;
    let path = format!("/api/v1/series/{}/file", series.id);
    let answer = server.send_as(&user(DEFAULT_ROLES), Method::GET, &path, "").await;
    assert_eq!(
        (answer.status.as_u16(), answer.header("content-type")),
        (200, Some("application/zip"))
    );
    let disposition = answer.header("content-disposition").unwrap();
    assert!(disposition.contains("%E3%82%A2%E3%82%AD%E3%83%A9.zip"), "{disposition}");
    assert!(answer.body.starts_with("PK\u{3}\u{4}") && answer.body.contains("content of the book"));
    assert!(answer.header("etag").is_none());
}

#[tokio::test]
async fn given_series_that_was_just_created_when_getting_updated_series_then_series_is_omitted() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    add_series(&server, &library, "series", &[]).await;
    for (path, expected) in [("new", 1), ("updated", 0)] {
        let path = format!("/api/v1/series/{path}");
        let answer = server.send_as(&user(DEFAULT_ROLES), Method::GET, &path, "").await;
        assert_eq!(names(&answer).len(), expected, "{path}");
    }
}

#[tokio::test]
async fn administrators_can_add_tasks() {
    let server = Server::new(&[]).await;
    let admin = user(&[UserRole::Admin]);
    let library = add_library(&server, "1").await;
    let (series, books) = add_series(&server, &library, "series", &[("1", "file:/1")]).await;
    let (series_id, book_id) = (series.id.clone(), books[0].id.clone());
    for (method, path, expected) in [
        (
            Method::POST,
            format!("series/{series_id}/analyze"),
            TaskKind::AnalyzeBook {
                book_id: book_id.clone(),
            },
        ),
        (
            Method::POST,
            format!("series/{series_id}/metadata/refresh"),
            TaskKind::RefreshSeriesLocalArtwork {
                series_id: series_id.clone(),
            },
        ),
        (
            Method::POST,
            format!("books/{book_id}/metadata/refresh"),
            TaskKind::RefreshBookLocalArtwork {
                book_id: book_id.clone(),
            },
        ),
        (
            Method::DELETE,
            format!("series/{series_id}/file"),
            TaskKind::DeleteSeries { series_id },
        ),
        (
            Method::DELETE,
            format!("books/{book_id}/file"),
            TaskKind::DeleteBook { book_id },
        ),
        (
            Method::PUT,
            "books/thumbnails?for_bigger_result_only=true".to_string(),
            TaskKind::FindBookThumbnailsToRegenerate {
                for_bigger_result_only: true,
            },
        ),
    ] {
        let answer = server.send_as(&admin, method, &format!("/api/v1/{path}"), "").await;
        assert_eq!((answer.status.as_u16(), answer.body.as_str()), (202, ""), "{path}");
        assert!(tasks(&server).await.contains(&expected), "{path}");
    }
}

/// Lists use the search index, and sort by relevance unless there is another order.
#[tokio::test]
async fn full_text_search() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    for name in ["Harbor", "Pebble", "Harbor Lights"] {
        add_series(&server, &library, name, &[(name, "file:/1")]).await;
    }
    let services = &server.state.services;
    komga_service::search_index_lifecycle::rebuild_index(services, None)
        .await
        .unwrap();
    services.search_index.commit().unwrap();
    let reader = user(DEFAULT_ROLES);
    for kind in ["series", "books"] {
        let deprecated = format!("/api/v1/{kind}?search=harbor");
        let found = names(&server.send_as(&reader, Method::GET, &deprecated, "").await);
        assert_eq!(found, ["Harbor", "Harbor Lights"], "{kind}");
        let list = format!("/api/v1/{kind}/list?sort=name,desc");
        let body = r#"{"fullTextSearch":"harbor"}"#;
        let found = names(&server.send_as(&reader, Method::POST, &list, body).await);
        assert_eq!(found, ["Harbor Lights", "Harbor"], "{kind}");
    }
    let body = r#"{"fullTextSearch":"harbor"}"#;
    let path = "/api/v1/series/list/alphabetical-groups";
    let groups = server.send_as(&reader, Method::POST, path, body).await;
    assert_eq!(groups.body, r#"[{"group":"h","count":2}]"#);
}
