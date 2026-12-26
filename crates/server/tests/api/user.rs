//! Ports `UserControllerTest.kt` and `UserControllerDemoTest.kt`.
use super::*;
use komga_core::model::{AgeRestriction, AllowExclude, ContentRestrictions, Library};
use komga_db::dao::library;
use serde_json::json;

const USERS: &str = "/api/v2/users";

struct Fixture {
    server: Server,
    admin: KomgaUser,
}

async fn fixture() -> Fixture {
    let server = Server::new(&[]).await;
    let admin = server.add_user("admin@example.org", &[UserRole::Admin]).await;
    let mut c = server.state.db.begin().await.unwrap();
    for id in ["1", "2"] {
        let mut new = Library::new(id, "file:/");
        new.id = id.into();
        library::insert(&mut c, &new).await.unwrap();
    }
    c.commit().await.unwrap();
    Fixture { server, admin }
}

impl Fixture {
    async fn send(&self, method: Method, path: &str, body: &str) -> Answer {
        self.server.send_as(&self.admin, method, path, body).await
    }

    /// Creates a user, and returns them after the change.
    async fn patched(&self, user: KomgaUser, body: &str) -> KomgaUser {
        let user = self.server.state.user_lifecycle.create_user(user).await.unwrap();
        let answer = self.send(Method::PATCH, &format!("{USERS}/{}", user.id), body).await;
        assert_eq!(answer.status, 204, "{}", answer.body);
        let updated = self.server.find_user(&user.id).await.unwrap();
        self.server.state.user_lifecycle.delete_user(&user).await.unwrap();
        assert_eq!(updated.password, user.password);
        updated
    }
}

fn user() -> KomgaUser {
    KomgaUser::new("user@example.org", PASSWORD)
}

fn restricted(age: Option<(i32, AllowExclude)>, allow: &[&str], exclude: &[&str]) -> KomgaUser {
    let age = age.map(|(age, restriction)| AgeRestriction { age, restriction });
    KomgaUser {
        restrictions: ContentRestrictions::new(age, allow, exclude),
        ..user()
    }
}

#[tokio::test]
async fn when_creating_a_user_with_invalid_values_then_returns_bad_request() {
    let f = fixture().await;
    for body in [
        r#"{"email":"user","password":"password"}"#,
        r#"{"email":"user@domain","password":"password"}"#,
        r#"{"email":"user@example.org","password":" "}"#,
        r#"{"email":"user@example.org"}"#,
        r#"{"email":"ADMIN@example.org","password":"password"}"#,
        r#"{"email":"a@b.c","password":"p","ageRestriction":{"age":-1,"restriction":"NONE"}}"#,
    ] {
        assert_eq!(f.send(Method::POST, USERS, body).await.status, 400, "{body}");
    }
    // bcrypt can't use more
    let body = json!({"email": "a@b.c", "password": "x".repeat(73)}).to_string();
    assert_eq!(f.send(Method::POST, USERS, &body).await.status, 400);
    assert_eq!(f.server.state.user_lifecycle.count_users().await.unwrap(), 1);
}

#[tokio::test]
async fn when_creating_a_user_then_returns_created_user() {
    let f = fixture().await;
    let body = r#"{"email":"limited@example.org","password":"password"}"#;
    let answer = f.send(Method::POST, USERS, body).await;
    assert_eq!(answer.status, 201);
    let mut created = answer.json();
    assert!(created["id"].take().is_string());
    let expected = json!({"id": null, "email": "limited@example.org", "roles": ["USER"], "sharedAllLibraries": true,
        "sharedLibrariesIds": [], "labelsAllow": [], "labelsExclude": []});
    assert_eq!(created, expected);
    let authorization = basic("limited@example.org", "password");
    let answer = f
        .server
        .get("/api/v2/users/me", &[("authorization", &authorization)])
        .await;
    assert_eq!(answer.status, 200);

    for (i, (restriction, expected)) in [
        ("NONE", json!(null)),
        ("ALLOW_ONLY", json!({"age": 5, "restriction": "ALLOW_ONLY"})),
    ]
    .into_iter()
    .enumerate()
    {
        let body = json!({
            "email": format!("user{i}@example.org"),
            "password": "password",
            "roles": ["FILE_DOWNLOAD", "UNKNOWN"],
            "ageRestriction": {"age": 5, "restriction": restriction},
            "labelsAllow": ["allowTag"],
            "labelsExclude": ["excludeTag"],
            "sharedLibraries": {"all": "false", "libraryIds": ["1", "157"]},
        });
        let answer = f.send(Method::POST, USERS, &body.to_string()).await;
        assert_eq!(answer.status, 201);
        let created = answer.json();
        assert_eq!(created["roles"], json!(["FILE_DOWNLOAD", "USER"]));
        assert_eq!(created["labelsAllow"], json!(["allowtag"]));
        assert_eq!(created["labelsExclude"], json!(["excludetag"]));
        assert_eq!(created["ageRestriction"], expected);
        assert_eq!(created["sharedAllLibraries"], false);
        assert_eq!(created["sharedLibrariesIds"], json!(["1"]));
    }
}

#[tokio::test]
async fn updating_roles() {
    let f = fixture().await;
    let body = r#"{"roles": ["FILE_DOWNLOAD", "PAGE_STREAMING", "KOBO_SYNC"]}"#;
    let expected = [UserRole::FileDownload, UserRole::KoboSync, UserRole::PageStreaming];
    assert_eq!(f.patched(user(), body).await.roles, expected.into());
    assert!(f.patched(user(), r#"{"roles": []}"#).await.roles.is_empty());
    assert_eq!(f.patched(user(), "{}").await.roles, user().roles);
}

#[tokio::test]
async fn updating_libraries() {
    let f = fixture().await;
    let shared = |ids: &[&str]| KomgaUser {
        shared_all_libraries: ids.is_empty(),
        shared_libraries_ids: ids.iter().map(|i| i.to_string()).collect(),
        ..user()
    };
    for (before, body, after) in [
        (
            &["1"][..],
            r#"{"all": "false", "libraryIds": ["1", "2"]}"#,
            &["1", "2"][..],
        ),
        (&[], r#"{"all": "false", "libraryIds": ["2"]}"#, &["2"]),
        (&["2"], r#"{"all": "true", "libraryIds": []}"#, &[]),
    ] {
        let updated = f
            .patched(shared(before), &format!(r#"{{"sharedLibraries": {body}}}"#))
            .await;
        let expected = shared(after);
        assert_eq!(updated.shared_all_libraries, expected.shared_all_libraries);
        assert_eq!(updated.shared_libraries_ids, expected.shared_libraries_ids);
    }
}

#[tokio::test]
async fn updating_restrictions() {
    use AllowExclude::*;
    let f = fixture().await;
    for (before, body, after) in [
        (
            user(),
            r#"{"labelsAllow": ["cute", "kids"], "labelsExclude": ["adult"]}"#,
            restricted(None, &["cute", "kids"], &["adult"]),
        ),
        (
            restricted(None, &["kids", "cute"], &["adult"]),
            r#"{"labelsAllow": [], "labelsExclude": null}"#,
            user(),
        ),
        (
            restricted(Some((3, Exclude)), &["kids"], &["adult"]),
            r#"{"labelsAllow": ["a"]}"#,
            restricted(Some((3, Exclude)), &["a"], &["adult"]),
        ),
        (
            user(),
            r#"{"ageRestriction": {"age": 12, "restriction": "ALLOW_ONLY"}}"#,
            restricted(Some((12, AllowOnly)), &[], &[]),
        ),
        (
            restricted(Some((12, AllowOnly)), &[], &[]),
            r#"{"ageRestriction": null}"#,
            user(),
        ),
        (
            restricted(Some((12, AllowOnly)), &[], &[]),
            r#"{"ageRestriction": {"age": 16, "restriction": "EXCLUDE"}}"#,
            restricted(Some((16, Exclude)), &[], &[]),
        ),
    ] {
        assert_eq!(f.patched(before, body).await.restrictions, after.restrictions, "{body}");
    }
    let other = f.server.add_user("other@example.org", &[]).await;
    let body = r#"{"ageRestriction": {"age": -12, "restriction": "ALLOW_ONLY"}}"#;
    let answer = f.send(Method::PATCH, &format!("{USERS}/{}", other.id), body).await;
    assert_eq!(answer.status, 400);
}

#[tokio::test]
async fn only_admins_manage_other_users() {
    let f = fixture().await;
    let user = f.server.add_user("user@example.org", &[]).await;
    let (own, other) = (format!("{USERS}/{}", user.id), format!("{USERS}/{}", f.admin.id));
    let new_user = r#"{"email":"a@b.c","password":"p"}"#;
    let password = r#"{"password":"new"}"#;
    let (get, patch) = (Method::GET, Method::PATCH);
    for (method, path, body) in [
        (&get, USERS.to_string(), ""),
        (&Method::POST, USERS.to_string(), new_user),
        (&Method::DELETE, other.clone(), ""),
        (&Method::DELETE, own.clone(), ""),
        (&patch, own.clone(), "{}"),
        (&patch, format!("{other}/password"), password),
        (&get, format!("{USERS}/authentication-activity"), ""),
        (&get, format!("{other}/authentication-activity/latest"), ""),
    ] {
        let answer = f.server.send_as(&user, method.clone(), &path, body).await;
        assert_eq!(answer.status, 403, "{method} {path}");
    }
    // the body is read before the rights are checked
    let answer = f.server.send_as(&user, Method::POST, USERS, "{").await;
    assert_eq!(answer.status, 400);

    // admins can't lock themselves out
    assert_eq!(f.send(Method::PATCH, &other, r#"{"roles":[]}"#).await.status, 403);
    assert_eq!(f.send(Method::DELETE, &other, "").await.status, 403);
    for (method, path) in [(Method::DELETE, ""), (Method::PATCH, ""), (Method::PATCH, "/password")] {
        let answer = f.send(method, &format!("{USERS}/unknown{path}"), password).await;
        assert_eq!(answer.status, 404);
    }
    assert_eq!(f.send(Method::DELETE, &own, "").await.status, 204);
    assert_eq!(f.server.find_user(&user.id).await, None);
}

#[tokio::test]
async fn changing_passwords() {
    let f = fixture().await;
    let user = f.server.add_user("user@example.org", &[]).await;
    let login = async |password: &str| {
        let authorization = basic("user@example.org", password);
        let answer = f
            .server
            .get("/api/v2/users/me", &[("authorization", &authorization)])
            .await;
        answer
            .cookie("KOMGA-SESSION")
            .filter(|_| answer.status == 200)
            .map(String::from)
    };
    let body = r#"{"password":"new"}"#;
    let session = login(PASSWORD).await.unwrap();
    let elsewhere = login(PASSWORD).await.unwrap();
    let is_valid = async |session: &str| {
        let answer = f.server.get("/api/v2/users/me", &[("cookie", session)]).await;
        answer.body.starts_with('{') && answer.status == 200
    };
    // users stay logged in when they change it themselves, but not on other devices
    let path = format!("{USERS}/{}/password", user.id);
    let mut password = PASSWORD;
    for own_path in [&format!("{USERS}/me/password"), &path] {
        let elsewhere = login(password).await.unwrap();
        let request = Request::patch(own_path).header("content-type", "application/json");
        let request = request.header("cookie", &session).body(Body::from(body)).unwrap();
        assert_eq!(f.server.send(request).await.status, 204);
        assert!(is_valid(&session).await);
        let answer = f.server.get("/api/v2/users/me", &[("cookie", &elsewhere)]).await;
        assert_eq!(answer.status, 401);
        password = "new";
    }
    assert!(!is_valid(&elsewhere).await);
    assert!(login(PASSWORD).await.is_none() && login("new").await.is_some());
    // nowhere when it's someone else
    assert_eq!(f.send(Method::PATCH, &path, body).await.status, 204);
    assert!(!is_valid(&session).await);
    assert_eq!(f.send(Method::PATCH, &path, r#"{"password":""}"#).await.status, 400);
}

#[tokio::test]
async fn api_keys_are_only_shown_once() {
    let f = fixture().await;
    let path = format!("{USERS}/me/api-keys");
    let answer = f.send(Method::POST, &path, r#"{"comment": " test api key "}"#).await;
    assert_eq!(answer.status, 200);
    let created = answer.json();
    assert_eq!(created["userId"], f.admin.id);
    assert_eq!(created["comment"], "test api key");
    let key = created["key"].as_str().unwrap();
    assert!(!key.contains('*'));

    let keys = f.send(Method::GET, &path, "").await.json();
    assert_eq!(keys.as_array().unwrap().len(), 1);
    assert_eq!(keys[0]["key"], "******");
    assert_eq!(keys[0]["createdDate"], keys[0]["lastModifiedDate"]);

    let answer = f.send(Method::POST, &path, r#"{"comment": "TEST api key"}"#).await;
    assert_eq!(
        (answer.status.as_u16(), &answer.json()["message"]),
        (400, &json!("ERR_1034"))
    );
    assert_eq!(f.send(Method::POST, &path, r#"{"comment": ""}"#).await.status, 400);

    // only by its owner
    let own = format!("{path}/{}", created["id"].as_str().unwrap());
    let other = f.server.add_user("other@example.org", &[UserRole::Admin]).await;
    assert_eq!(f.server.send_as(&other, Method::DELETE, &own, "").await.status, 404);
    assert_eq!(f.send(Method::DELETE, &format!("{path}/abc123"), "").await.status, 404);
    assert_eq!(f.send(Method::DELETE, &own, "").await.status, 204);
    assert_eq!(f.send(Method::GET, &path, "").await.body, "[]");
}

#[tokio::test]
async fn given_demo_profile_then_some_requests_are_forbidden() {
    let server = Server::new(&[("spring.profiles.active", "demo")]).await;
    let user = server.add_user("user@example.org", &[]).await;
    let admin = server.add_user("admin@example.org", &[UserRole::Admin]).await;
    let password = format!("{USERS}/me/password");
    for user in [&user, &admin] {
        let answer = server
            .send_as(user, Method::PATCH, &password, r#"{"password":"new"}"#)
            .await;
        assert_eq!(answer.status, 403);
    }
    for path in ["me/authentication-activity", "me/api-keys"] {
        let path = format!("{USERS}/{path}");
        assert_eq!(server.send_as(&user, Method::GET, &path, "").await.status, 403);
        assert_eq!(server.send_as(&admin, Method::GET, &path, "").await.status, 200);
    }
}

/// Ports `markAnnouncementsRead`. The list itself comes from the website.
#[tokio::test]
async fn announcements_are_marked_as_read_by_admins() {
    let f = fixture().await;
    let path = "/api/v1/announcements";
    let user = f.server.add_user("user@example.org", &[]).await;
    assert_eq!(f.server.send_as(&user, Method::PUT, path, r#"["a"]"#).await.status, 403);
    assert_eq!(f.server.send_as(&user, Method::GET, path, "").await.status, 403);
    for _ in 0..2 {
        assert_eq!(f.send(Method::PUT, path, r#"["a", "b", "a"]"#).await.status, 204);
    }
    let mut c = f.server.state.db.read().await.unwrap();
    let read = komga_user::find_announcement_ids_read_by_user_id(&mut c, &f.admin.id).await;
    assert_eq!(read.unwrap().len(), 2);
}
