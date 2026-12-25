//! `TransientBooksController.kt` and the import of books, which have no tests in Kotlin.
use super::*;
use komga_core::task::{HIGHEST_PRIORITY, TaskKind};
use komga_db::dao::tasks;
use std::fs;

const PATH: &str = "/api/v1/transient-books";

fn fixture(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

#[tokio::test]
async fn only_admins_can_read_files_outside_of_libraries() {
    let server = Server::new(&[]).await;
    let directory = tempfile::Builder::new().prefix("incoming").tempdir().unwrap();
    fs::copy(fixture("archives/zip.zip"), directory.path().join("a.cbz")).unwrap();
    let scan = serde_json::json!({ "path": directory.path() }).to_string();
    let admin = user(&[UserRole::Admin]);
    let books = server.send_as(&admin, Method::POST, PATH, &scan).await.json();
    let id = books[0]["id"].as_str().unwrap();
    let analyze = format!("{PATH}/{id}/analyze");
    let page = format!("{PATH}/{id}/pages/1");
    let import = "/api/v1/books/import";
    let batch = r#"{"copyMode":"COPY","books":[{"sourceFile":"/a.cbz","seriesId":"s"}]}"#;

    // with all other roles
    let roles: Vec<UserRole> = UserRole::ALL
        .iter()
        .copied()
        .filter(|r| *r != UserRole::Admin)
        .collect();
    let other = user(&roles);
    let requests = [
        (Method::POST, PATH, scan.as_str()),
        (Method::POST, analyze.as_str(), ""),
        (Method::GET, page.as_str(), ""),
        (Method::POST, import, batch),
    ];
    for (method, path, body) in requests {
        let answer = server.send(request(method.clone(), path, &[], body)).await;
        assert_eq!(answer.status, 401, "{path}");
        let answer = server.send_as(&other, method.clone(), path, body).await;
        assert_eq!(answer.status, 403, "{path}");
        assert!(!answer.body.contains("a.cbz"));
        assert!(
            server.send_as(&admin, method, path, body).await.status.is_success(),
            "{path}"
        );
    }
}

#[tokio::test]
async fn books_are_scanned_and_analyzed() {
    let server = Server::new(&[]).await;
    let admin = user(&[UserRole::Admin]);
    let directory = tempfile::Builder::new().prefix("incoming").tempdir().unwrap();
    for name in ["b/2.cbz", "b 1/1.cbz", "a.cbz"] {
        let path = directory.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::copy(fixture("archives/zip.zip"), path).unwrap();
    }
    fs::write(directory.path().join("c.cbz"), "bad").unwrap();
    let scan = |path: &Path| serde_json::json!({ "path": path }).to_string();
    let answer = server
        .send_as(&admin, Method::POST, PATH, &scan(directory.path()))
        .await;
    let books = answer.json();
    let books = books.as_array().unwrap();
    let names: Vec<_> = books.iter().map(|b| b["name"].as_str().unwrap()).collect();
    // a space comes before a slash
    assert_eq!(names, ["a", "1", "2", "c"]);
    assert_eq!(
        (&books[0]["status"], &books[0]["mediaType"]),
        (&"UNKNOWN".into(), &"".into())
    );

    let send = async |method, path: String| server.send_as(&admin, method, &path, "").await;
    let (id, bad) = (books[0]["id"].as_str().unwrap(), books[3]["id"].as_str().unwrap());
    // not analyzed yet
    assert_eq!(send(Method::GET, format!("{PATH}/{id}/pages/1")).await.status, 404);
    let analyzed = send(Method::POST, format!("{PATH}/{id}/analyze")).await.json();
    assert_eq!((&analyzed["id"], &analyzed["status"]), (&id.into(), &"READY".into()));
    let count = analyzed["pages"].as_array().unwrap().len();
    let page = send(Method::GET, format!("{PATH}/{id}/pages/1")).await;
    assert_eq!(page.status, 200);
    assert_eq!(page.header("content-type"), analyzed["pages"][0]["mediaType"].as_str());
    let last_modified = page.header("last-modified").unwrap();
    let headers = [("if-modified-since", last_modified)];
    let mut again = request(Method::GET, &format!("{PATH}/{id}/pages/1"), &headers, "");
    again.extensions_mut().insert(KomgaPrincipal::new(admin.clone()));
    assert_eq!(server.send(again).await.status, 304);
    for (number, status) in [(0, 400), (count + 1, 400)] {
        assert_eq!(
            send(Method::GET, format!("{PATH}/{id}/pages/{number}")).await.status,
            status
        );
    }
    assert_eq!(send(Method::GET, format!("{PATH}/{id}/pages/x")).await.status, 400);
    let analyzed = send(Method::POST, format!("{PATH}/{bad}/analyze")).await.json();
    assert_eq!(analyzed["status"], "UNSUPPORTED");
    assert_eq!(send(Method::GET, format!("{PATH}/{bad}/pages/1")).await.status, 404);
    assert_eq!(send(Method::POST, format!("{PATH}/nope/analyze")).await.status, 404);

    let missing = server
        .send_as(&admin, Method::POST, PATH, &scan(Path::new("/nope")))
        .await;
    assert_eq!(
        (missing.status.as_u16(), &missing.json()["message"]),
        (400, &"ERR_1016".into())
    );
}

#[tokio::test]
async fn an_import_adds_a_task_for_each_book() {
    let server = Server::new(&[]).await;
    let admin = user(&[UserRole::Admin]);
    let path = "/api/v1/books/import";
    let body = r#"{"copyMode":"HARDLINK","books":[
        {"sourceFile":"/x/1.cbz","seriesId":"s"},
        {"sourceFile":"/x/2.cbz","seriesId":"s","upgradeBookId":"b","destinationName":"n"}]}"#;
    assert_eq!(server.send_as(&admin, Method::POST, path, body).await.status, 202);
    for wrong in [
        r#"{"books":[]}"#,
        r#"{"copyMode":"X","books":[]}"#,
        r#"{"copyMode":"COPY","books":[{}]}"#,
    ] {
        assert_eq!(
            server.send_as(&admin, Method::POST, path, wrong).await.status,
            400,
            "{wrong}"
        );
    }
    let mut c = server.state.services.databases.tasks.read().await.unwrap();
    let mut tasks = tasks::find_all(&mut c).await.unwrap();
    tasks.sort_by_key(|t| t.unique_id());
    assert_eq!(tasks.len(), 2);
    assert!(tasks.iter().all(|t| t.priority == HIGHEST_PRIORITY));
    let TaskKind::ImportBook {
        source_file,
        upgrade_book_id,
        destination_name,
        ..
    } = &tasks[1].kind
    else {
        panic!("{tasks:?}");
    };
    let names = (
        source_file.as_str(),
        upgrade_book_id.as_deref(),
        destination_name.as_deref(),
    );
    assert_eq!(names, ("/x/2.cbz", Some("b"), Some("n")));
}
