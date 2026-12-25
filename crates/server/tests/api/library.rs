//! Ports `LibraryControllerTest.kt`.
use super::fixtures::*;
use super::*;
use komga_core::url::path_to_url;
use komga_db::dao;
use serde_json::json;

const ROUTE: &str = "/api/v1/libraries";

async fn server() -> Server {
    let server = Server::new(&[]).await;
    server.add_library("1", "library1", "file:/library1").await;
    server
}

#[tokio::test]
async fn access_depends_on_the_user() {
    let server = server().await;
    let body = r#"{"name":"test", "root": "C:\\Temp"}"#;
    assert_eq!(server.get(ROUTE, &[]).await.status, 401);
    let headers = [("content-type", "application/json")];
    let answer = server.send(request(Method::POST, ROUTE, &headers, body)).await;
    assert_eq!(answer.status, 401);

    assert_eq!(server.get_as(&user(&[]), ROUTE).await.status, 200);
    assert_eq!(server.send_as(&user(&[]), Method::POST, ROUTE, body).await.status, 403);
    for (method, path) in [
        (Method::PATCH, "/1"),
        (Method::PUT, "/1"),
        (Method::DELETE, "/1"),
        (Method::POST, "/1/scan"),
        (Method::POST, "/1/analyze"),
        (Method::POST, "/1/metadata/refresh"),
        (Method::POST, "/1/empty-trash"),
    ] {
        let path = format!("{ROUTE}{path}");
        let answer = server.send_as(&user(&[]), method.clone(), &path, "{}").await;
        assert_eq!(answer.status, 403, "{method} {path}");
    }

    server.add_library("2", "Another", "file:/library2").await;
    let names = |answer: Answer| {
        let libraries = answer.json();
        let names = libraries.as_array().unwrap().iter().map(|l| l["name"].to_string());
        names.collect::<Vec<_>>()
    };
    let limited = limited_to(&["1", "gone"]);
    assert_eq!(names(server.get_as(&limited, ROUTE).await), ["\"library1\""]);
    assert_eq!(server.get_as(&limited, &format!("{ROUTE}/1")).await.status, 200);
    assert_eq!(server.get_as(&limited, &format!("{ROUTE}/2")).await.status, 403);
    assert_eq!(server.get_as(&limited, &format!("{ROUTE}/3")).await.status, 404);
    // sorted without the case
    assert_eq!(
        names(server.get_as(&user(&[]), ROUTE).await),
        ["\"Another\"", "\"library1\""]
    );
}

#[tokio::test]
async fn only_administrators_see_the_root() {
    let server = server().await;
    for (user, root) in [(user(&[]), ""), (admin(), "/library1")] {
        assert_eq!(server.get_as(&user, ROUTE).await.json()[0]["root"], root);
        let library = server.get_as(&user, &format!("{ROUTE}/1")).await.json();
        assert_eq!(library["root"], root);
    }
}

#[tokio::test]
async fn exclusions_are_returned_and_updated() {
    let server = server().await;
    let directory = tempfile::tempdir().unwrap();
    let mut c = server.state.db.begin().await.unwrap();
    let mut library = dao::library::find_by_id(&mut c, "1").await.unwrap();
    library.root = path_to_url(directory.path(), true);
    library.scan_directory_exclusions = vec!["test".into(), "value".into()];
    dao::library::update(&mut c, &library).await.unwrap();
    c.commit().await.unwrap();

    let path = format!("{ROUTE}/1");
    let exclusions = async || server.get_as(&admin(), &path).await.json()["scanDirectoryExclusions"].clone();
    assert_eq!(exclusions().await, json!(["test", "value"]));
    let list = server.get_as(&user(&[]), ROUTE).await.json();
    assert_eq!(list[0]["scanDirectoryExclusions"], json!(["test", "value"]));

    let body = r#"{"scanDirectoryExclusions": ["updated"]}"#;
    assert_eq!(server.send_as(&admin(), Method::PATCH, &path, body).await.status, 204);
    assert_eq!(exclusions().await, json!(["updated"]));
    assert_eq!(server.tasks().await, ["4 SCAN_LIBRARY_1_DEEP_false"]);
    // nothing else changes
    assert_eq!(server.send_as(&admin(), Method::PUT, &path, "{}").await.status, 204);
    assert_eq!(exclusions().await, json!(["updated"]));
    let body = r#"{"scanDirectoryExclusions": null}"#;
    assert_eq!(server.send_as(&admin(), Method::PUT, &path, body).await.status, 204);
    assert_eq!(exclusions().await, json!([]));
    let gone = format!("{ROUTE}/2");
    assert_eq!(server.send_as(&admin(), Method::PATCH, &gone, "{}").await.status, 404);
}

#[tokio::test]
async fn libraries_are_created_and_deleted() {
    let server = server().await;
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().to_str().unwrap();
    std::fs::create_dir(directory.path().join("child")).unwrap();
    std::fs::write(directory.path().join("file"), "").unwrap();

    let post = async |name: &str, root: &str| {
        let body = json!({"name": name, "root": root}).to_string();
        server.send_as(&admin(), Method::POST, ROUTE, &body).await
    };
    let created = post("new", root).await;
    assert_eq!(created.status, 200);
    let created = created.json();
    assert_eq!((&created["name"], &created["root"]), (&json!("new"), &json!(root)));
    let id = created["id"].as_str().unwrap();
    assert_eq!(server.tasks().await, [format!("4 SCAN_LIBRARY_{id}_DEEP_false")]);

    // all mistakes have the same status, also when there is no such directory
    let child = format!("{root}/child");
    for (name, path, message) in [
        (
            "x",
            "/nonexistent",
            "Library root folder does not exist: file:/nonexistent".to_owned(),
        ),
        (
            "x",
            &format!("{root}/file"),
            format!("Library root folder is not a folder: file:{root}/file"),
        ),
        ("library1", &child, "Library name already exists".to_owned()),
        (
            "x",
            &child,
            format!("Library path {child} is a child of existing library new: {root}"),
        ),
    ] {
        let answer = post(name, path).await;
        assert_eq!(
            (answer.status.as_u16(), &answer.json()["message"]),
            (400, &json!(message))
        );
        let body = json!({"name": name, "root": path}).to_string();
        let answer = server
            .send_as(&admin(), Method::PATCH, &format!("{ROUTE}/1"), &body)
            .await;
        assert_eq!(answer.status, 400, "{message}");
    }

    let path = format!("{ROUTE}/{id}");
    assert_eq!(server.send_as(&admin(), Method::DELETE, &path, "").await.status, 204);
    assert_eq!(server.send_as(&admin(), Method::DELETE, &path, "").await.status, 404);
}

#[tokio::test]
async fn tasks_of_a_library() {
    let server = server().await;
    let (series, books) = server.add_series("1", "series", &["book"]).await;
    let (series, book) = (&series.id, &books[0].id);
    let post = async |path: &str| {
        let path = format!("{ROUTE}{path}");
        server.send_as(&admin(), Method::POST, &path, "").await.status.as_u16()
    };
    let clear = async || server.send_as(&admin(), Method::DELETE, "/api/v1/tasks", "").await;
    for (path, tasks) in [
        ("scan", vec!["8 SCAN_LIBRARY_1_DEEP_false".to_owned()]),
        ("scan?deep=true", vec!["8 SCAN_LIBRARY_1_DEEP_true".to_owned()]),
        ("analyze", vec![format!("6 ANALYZE_BOOK_{book}")]),
        (
            "metadata/refresh",
            vec![
                format!("6 REFRESH_BOOK_LOCAL_ARTWORK_{book}"),
                format!("6 REFRESH_BOOK_METADATA_{book}"),
                format!("6 REFRESH_SERIES_LOCAL_ARTWORK_{series}"),
            ],
        ),
        ("empty-trash", vec!["6 EMPTY_TRASH_1".to_owned()]),
    ] {
        assert_eq!(post(&format!("/1/{path}")).await, 202);
        assert_eq!(server.tasks().await, tasks, "{path}");
        assert_eq!(clear().await.body, tasks.len().to_string());
    }
    assert_eq!(clear().await.body, "0");
    let answer = server.send_as(&user(&[]), Method::DELETE, "/api/v1/tasks", "").await;
    assert_eq!(answer.status, 403);
    assert_eq!(post("/1/scan?deep=x").await, 400);
    // the original only looks for the library in some of them
    for (path, status) in [
        ("scan", 404),
        ("empty-trash", 404),
        ("analyze", 202),
        ("metadata/refresh", 202),
    ] {
        assert_eq!(post(&format!("/2/{path}")).await, status, "{path}");
    }
    assert!(server.tasks().await.is_empty());
}
