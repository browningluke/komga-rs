//! Ports `ReadListControllerTest.kt`.
use super::fixtures::*;
use super::*;
use komga_core::model::{AllowExclude, Book, ReadList};
use komga_core::url::path_to_url;
use komga_db::dao;
use komga_media::zip_file::{MAX_FILE_SIZE, ZipFile, get_zip_entry_bytes};
use komga_service::read_list_lifecycle::add_read_list;
use serde_json::json;

const ROUTE: &str = "/api/v1/readlists";

async fn add(server: &Server, name: &str, ordered: bool, book_ids: Vec<String>) -> String {
    let read_list = ReadList {
        ordered,
        book_ids: (0..).zip(book_ids).collect(),
        ..ReadList::new(name)
    };
    add_read_list(&server.state.services, &read_list).await.unwrap().id
}

/// Two libraries with 5 books each, and the ids of the read lists `Lib1`, `Lib2`, and `Lib1+2`.
async fn setup() -> (Server, [String; 3], Vec<String>) {
    let server = Server::new(&[]).await;
    let mut ids = vec![];
    for (library, books) in [
        ("1", ["Book_1", "Book_2", "Book_3", "Book_4", "Book_5"]),
        ("2", ["Book_6", "Book_7", "Book_8", "Book_9", "Book_10"]),
    ] {
        server.add_library(library, library, &format!("file:/{library}")).await;
        let (_, books) = server.add_series(library, library, &books).await;
        ids.extend(books.into_iter().map(|b| b.id));
    }
    let read_lists = [
        add(&server, "Lib1", true, ids[..5].to_vec()).await,
        add(&server, "Lib2", true, ids[5..].to_vec()).await,
        add(&server, "Lib1+2", true, ids.clone()).await,
    ];
    (server, read_lists, ids)
}

fn named(names: &[(&str, bool)]) -> Vec<(String, bool)> {
    names
        .iter()
        .map(|(name, filtered)| (name.to_string(), *filtered))
        .collect()
}

/// The previous and the next book of each one of `books`, which are in the expected order.
async fn check_siblings(server: &Server, user: &KomgaUser, read_list: &str, books: &[&String]) {
    for (i, book) in books.iter().enumerate() {
        let previous = i.checked_sub(1).and_then(|i| books.get(i));
        for (name, expected) in [("previous", previous), ("next", books.get(i + 1))] {
            let path = format!("{ROUTE}/{read_list}/books/{book}/{name}");
            let answer = server.get_as(user, &path).await;
            match expected {
                Some(id) => assert_eq!(answer.json()["id"], **id, "{i} {name}"),
                None => assert_eq!(answer.status, 404, "{i} {name}"),
            }
        }
    }
}

#[tokio::test]
async fn users_only_see_their_libraries() {
    let (server, [_, lib2, both], books) = setup().await;
    let all = server.get_as(&user(&[]), ROUTE).await.json();
    let expected = named(&[("Lib1", false), ("Lib1+2", false), ("Lib2", false)]);
    assert_eq!((filtered(&all), &all["totalElements"]), (expected, &json!(3)));
    let some = server.get_as(&limited_to(&["1"]), ROUTE).await.json();
    let expected = named(&[("Lib1", false), ("Lib1+2", true)]);
    assert_eq!((filtered(&some), &some["totalElements"]), (expected, &json!(2)));

    let path = format!("{ROUTE}/{both}");
    for (user, count) in [(user(&[]), 10), (limited_to(&["1"]), 5)] {
        let read_list = server.get_as(&user, &path).await.json();
        assert_eq!(read_list["bookIds"], json!(books[..count]));
        assert_eq!(read_list["filtered"], count == 5);
        let page = server.get_as(&user, &format!("{path}/books")).await.json();
        assert_eq!(ids(&page), books[..count]);
        let visible: Vec<&String> = books[..count].iter().collect();
        check_siblings(&server, &user, &both, &visible).await;
    }
    for path in [
        "",
        "/books",
        "/thumbnail",
        "/thumbnails",
        "/file",
        "/read-progress/tachiyomi",
    ] {
        let path = format!("{ROUTE}/{lib2}{path}");
        let limited = KomgaUser {
            roles: [UserRole::FileDownload].into(),
            ..limited_to(&["1"])
        };
        assert_eq!(server.get_as(&limited, &path).await.status, 404, "{path}");
    }
    let url = |page: Value| page["content"][0]["url"].as_str().unwrap().to_owned();
    let path = format!("{path}/books?size=1");
    assert_eq!(url(server.get_as(&user(&[]), &path).await.json()), "Book_1.cbz");
    assert_eq!(url(server.get_as(&admin(), &path).await.json()), "/1/Book_1.cbz");
}

#[tokio::test]
async fn read_lists_are_searched() {
    let (server, _, _) = setup().await;
    server.rebuild_index().await;
    let page = server.get_as(&user(&[]), &format!("{ROUTE}?search=lib2")).await.json();
    assert_eq!(filtered(&page), named(&[("Lib2", false)]));
    let page = server
        .get_as(&user(&[]), &format!("{ROUTE}?search=nothing"))
        .await
        .json();
    assert_eq!(page["totalElements"], 0);
}

/// A user, books of series with an age rating and labels, which of these are in the read lists, and the order in which
/// the user sees the second one.
type Case<'a> = (
    KomgaUser,
    &'a [(Option<i32>, &'a [&'a str])],
    [&'a [usize]; 3],
    &'a [usize],
);

#[tokio::test]
async fn users_only_see_the_allowed_content() {
    use AllowExclude::*;
    let kids: &[&str] = &["kids"];
    let (cute, adult, teen): (&[&str], &[&str], &[&str]) = (&["cute", "other"], &["adult"], &["teen"]);
    let cases: [Case; 5] = [
        (
            restricted(Some((10, AllowOnly)), &[], &[]),
            &[(Some(10), &[]), (None, &[])],
            [&[0], &[0, 1], &[1]],
            &[0],
        ),
        (
            restricted(Some((16, Exclude)), &[], &[]),
            &[(Some(10), &[]), (None, &[]), (Some(16), &[]), (Some(18), &[])],
            [&[0, 1], &[0, 1, 2, 3], &[2, 3]],
            &[0, 1],
        ),
        (
            restricted(None, &[], &["kids", "cute"]),
            &[(None, adult), (None, &[]), (None, kids), (None, cute)],
            [&[0, 1], &[2, 1, 0, 3], &[2, 3]],
            &[1, 0],
        ),
        (
            restricted(Some((10, AllowOnly)), &["kids"], &["adult", "teen"]),
            &[(None, kids), (Some(5), cute), (None, adult), (None, &[])],
            [&[0, 1], &[0, 3, 2, 1], &[2, 3]],
            &[0, 1],
        ),
        (
            restricted(Some((16, Exclude)), &["teen"], &[]),
            &[(None, teen), (Some(16), teen)],
            [&[0], &[1, 0], &[1]],
            &[0],
        ),
    ];
    for (i, (user, contents, read_lists, visible)) in cases.into_iter().enumerate() {
        // sorted by release date when it's not ordered, and the order is the same
        for ordered in [true, false] {
            let server = Server::new(&[]).await;
            server.add_library("1", "library", "file:/library").await;
            let mut books: Vec<Book> = vec![];
            for (i, (age_rating, labels)) in contents.iter().enumerate() {
                let (series, added) = server.add_series("1", &format!("series_{i}"), &["1"]).await;
                server.restrict_series(&series, *age_rating, labels).await;
                books.extend(added);
            }
            for (year, i) in (2000..).zip(read_lists[1]) {
                server.set_release_date(&books[*i], &format!("{year}-01-01")).await;
            }
            let mut read_list_ids = vec![];
            for (name, content) in ["Allowed", "Filtered", "Denied"].iter().zip(read_lists) {
                let ids = content.iter().map(|i| books[*i].id.clone()).collect();
                read_list_ids.push(add(&server, name, ordered, ids).await);
            }
            let page = server.get_as(&user, ROUTE).await.json();
            assert_eq!(filtered(&page), named(&[("Allowed", false), ("Filtered", true)]), "{i}");
            assert_eq!(page["totalElements"], 2);
            for (id, is_filtered) in read_list_ids.iter().zip([false, true]) {
                let read_list = server.get_as(&user, &format!("{ROUTE}/{id}")).await.json();
                assert_eq!(read_list["bookIds"].as_array().unwrap().len(), visible.len(), "{i}");
                assert_eq!(read_list["filtered"], is_filtered, "{i}");
            }
            let path = format!("{ROUTE}/{}", read_list_ids[2]);
            assert_eq!(server.get_as(&user, &path).await.status, 404, "{i}");

            let visible: Vec<&String> = visible.iter().map(|i| &books[*i].id).collect();
            let path = format!("{ROUTE}/{}/books", read_list_ids[1]);
            assert_eq!(ids(&server.get_as(&user, &path).await.json()), visible, "{i}");
            check_siblings(&server, &user, &read_list_ids[1], &visible).await;
        }
    }
}

#[tokio::test]
async fn unordered_read_lists_are_sorted_by_release_date() {
    let server = Server::new(&[]).await;
    server.add_library("1", "library", "file:/library").await;
    let names = ["Book_1", "Book_2", "Book_3", "Book_4", "Book_5"];
    let (_, books) = server.add_series("1", "Series", &names).await;
    for (book, date) in books.iter().zip(["2020-01-01", "2020-01-01", "2021-01-01"]) {
        server.set_release_date(book, date).await;
    }
    for (content, expected) in [
        (&[2, 1][..], &[1, 2][..]),
        (&[3, 4], &[3, 4]),
        // those without a date are first
        (&[0, 1, 2, 3, 4], &[3, 4, 0, 1, 2]),
    ] {
        let content = content.iter().map(|i: &usize| books[*i].id.clone()).collect();
        let id = add(&server, &format!("{expected:?}"), false, content).await;
        let expected: Vec<&String> = expected.iter().map(|i: &usize| &books[*i].id).collect();
        let page = server.get_as(&user(&[]), &format!("{ROUTE}/{id}/books")).await.json();
        assert_eq!(ids(&page), expected);
        check_siblings(&server, &user(&[]), &id, &expected).await;
    }
}

#[tokio::test]
async fn only_administrators_change_read_lists() {
    let server = Server::new(&[]).await;
    let body = r#"{"name":"readlist","bookIds":["3"]}"#;
    for (method, path) in [
        (Method::POST, ""),
        (Method::PATCH, "/5"),
        (Method::DELETE, "/5"),
        (Method::PUT, "/5/thumbnails/1/selected"),
        (Method::DELETE, "/5/thumbnails/1"),
    ] {
        let path = format!("{ROUTE}{path}");
        assert_eq!(
            server.send_as(&user(&[]), method, &path, body).await.status,
            403,
            "{path}"
        );
    }
    for path in ["5/thumbnails", "match/comicrack"] {
        let path = format!("{ROUTE}/{path}");
        assert_eq!(server.upload_as(&user(&[]), &path, b"").await.status, 403);
    }
    let streaming_only = user(&[UserRole::PageStreaming]);
    assert_eq!(
        server.get_as(&streaming_only, &format!("{ROUTE}/5/file")).await.status,
        403
    );
}

#[tokio::test]
async fn read_lists_are_created_updated_and_deleted() {
    let (server, [lib1, lib2, both], books) = setup().await;
    let id = &books[0];
    let post = async |body: Value| server.send_as(&admin(), Method::POST, ROUTE, &body.to_string()).await;
    let created = post(json!({"name": "readlist", "summary": "summary", "bookIds": [id]})).await;
    assert_eq!(created.status, 200);
    let created = created.json();
    assert_eq!(
        (&created["name"], &created["summary"]),
        (&json!("readlist"), &json!("summary"))
    );
    assert_eq!((&created["bookIds"], &created["ordered"]), (&json!([id]), &json!(true)));
    let duplicate = post(json!({"name": "Lib1", "bookIds": [id]})).await;
    assert_eq!(duplicate.status, 400);
    assert_eq!(duplicate.json()["message"], "Read list name already exists");
    assert_eq!(post(json!({"name": "other", "bookIds": [id, id]})).await.status, 400);

    let patch = async |read_list: &str, body: Value| {
        let path = format!("{ROUTE}/{read_list}");
        let answer = server.send_as(&admin(), Method::PATCH, &path, &body.to_string()).await;
        (answer.status.as_u16(), server.get_as(&admin(), &path).await.json())
    };
    let values = |r: &Value| {
        (
            r["name"].clone(),
            r["summary"].clone(),
            r["bookIds"].as_array().unwrap().len(),
        )
    };
    let all = json!({"name": "updated", "summary": "updatedSummary", "bookIds": [id]});
    // the last ones only have some of the fields
    for (read_list, body, expected) in [
        (&lib1, all, (json!("updated"), json!("updatedSummary"), 1)),
        (&lib2, json!({"name": "newName"}), (json!("newName"), json!(""), 5)),
        (&lib2, json!({"summary": "new"}), (json!("newName"), json!("new"), 5)),
        (&both, json!({"bookIds": [id]}), (json!("Lib1+2"), json!(""), 1)),
    ] {
        let (status, updated) = patch(read_list, body).await;
        assert_eq!((status, values(&updated)), (204, expected));
        assert_eq!(updated["filtered"], false);
    }
    assert_eq!(patch(&lib1, json!({"name": "newname"})).await.0, 400);
    assert_eq!(patch(&lib1, json!({"bookIds": [id, id]})).await.0, 400);

    let path = format!("{ROUTE}/{lib1}");
    assert_eq!(server.send_as(&admin(), Method::DELETE, &path, "").await.status, 204);
    assert_eq!(server.get_as(&admin(), &path).await.status, 404);
}

#[tokio::test]
async fn posters() {
    let (server, [lib1, lib2, _], _) = setup().await;
    let posters = format!("{ROUTE}/{lib1}/thumbnails");
    assert_eq!(server.upload_as(&admin(), &posters, b"text").await.status, 415);
    let poster = server.upload_as(&admin(), &posters, &png()).await.json();
    assert_eq!(
        (&poster["readListId"], &poster["selected"]),
        (&json!(lib1), &json!(true))
    );
    let id = poster["id"].as_str().unwrap();
    assert_eq!(server.get_as(&user(&[]), &posters).await.json(), json!([poster]));
    let path = format!("{posters}/{id}");
    assert_eq!(server.get_as(&user(&[]), &path).await.status, 200);
    let of_other = format!("{ROUTE}/{lib2}/thumbnails/{id}");
    assert_eq!(server.get_as(&user(&[]), &of_other).await.status, 400);
    let answer = server
        .send_as(&admin(), Method::PUT, &format!("{path}/selected"), "")
        .await;
    assert_eq!(answer.status, 202);
    assert_eq!(server.send_as(&admin(), Method::DELETE, &path, "").await.status, 202);
    assert_eq!(server.send_as(&admin(), Method::DELETE, &path, "").await.status, 404);
    let mosaic = server.get_as(&user(&[]), &format!("{ROUTE}/{lib1}/thumbnail")).await;
    assert_eq!(
        (mosaic.status.as_u16(), mosaic.header("content-type")),
        (200, Some("image/jpeg"))
    );
}

#[tokio::test]
async fn read_progress_for_mihon() {
    let (server, [_, _, both], _) = setup().await;
    let user = server.add_user("reader@example.org", &[]).await;
    let path = format!("{ROUTE}/{both}/read-progress/tachiyomi");
    let mut events = server.state.events.subscribe();
    let put = async |last: i32| {
        let body = json!({"lastBookRead": last}).to_string();
        server.send_as(&user, Method::PUT, &path, &body).await.status.as_u16()
    };
    assert_eq!(put(-1).await, 400);
    // the number of books, how many are read, and how many books had to be changed
    for (last, read, changed) in [(0, 0, 0), (3, 3, 3), (4, 4, 1), (2, 4, 0), (99, 10, 6)] {
        assert_eq!(put(last).await, 204);
        let progress = server.get_as(&user, &path).await.json();
        let expected = json!({"booksCount": 10, "booksReadCount": read, "booksUnreadCount": 10 - read,
                              "booksInProgressCount": 0, "lastReadContinuousIndex": read});
        assert_eq!(progress, expected);
        assert_eq!(std::iter::from_fn(|| events.try_recv().ok()).count(), changed);
    }
}

#[tokio::test]
async fn read_lists_are_downloaded() {
    let server = Server::new(&[]).await;
    let directory = tempfile::tempdir().unwrap();
    let name = "\u{30a2}\u{30ad}\u{30e9}";
    server.add_library("1", "library", "file:/library").await;
    let (_, books) = server
        .add_series("1", "series", &[name, "missing", "large", "empty"])
        .await;
    let content: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let mut c = server.state.db.begin().await.unwrap();
    for (i, content) in [(0, &b"content"[..]), (2, &content), (3, b"")] {
        let path = directory.path().join(format!("{}.cbz", books[i].name));
        std::fs::write(&path, content).unwrap();
        let book = Book {
            url: path_to_url(&path, false),
            ..books[i].clone()
        };
        komga_db::dao::book::update(&mut c, &book).await.unwrap();
    }
    c.commit().await.unwrap();
    let ids = books.iter().map(|b| b.id.clone()).collect();
    let id = add(&server, name, true, ids).await;

    let mut download = request(Method::GET, &format!("{ROUTE}/{id}/file"), &[], "");
    let user = KomgaUser::new("user@example.org", "");
    download.extensions_mut().insert(KomgaPrincipal::new(user));
    let response = komga_server::app(server.state.clone()).oneshot(download).await.unwrap();
    assert_eq!(response.status(), 200);
    let disposition = response.headers()["content-disposition"].to_str().unwrap();
    assert!(
        disposition.ends_with("; filename*=UTF-8''%E3%82%A2%E3%82%AD%E3%83%A9.zip"),
        "{disposition}"
    );
    assert_eq!(response.headers()["content-type"], "application/zip");
    let archive = directory.path().join("archive.zip");
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    std::fs::write(&archive, bytes).unwrap();
    let names: Vec<String> = ZipFile::open(&archive)
        .unwrap()
        .entries
        .into_iter()
        .map(|e| e.name)
        .collect();
    // missing files are left out
    let expected = [
        format!("1 - {name}.cbz"),
        "3 - large.cbz".to_owned(),
        "4 - empty.cbz".to_owned(),
    ];
    assert_eq!(names, expected);
    assert_eq!(
        get_zip_entry_bytes(&archive, &names[0], MAX_FILE_SIZE).unwrap(),
        b"content"
    );
    assert_eq!(
        get_zip_entry_bytes(&archive, &names[1], MAX_FILE_SIZE).unwrap(),
        content
    );
}

#[tokio::test]
async fn comic_rack_lists_are_matched() {
    let (server, _, books) = setup().await;
    let path = format!("{ROUTE}/match/comicrack");
    let answer = server.upload_as(&admin(), &path, b"garbled").await;
    assert_eq!(
        (answer.status.as_u16(), &answer.json()["message"]),
        (400, &json!("ERR_1015"))
    );
    let cbl = r#"<?xml version="1.0"?>
        <ReadingList><Name>lib1</Name><Books>
        <Book Series="1" Number="0" Volume="" Year=""/><Book Series="nope" Number="1"/>
        </Books></ReadingList>"#;
    let answer = server.upload_as(&admin(), &path, cbl.as_bytes()).await;
    assert_eq!(answer.status, 200, "{}", answer.body);
    let matched = answer.json();
    assert_eq!(
        matched["readListMatch"],
        json!({"name": "lib1", "errorCode": "ERR_1009"})
    );
    let requests = matched["requests"].as_array().unwrap();
    assert_eq!(requests.len(), 2);
    let ids = requests[0]["matches"][0]["books"].as_array().unwrap().iter();
    let ids: Vec<_> = ids.map(|b| b["bookId"].as_str().unwrap()).collect();
    assert!(!ids.is_empty() && ids.iter().all(|id| books[..5].iter().any(|b| b == id)));
    assert_eq!(requests[1]["matches"], json!([]));
}

/// Unlike Komga, which removes what this administrator can't see.
#[tokio::test]
async fn hidden_books_stay_in_read_lists_when_other_values_change() {
    let (server, read_lists, ids) = setup().await;
    let series = dao::series::find_all(&mut server.state.db.read().await.unwrap()).await;
    for hidden in series.unwrap().iter().filter(|s| s.library_id == "2") {
        server.restrict_series(hidden, Some(18), &[]).await;
    }
    let user = KomgaUser {
        roles: [UserRole::Admin].into(),
        ..restricted(Some((16, AllowExclude::Exclude)), &[], &[])
    };
    let path = format!("{ROUTE}/{}", read_lists[2]);
    let book_ids = async |user: &KomgaUser| server.get_as(user, &path).await.json()["bookIds"].clone();
    assert_eq!(book_ids(&user).await, json!(ids[..5]));
    let answer = server.send_as(&user, Method::PATCH, &path, r#"{"name":"new"}"#).await;
    assert_eq!(answer.status, 204);
    assert_eq!(book_ids(&admin()).await, json!(ids));
    assert_eq!(server.get_as(&admin(), &path).await.json()["name"], "new");
}
