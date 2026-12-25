//! Ports `FileSystemControllerTest.kt`.
use super::*;

const PATH: &str = "/api/v1/filesystem";

#[tokio::test]
async fn only_admins_can_list_directories() {
    let server = Server::new(&[]).await;
    let answer = server.send(request(Method::POST, PATH, &[], "")).await;
    assert_eq!(answer.status, 401);
    let answer = server.send_as(&user(&[]), Method::POST, PATH, "").await;
    assert_eq!(answer.status, 403);
}

#[tokio::test]
async fn given_path_when_get_directory_listing_then_errors_are_bad_requests() {
    let server = Server::new(&[]).await;
    let admin = user(&[UserRole::Admin]);
    let parent = tempfile::tempdir().unwrap();
    let missing = parent.path().join("a/b").to_string_lossy().into_owned();
    for (path, message) in [
        (".", "Path must be absolute"),
        (missing.as_str(), "Path does not exist"),
    ] {
        let body = serde_json::json!({"path": path}).to_string();
        let answer = server.send_as(&admin, Method::POST, PATH, &body).await;
        assert_eq!(answer.status, 400);
        assert_eq!(answer.json()["message"], message);
    }
}

#[tokio::test]
async fn the_body_is_optional() {
    let server = Server::new(&[]).await;
    let admin = user(&[UserRole::Admin]);
    let roots = r#"{"directories":[{"type":"directory","name":"/","path":"/"}],"files":[]}"#;
    for body in ["", "null", "{}", r#"{"path":""}"#, r#"{"showFiles":true}"#] {
        let answer = server.send_as(&admin, Method::POST, PATH, body).await;
        assert_eq!((answer.status.as_u16(), answer.body.as_str()), (200, roots), "{body}");
    }
    let send = async |headers: &[(&str, &str)], body: &str| {
        let mut request = request(Method::POST, PATH, headers, body);
        request.extensions_mut().insert(KomgaPrincipal::new(admin.clone()));
        server.send(request).await.status.as_u16()
    };
    assert_eq!(send(&[], "").await, 200);
    assert_eq!(send(&[], "{}").await, 415);
    assert_eq!(send(&[("content-type", "text/plain")], "").await, 415);
    for body in [r#"{"path":null}"#, r#"{"showFiles":null}"#, "nope"] {
        let answer = server.send_as(&admin, Method::POST, PATH, body).await;
        assert_eq!(answer.status, 400, "{body}");
    }
}
