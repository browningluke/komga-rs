//! `PageHashController.kt`, which has no tests in Kotlin.
use super::*;
use komga_core::model::{Book, BookPage, Library, Media, MediaStatus, Series};
use komga_core::task::TaskKind;
use komga_db::dao;
use komga_service::series_lifecycle::{add_books, create_series};

const PATH: &str = "/api/v1/page-hashes";

/// Two books with the same page at two positions. Returns their ids.
async fn insert_duplicates(server: &Server) -> Vec<String> {
    let services = &server.state.services;
    let library = Library::new("library", "file:/library/");
    let mut c = services.begin().await.unwrap();
    dao::library::insert(&mut c, &library).await.unwrap();
    c.commit().await.unwrap();
    let date = "2020-01-31T10:00:00".parse().unwrap();
    let mut series = Series::new("series", "file:/library/series/", date);
    series.library_id = library.id.clone();
    let series = create_series(services, &series).await.unwrap();
    let book = |name: &str| Book {
        library_id: library.id.clone(),
        ..Book::new(name, format!("file:/library/series/{name}.cbz"), date)
    };
    let books = [book("1"), book("2")];
    add_books(services, &series, books.to_vec()).await.unwrap();
    let mut c = services.begin().await.unwrap();
    for book in &books {
        let page = |name: &str, hash: &str| BookPage {
            file_name: name.to_owned(),
            media_type: "image/jpeg".to_owned(),
            dimension: None,
            file_hash: hash.to_owned(),
            file_size: Some(12),
        };
        let media = Media {
            book_id: book.id.clone(),
            status: MediaStatus::Ready,
            media_type: Some("application/zip".to_owned()),
            pages: vec![page("a", "same"), page("b", &book.id), page("c", "same")],
            page_count: 3,
            ..Default::default()
        };
        dao::media::update(&mut c, &media).await.unwrap();
    }
    c.commit().await.unwrap();
    books.map(|b| b.id).to_vec()
}

#[tokio::test]
async fn only_for_admins() {
    let server = Server::new(&[]).await;
    let body = r#"{"hash":"x","action":"IGNORE"}"#;
    let found = r#"{"bookId":"b","url":"","pageNumber":1,"fileName":"a","fileSize":1,"mediaType":"image/jpeg"}"#;
    for (method, path, body) in [
        (Method::GET, "", ""),
        (Method::PUT, "", body),
        (Method::GET, "/unknown", ""),
        (Method::GET, "/x", ""),
        (Method::GET, "/x/thumbnail", ""),
        (Method::GET, "/unknown/x/thumbnail", ""),
        (Method::POST, "/x/delete-all", ""),
        (Method::POST, "/x/delete-match", found),
    ] {
        let answer = server.send_as(&user(&[]), method, &format!("{PATH}{path}"), body).await;
        assert_eq!(answer.status, 403, "{path}");
    }
}

#[tokio::test]
async fn duplicates_are_listed_marked_and_deleted() {
    let server = Server::new(&[]).await;
    let ids = insert_duplicates(&server).await;
    let admin = user(&[UserRole::Admin]);
    let send = async |method, path: &str, body: &str| {
        let path = format!("{PATH}{path}");
        server.send_as(&admin, method, &path, body).await
    };
    let get = async |path: &str| send(Method::GET, path, "").await.json();
    let unknown = get("/unknown").await;
    assert_eq!(unknown["totalElements"], 1);
    assert_eq!(
        unknown["content"][0],
        serde_json::json!({"hash": "same", "size": 12, "matchCount": 4})
    );
    let matches = get("/same?sort=pageNumber,desc&sort=url").await;
    assert_eq!(matches["totalElements"], 4);
    let first = &matches["content"][0];
    assert_eq!(
        (&first["pageNumber"], &first["url"]),
        (&3.into(), &"/library/series/1.cbz".into())
    );

    let mark = |action: &str| format!(r#"{{"hash":"same","size":12,"action":"{action}"}}"#);
    // the file of the page doesn't exist
    assert_eq!(send(Method::PUT, "", &mark("IGNORE")).await.status, 404);
    let mut c = server.state.db.begin().await.unwrap();
    let now = komga_core::model::now();
    let known = komga_core::model::PageHashKnown {
        hash: "same".to_owned(),
        size: Some(12),
        action: komga_core::model::PageHashAction::Ignore,
        delete_count: 0,
        match_count: 0,
        created_date: now,
        last_modified_date: now,
    };
    dao::page_hash::insert(&mut c, &known, Some(vec![1, 2, 3]))
        .await
        .unwrap();
    c.commit().await.unwrap();
    assert_eq!(send(Method::PUT, "", &mark("DELETE_MANUAL")).await.status, 202);
    for wrong in [mark("nope"), r#"{"hash":" ","action":"IGNORE"}"#.to_owned()] {
        assert_eq!(send(Method::PUT, "", &wrong).await.status, 400);
    }
    assert_eq!(get("/unknown").await["totalElements"], 0);
    assert_eq!(get("?action=IGNORE").await["totalElements"], 0);
    let known = get("?action=IGNORE&action=DELETE_MANUAL").await;
    assert_eq!(
        (&known["content"][0]["hash"], &known["content"][0]["matchCount"]),
        (&"same".into(), &4.into())
    );
    let wrong = send(Method::GET, "?action=nope", "").await;
    assert_eq!(wrong.status, 400);
    assert!(wrong.body.contains("model.PageHashKnown$Action]"), "{}", wrong.body);
    // the size is only used when there is a page
    for hash in ["same", "nope"] {
        let path = format!("/unknown/{hash}/thumbnail?resize=0");
        assert_eq!(send(Method::GET, &path, "").await.status, 404);
    }
    let thumbnail = send(Method::GET, "/same/thumbnail", "").await;
    assert_eq!(
        (thumbnail.header("content-type"), thumbnail.body.len()),
        (Some("image/jpeg"), 3)
    );
    assert_eq!(send(Method::GET, "/nope/thumbnail", "").await.status, 404);
    assert_eq!(send(Method::GET, "/unknown/nope/thumbnail", "").await.status, 404);

    let removals = async || {
        let mut c = server.state.services.databases.tasks.write().await.unwrap();
        let tasks = dao::tasks::find_all(&mut c).await.unwrap();
        dao::tasks::delete_all(&mut c).await.unwrap();
        let removal = |kind: TaskKind| match kind {
            TaskKind::RemoveHashedPages { book_id, pages } => {
                let page = |p: &komga_core::model::BookPageNumbered| (p.page_number, p.page.file_name.clone());
                assert!(
                    pages
                        .iter()
                        .all(|p| p.page.file_hash == "same" && p.page.media_type == "image/jpeg")
                );
                Some((book_id, pages.iter().map(page).collect::<Vec<_>>()))
            }
            _ => None,
        };
        let mut removals: Vec<_> = tasks.into_iter().filter_map(|t| removal(t.kind)).collect();
        removals.sort();
        removals
    };
    removals().await;
    assert_eq!(send(Method::POST, "/same/delete-all", "").await.status, 202);
    let both = vec![(1, "a".to_owned()), (3, "c".to_owned())];
    let mut expected: Vec<_> = ids.iter().map(|id| (id.clone(), both.clone())).collect();
    expected.sort();
    assert_eq!(removals().await, expected);
    assert_eq!(send(Method::POST, "/nope/delete-all", "").await.status, 202);
    assert!(removals().await.is_empty());
    assert_eq!(
        send(Method::POST, "/same/delete-match", &first.to_string())
            .await
            .status,
        202
    );
    let id = first["bookId"].as_str().unwrap().to_owned();
    assert_eq!(removals().await, [(id, vec![(3, "c".to_owned())])]);
}
