//! Ports `KoreaderSyncControllerTest.kt`, and tests the progress, which has no tests in Kotlin.
use super::fixtures::*;
use super::*;
use komga_core::model::*;
use komga_db::dao;
use serde_json::json;

const PROGRESS: &str = "/koreader/syncs/progress";

fn koreader() -> KomgaUser {
    user(&[UserRole::KoreaderSync])
}

async fn server_with_key() -> (Server, String) {
    let server = Server::new(&[]).await;
    let user = server.add_user("user@example.org", &[UserRole::KoreaderSync]).await;
    let key = server.state.user_lifecycle.create_api_key(&user, "test").await;
    (server, key.unwrap().unwrap().key)
}

#[tokio::test]
async fn when_creating_user_then_forbidden_is_thrown() {
    let (server, key) = server_with_key().await;
    let path = "/koreader/users/create";
    assert_eq!(server.send(request(Method::POST, path, &[], "")).await.status, 403);
    let answer = server
        .send(request(Method::POST, path, &[("x-auth-user", &key)], ""))
        .await;
    assert_eq!(answer.status, 403);
    assert_eq!(answer.json()["message"], "User creation is disabled");
}

#[tokio::test]
async fn authentication_needs_a_key() {
    let (server, key) = server_with_key().await;
    let path = "/koreader/users/auth";
    assert_eq!(server.get(path, &[]).await.status, 403);
    let answer = server.get(path, &[("x-auth-user", &key)]).await;
    assert_eq!(
        (answer.status.as_u16(), answer.body.as_str()),
        (200, r#"{"authorized":"OK"}"#)
    );
    for accept in ["application/json", "application/vnd.koreader.v1+json"] {
        let answer = server.get(path, &[("x-auth-user", &key), ("accept", accept)]).await;
        assert_eq!(
            (answer.status.as_u16(), answer.header("content-type")),
            (200, Some(accept))
        );
        assert_eq!(answer.json()["authorized"], "OK");
    }
    let answer = server
        .get(path, &[("x-auth-user", &key), ("accept", "text/html")])
        .await;
    assert_eq!(answer.status, 406);
}

/// A comic with the hash `comic`, an EPUB with the hash `epub`, and two books with the hash `twice`.
async fn server_with_books() -> (Server, KomgaUser) {
    let server = Server::new(&[]).await;
    server.add_library("1", "library1", "file:/library1").await;
    let (_, books) = server
        .add_series("1", "series", &["comic", "epub", "twice", "twice2"])
        .await;
    let user = server.add_user("user@example.org", &[UserRole::KoreaderSync]).await;
    let mut c = server.state.db.begin().await.unwrap();
    for mut book in books {
        book.file_hash_koreader = book.name.trim_end_matches('2').to_owned();
        dao::book::update(&mut c, &book).await.unwrap();
        let mut media = dao::media::find_by_id(&mut c, &book.id).await.unwrap();
        media.status = MediaStatus::Ready;
        media.media_type = Some("application/zip".to_owned());
        media.page_count = 4;
        if book.name == "epub" {
            let position = |(href, position): (&str, i32)| R2Locator {
                href: href.to_owned(),
                media_type: "application/xhtml+xml".to_owned(),
                locations: Some(R2Location {
                    progression: Some(0.0),
                    position: Some(position),
                    total_progression: Some((position - 1) as f32 / 4.0),
                    ..Default::default()
                }),
                ..Default::default()
            };
            let file = |name: &str| MediaFile {
                file_name: name.to_owned(),
                media_type: Some("application/xhtml+xml".to_owned()),
                sub_type: Some(MediaFileSubType::EpubPage),
                file_size: Some(1),
            };
            media.media_type = Some("application/epub+zip".to_owned());
            media.files = ["a.xhtml", "b.xhtml", "c.xhtml"].map(file).into();
            media.extension = Some(MediaExtension::Epub(Box::new(MediaExtensionEpub {
                positions: [("a.xhtml", 1), ("a.xhtml", 2), ("b.xhtml", 3), ("c.xhtml", 4)]
                    .map(position)
                    .into(),
                ..Default::default()
            })));
        }
        dao::media::update(&mut c, &media).await.unwrap();
    }
    c.commit().await.unwrap();
    (server, user)
}

fn progress(document: &str, percentage: f32, progress: &str) -> String {
    let body = json!({
        "document": document, "percentage": percentage, "progress": progress, "device": "kobo", "device_id": "D1",
    });
    body.to_string()
}

#[tokio::test]
async fn progress_is_saved_and_returned() {
    let (server, user) = server_with_books().await;
    // without progress, the error has the status 200
    let answer = server.get_as(&user, &format!("{PROGRESS}/comic")).await;
    assert_eq!(answer.status, 200);
    assert_eq!(answer.json()["message"], "No progress found for this book");

    // the percentage of the client is not used: it comes from the page, or from the resource
    for (document, sent, position, expected, percentage) in [
        ("comic", 0.25, "3", "3", 0.75),
        (
            "epub",
            0.9,
            "/body/DocFragment[2]/body/div/p[1]/text().0",
            "/body/DocFragment[2].0",
            0.5,
        ),
        ("epub", 0.1, "#_doc_fragment_2_ c37", "/body/DocFragment[3].0", 0.75),
    ] {
        let body = progress(document, sent, position);
        let answer = server.send_as(&user, Method::PUT, PROGRESS, &body).await;
        assert_eq!((answer.status.as_u16(), answer.body.as_str()), (200, ""), "{position}");
        let answer = server.get_as(&user, &format!("{PROGRESS}/{document}")).await;
        let expected = format!(
            r#"{{"document":"{document}","percentage":{percentage:?},"progress":"{expected}","device":"kobo","device_id":"D1"}}"#
        );
        assert_eq!(answer.body, expected);
    }
}

#[tokio::test]
async fn progress_without_a_locator_uses_the_page() {
    let (server, user) = server_with_books().await;
    let mut c = server.state.db.begin().await.unwrap();
    for (hash, page) in [("comic", 1), ("epub", 2)] {
        let book = dao::book::find_all_by_hash_koreader(&mut c, hash)
            .await
            .unwrap()
            .remove(0);
        let read_progress = ReadProgress::new(&book.id, &user.id, page, false);
        dao::read_progress::save(&mut c, &read_progress).await.unwrap();
    }
    c.commit().await.unwrap();
    let comic = server.get_as(&user, &format!("{PROGRESS}/comic")).await.json();
    assert_eq!((&comic["percentage"], &comic["progress"]), (&json!(0.25), &json!("1")));
    let epub = server.get_as(&user, &format!("{PROGRESS}/epub")).await.json();
    assert_eq!(epub["progress"], "/body/DocFragment[0].0");
}

#[tokio::test]
async fn progress_is_refused() {
    let (server, user) = server_with_books().await;
    for (document, status) in [("nope", 404), ("twice", 409)] {
        assert_eq!(
            server.get_as(&user, &format!("{PROGRESS}/{document}")).await.status,
            status
        );
        let body = progress(document, 0.5, "1");
        assert_eq!(server.send_as(&user, Method::PUT, PROGRESS, &body).await.status, status);
    }
    for (body, status) in [
        (progress("epub", 0.5, "x"), 400),
        (progress("comic", 0.5, "99"), 500),
        (progress("comic", 0.5, "x"), 500),
        (progress("epub", 0.5, "/body/DocFragment[9]"), 500),
        (r#"{"document":"comic"}"#.to_owned(), 400),
        (String::new(), 400),
    ] {
        let answer = server.send_as(&user, Method::PUT, PROGRESS, &body).await;
        assert_eq!(answer.status, status, "{body}");
    }
    // the role is needed, even for administrators
    assert_eq!(server.get_as(&admin(), &format!("{PROGRESS}/comic")).await.status, 403);
    assert_eq!(
        server.get_as(&koreader(), &format!("{PROGRESS}/nope")).await.status,
        404
    );
}

/// Unlike Komga: otherwise hashes of files tell which books exist, and progress can be saved for them.
#[tokio::test]
async fn hidden_books_are_like_unknown_ones() {
    let (server, user) = server_with_books().await;
    let mut c = server.state.db.read().await.unwrap();
    let series_id = dao::book::find_all_by_hash_koreader(&mut c, "comic").await.unwrap()[0]
        .series_id
        .clone();
    let series = dao::series::find_by_id_or_null(&mut c, &series_id)
        .await
        .unwrap()
        .unwrap();
    drop(c);
    server.restrict_series(&series, Some(18), &["adult"]).await;
    let with_role = |user: KomgaUser| KomgaUser {
        roles: [UserRole::KoreaderSync].into(),
        ..user
    };
    let age = Some((16, AllowExclude::Exclude));
    for hidden_from in [
        limited_to(&["other"]),
        restricted(age, &[], &[]),
        restricted(None, &[], &["adult"]),
    ] {
        let hidden_from = with_role(hidden_from);
        // also when several books have this hash
        for hash in ["comic", "twice"] {
            let hidden = server.get_as(&hidden_from, &format!("{PROGRESS}/{hash}")).await;
            let unknown = server.get_as(&hidden_from, &format!("{PROGRESS}/nope")).await;
            assert_eq!(
                (hidden.status, unknown.status),
                (StatusCode::NOT_FOUND, StatusCode::NOT_FOUND)
            );
            assert_eq!(hidden.json()["message"], unknown.json()["message"]);
            let body = progress(hash, 0.5, "1");
            let answer = server.send_as(&hidden_from, Method::PUT, PROGRESS, &body).await;
            assert_eq!(answer.status, 404);
        }
    }
    // users who can see it are not affected
    let allowed = with_role(restricted(None, &["adult"], &[]));
    for user in [&user, &allowed] {
        assert_eq!(server.get_as(user, &format!("{PROGRESS}/comic")).await.status, 200);
        assert_eq!(server.get_as(user, &format!("{PROGRESS}/twice")).await.status, 409);
    }
}

#[tokio::test]
async fn only_visible_books_with_the_same_hash_count() {
    let (server, _) = server_with_books().await;
    server.add_library("2", "library2", "file:/library2").await;
    let (_, books) = server.add_series("2", "other", &["comic"]).await;
    let mut c = server.state.db.begin().await.unwrap();
    let mut book = books[0].clone();
    book.file_hash_koreader = "comic".to_owned();
    dao::book::update(&mut c, &book).await.unwrap();
    c.commit().await.unwrap();
    let path = format!("{PROGRESS}/comic");
    assert_eq!(server.get_as(&koreader(), &path).await.status, 409);
    let only_first = KomgaUser {
        roles: [UserRole::KoreaderSync].into(),
        ..limited_to(&["1"])
    };
    assert_eq!(server.get_as(&only_first, &path).await.status, 200);
}

/// After a move, the former book stays in the trash with the same hash.
#[tokio::test]
async fn books_in_the_trash_only_count_when_there_is_no_other() {
    let (server, user) = server_with_books().await;
    let path = format!("{PROGRESS}/twice");
    let body = progress("twice", 0.5, "2");
    assert_eq!(server.get_as(&user, &path).await.status, 409);
    let mut c = server.state.db.begin().await.unwrap();
    let mut books = dao::book::find_all_by_hash_koreader(&mut c, "twice").await.unwrap();
    books[0].deleted_date = Some(local_now());
    dao::book::update(&mut c, &books[0]).await.unwrap();
    c.commit().await.unwrap();
    assert_eq!(server.send_as(&user, Method::PUT, PROGRESS, &body).await.status, 200);
    let saved = dao::read_progress::find_all(&mut server.state.db.read().await.unwrap()).await;
    let saved: Vec<_> = saved.unwrap().into_iter().map(|p| p.book_id).collect();
    assert_eq!(saved, [books[1].id.clone()]);

    // it can still be restored, with the progress
    let mut c = server.state.db.begin().await.unwrap();
    books[1].file_hash_koreader = "other".to_owned();
    dao::book::update(&mut c, &books[1]).await.unwrap();
    c.commit().await.unwrap();
    assert_eq!(server.send_as(&user, Method::PUT, PROGRESS, &body).await.status, 200);
    assert_eq!(server.get_as(&user, &path).await.json()["progress"], "2");
}
