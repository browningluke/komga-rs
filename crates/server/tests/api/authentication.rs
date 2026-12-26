//! Ports `SessionTest.kt` and `ApiKeyTest.kt`. The other expected values were recorded from the original server.
use super::*;
use komga_core::model::AuthenticationActivity;
use komga_core::page::Pageable;
use komga_db::dao::authentication_activity;
use std::time::Duration;

const ME: &str = "/api/v2/users/me";
const EMAIL: &str = "user@example.org";
const SESSION: &str = "KOMGA-SESSION";
const REMEMBER_ME: &str = "komga-remember-me";
const CLEARED: &str = "Max-Age=0; Expires=Thu, 01 Jan 1970 00:00:10 GMT; Path=/";

async fn server() -> (Server, KomgaUser) {
    let server = Server::new(&[]).await;
    let user = server.add_user(EMAIL, &[UserRole::PageStreaming]).await;
    (server, user)
}

impl Server {
    async fn me(&self, headers: &[(&str, &str)]) -> Answer {
        self.get(ME, headers).await
    }

    /// The cookies of a new session, and the one to stay logged in.
    async fn login(&self) -> (String, String) {
        let authorization = basic(EMAIL, PASSWORD);
        let path = format!("{ME}?remember-me=true");
        let answer = self.get(&path, &[("authorization", &authorization)]).await;
        assert_eq!(answer.status, 200);
        let cookie = |name| answer.cookie(name).unwrap().to_string();
        (cookie(SESSION), cookie(REMEMBER_ME))
    }

    /// Activities are written in the background.
    async fn activities(&self, count: usize) -> Vec<AuthenticationActivity> {
        let find = async {
            loop {
                let mut c = self.state.db.read().await.unwrap();
                let page = authentication_activity::find_all(&mut c, &Pageable::default()).await;
                drop(c);
                let page = page.unwrap();
                if page.content.len() >= count {
                    return page.content;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), find).await.unwrap()
    }
}

#[tokio::test]
async fn given_valid_basic_credentials_when_hitting_an_endpoint_then_session_cookie_is_returned() {
    let (server, _) = server().await;
    let answer = server.me(&[("authorization", &basic(EMAIL, PASSWORD))]).await;
    assert_eq!(answer.json()["email"], EMAIL);
    let [cookie] = answer.set_cookies()[..] else {
        panic!("{:?}", answer.set_cookies());
    };
    assert!(cookie.starts_with("KOMGA-SESSION=") && cookie.contains("; Max-Age=604800; Expires="));
    assert!(cookie.ends_with(" GMT; Path=/; HttpOnly; SameSite=Lax"), "{cookie}");

    let session = answer.cookie(SESSION).unwrap();
    let answer = server.me(&[("cookie", session)]).await;
    assert_eq!((answer.status.as_u16(), answer.set_cookies().len()), (200, 0));
    // also when it's sent again with the password, which is not checked anymore
    for password in [PASSWORD, "wrong"] {
        let headers = [("cookie", session), ("authorization", &basic(EMAIL, password))];
        let answer = server.me(&headers).await;
        assert_eq!((answer.status.as_u16(), answer.set_cookies().len()), (200, 0));
    }
    // behind a proxy with TLS
    let headers = [
        ("authorization", basic(EMAIL, PASSWORD)),
        ("x-forwarded-proto", "https".into()),
        ("x-forwarded-prefix", "/komga".into()),
    ];
    let headers: Vec<_> = headers.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let answer = server.me(&headers).await;
    assert!(answer.set_cookies()[0].ends_with("; Path=/komga; Secure; HttpOnly; SameSite=Lax"));
}

#[tokio::test]
async fn given_remember_me_parameter_when_hitting_an_endpoint_then_remember_me_cookie_is_returned() {
    let (server, user) = server().await;
    let (_, remember_me) = server.login().await;
    let authorization = basic(EMAIL, PASSWORD);
    for value in ["false", "0", ""] {
        let path = format!("{ME}?remember-me={value}");
        let answer = server.get(&path, &[("authorization", &authorization)]).await;
        assert_eq!((answer.status.as_u16(), answer.cookie(REMEMBER_ME)), (200, None));
    }

    // it creates a new session
    let answer = server.me(&[("cookie", &remember_me)]).await;
    assert_eq!(answer.status, 200);
    let session = answer.cookie(SESSION).unwrap();
    assert_eq!(server.me(&[("cookie", session)]).await.status, 200);

    // but not anymore after a change of the password
    let lifecycle = &server.state.user_lifecycle;
    lifecycle.update_password(&user, "new", true).await.unwrap();
    let answer = server.me(&[("cookie", &remember_me)]).await;
    assert_eq!(answer.status, 401);
    assert_eq!(answer.set_cookies()[0], format!("{REMEMBER_ME}=; {CLEARED}"));
}

#[tokio::test]
async fn renewing_the_key_invalidates_remember_me_cookies() {
    let (server, _) = server().await;
    let (_, remember_me) = server.login().await;
    let update = server.state.settings.update(|s| s.remember_me_key = "other".into());
    update.await.unwrap();
    assert_eq!(server.me(&[("cookie", &remember_me)]).await.status, 401);
}

#[tokio::test]
async fn sessions_in_headers() {
    let (server, _) = server().await;
    let authorization = basic(EMAIL, PASSWORD);
    let answer = server
        .me(&[("authorization", &authorization), ("x-auth-token", "")])
        .await;
    let token = answer.header("x-auth-token").unwrap().to_string();
    assert_eq!((token.len(), answer.set_cookies().len()), (36, 0));

    let answer = server.me(&[("x-auth-token", &token)]).await;
    assert_eq!((answer.status.as_u16(), answer.header("x-auth-token")), (200, None));
    // the header wins
    let (session, _) = server.login().await;
    let answer = server.me(&[("x-auth-token", "bad"), ("cookie", &session)]).await;
    assert_eq!(answer.status, 401);

    // exchange for a cookie
    let answer = server
        .get("/api/v1/login/set-cookie", &[("x-auth-token", &token)])
        .await;
    assert_eq!((answer.status.as_u16(), answer.header("x-auth-token")), (204, None));
    let session = answer.cookie(SESSION).unwrap();
    assert_eq!(server.me(&[("cookie", session)]).await.status, 200);

    let answer = server.get("/api/logout", &[("x-auth-token", &token)]).await;
    assert_eq!((answer.status.as_u16(), answer.header("x-auth-token")), (204, Some("")));
    let cleared = [format!("{SESSION}=; {CLEARED}"), format!("{REMEMBER_ME}=; {CLEARED}")];
    assert_eq!(answer.set_cookies(), cleared);
    assert_eq!(server.me(&[("x-auth-token", &token)]).await.status, 401);
}

#[tokio::test]
async fn wrong_credentials() {
    let (server, _) = server().await;
    let invalid = [
        basic(EMAIL, "wrong"),
        basic(EMAIL, ""),
        basic("nobody@example.org", PASSWORD),
        "Basic".into(),
        "Basic !!!".into(),
        format!("Basic {}", BASE64_STANDARD.encode("no colon")),
    ];
    for authorization in &invalid {
        for path in [ME, "/api/v1/claim", "/opds/v2/catalog"] {
            let answer = server.get(path, &[("authorization", authorization)]).await;
            assert_eq!(answer.status, 401, "{path} {authorization}");
            assert_eq!(answer.header("www-authenticate"), Some("Basic realm=\"Realm\""));
            assert_eq!(answer.json()["message"], "Unauthorized");
            assert_eq!(answer.set_cookies(), [format!("{REMEMBER_ME}=; {CLEARED}")]);
        }
    }
    // the case of the email doesn't matter
    let authorization = basic("USER@example.org", PASSWORD);
    assert_eq!(server.me(&[("authorization", &authorization)]).await.status, 200);
}

#[tokio::test]
async fn the_id_of_the_session_is_never_chosen_by_the_client() {
    let (server, _) = server().await;
    let id = "11111111-1111-1111-1111-111111111111";
    let cookie = format!("{SESSION}={}", BASE64_STANDARD.encode(id));
    let headers = [("cookie", cookie.as_str()), ("authorization", &basic(EMAIL, PASSWORD))];
    let answer = server.me(&headers).await;
    assert_eq!(answer.status, 200);
    assert_ne!(answer.cookie(SESSION).unwrap(), cookie);
    assert_eq!(server.me(&[("cookie", &cookie)]).await.status, 401);
}

#[tokio::test]
async fn refused_requests_do_not_store_sessions() {
    let (server, _) = server().await;
    // clients get a cookie like from the original, but it is worth nothing
    let answer = server.me(&[]).await;
    assert_eq!(answer.status, 401);
    let id = String::from_utf8(
        BASE64_STANDARD
            .decode(answer.cookie(SESSION).unwrap().split_once('=').unwrap().1)
            .unwrap(),
    );
    assert_eq!(
        server.state.sessions.find_by_id_or_null(&id.unwrap()).await.unwrap(),
        None
    );
    for headers in [("accept", "application/json"), ("x-requested-with", "XMLHttpRequest")] {
        assert_eq!(server.me(&[headers]).await.cookie(SESSION), None, "{headers:?}");
    }
    assert_eq!(server.get("/api/v1/claim", &[]).await.cookie(SESSION), None);
}

#[tokio::test]
async fn a_session_keeps_its_user() {
    let (server, _) = server().await;
    server.add_user("other@example.org", &[]).await;
    let (session, _) = server.login().await;
    let authorization = basic("other@example.org", PASSWORD);
    let answer = server
        .me(&[("cookie", &session), ("authorization", &authorization)])
        .await;
    assert_eq!(answer.json()["email"], "other@example.org");
    assert!(answer.set_cookies().is_empty());
    assert_eq!(server.me(&[("cookie", &session)]).await.json()["email"], EMAIL);
}

#[tokio::test]
async fn sessions_end_when_the_user_changes_or_is_deleted() {
    let (server, user) = server().await;
    let expired = async |session: &str| {
        let answer = server.me(&[("cookie", session)]).await;
        // the answer of Spring Security
        assert_eq!(answer.status, 200);
        assert!(
            answer.body.starts_with("This session has been expired"),
            "{}",
            answer.body
        );
        assert_eq!(answer.set_cookies().len(), 3);
        assert_eq!(server.me(&[("cookie", session)]).await.status, 401);
    };
    let lifecycle = &server.state.user_lifecycle;
    let (session, _) = server.login().await;
    let changed = KomgaUser {
        roles: [UserRole::KoreaderSync].into(),
        ..user.clone()
    };
    lifecycle.update_user(changed).await.unwrap();
    // the old session doesn't work for devices either
    let answer = server.get("/koreader/x", &[("cookie", &session)]).await;
    assert_eq!(answer.status, 403);
    expired(&session).await;

    let (session, remember_me) = server.login().await;
    lifecycle.delete_user(&user).await.unwrap();
    expired(&session).await;
    assert_eq!(server.me(&[("cookie", &remember_me)]).await.status, 401);
}

#[tokio::test]
async fn logout() {
    let (server, _) = server().await;
    for method in [Method::GET, Method::POST, Method::PUT, Method::DELETE] {
        let (session, _) = server.login().await;
        let answer = server
            .send(request(method, "/api/logout", &[("cookie", &session)], ""))
            .await;
        assert_eq!((answer.status.as_u16(), answer.body.as_str()), (204, ""));
        assert_eq!(answer.header("cache-control"), None);
        let expired = "KOMGA-SESSION=; Max-Age=0; Expires=Thu, 1 Jan 1970 00:00:00 GMT; Path=/; HttpOnly; SameSite=Lax";
        assert_eq!(answer.set_cookies()[2], expired);
        assert_eq!(server.me(&[("cookie", &session)]).await.status, 401);
    }
    let answer = server.get("/api/logout", &[("accept", "text/html")]).await;
    let location = answer.header("location");
    assert_eq!(
        (answer.status.as_u16(), location),
        (302, Some("http://komga/login?logout"))
    );
}

#[tokio::test]
async fn api_keys() {
    let (server, user) = server().await;
    let key = server.state.user_lifecycle.create_api_key(&user, "test").await;
    let key = key.unwrap().unwrap().key;
    let answer = server.me(&[("x-api-key", &key)]).await;
    assert_eq!(answer.json()["email"], EMAIL);
    // no session is created
    assert!(answer.set_cookies().is_empty());

    for bad in ["abc123", "", &key.to_uppercase()] {
        assert_eq!(server.me(&[("x-api-key", bad)]).await.status, 401, "{bad}");
    }
    // a wrong key is refused even if something else is right
    let (session, remember_me) = server.login().await;
    let cookies = format!("{session}; {remember_me}");
    let answer = server.me(&[("x-api-key", "bad"), ("cookie", &cookies)]).await;
    assert_eq!(answer.status, 401);
    let answer = server.get("/api/v1/claim", &[("x-api-key", "bad")]).await;
    assert_eq!(
        (answer.status.as_u16(), answer.body.as_str()),
        (401, r#"{"isClaimed":true}"#)
    );
}

#[tokio::test]
async fn devices_need_the_role_and_a_key() {
    let server = Server::new(&[]).await;
    let device = server
        .add_user("device@example.org", &[UserRole::KoboSync, UserRole::KoreaderSync])
        .await;
    let admin = server.add_user("admin@example.org", &[UserRole::Admin]).await;
    let mut keys = vec![];
    for user in [&device, &admin] {
        let key = server.state.user_lifecycle.create_api_key(user, "test").await;
        keys.push(key.unwrap().unwrap().key);
    }
    let kobo = async |key: &str, headers: &[(&str, &str)]| server.get(&format!("/kobo/{key}/x"), headers).await.status;
    let koreader = async |headers: &[(&str, &str)]| server.get("/koreader/x", headers).await.status;
    // unknown paths have an answer for Kobo, but not for KOReader
    assert_eq!(kobo(&keys[0], &[]).await, 200);
    assert_eq!(koreader(&[("x-auth-user", &keys[0])]).await, 404);
    assert_eq!(kobo(&keys[1], &[]).await, 403);
    assert_eq!(koreader(&[("x-auth-user", &keys[1])]).await, 403);
    let authorization = basic("device@example.org", PASSWORD);
    let password = [("authorization", authorization.as_str())];
    assert_eq!(kobo("bad", &password).await, 403);
    assert_eq!(koreader(&password).await, 403);
    assert_eq!(koreader(&[]).await, 403);
}

#[tokio::test]
async fn clients_are_asked_to_log_in_like_they_expect() {
    let without_oauth2 = Server::new(&[]).await;
    let oauth2 = [
        ("spring.security.oauth2.client.registration.github.client-id", "a"),
        ("spring.security.oauth2.client.registration.github.client-secret", "b"),
    ];
    let with_oauth2 = Server::new(&oauth2).await;
    let html = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
    for (path, accept, expected, expected_with_oauth2) in [
        (ME, "*/*", "basic", "basic"),
        (ME, "*/*;q=0.8", "opds", "opds"),
        (ME, "application/json", "basic", "basic"),
        (ME, "application/atom+xml", "basic", "basic"),
        (ME, "application/json,image/png", "basic", "basic"),
        (ME, "application/json, text/plain, */*", "opds", "login"),
        (ME, "text/html", "opds", "login"),
        (ME, "image/*", "opds", "login"),
        (ME, "foo", "opds", "opds"),
        ("/opds/v1.2/catalog", html, "opds", "login"),
        ("/opds/v2/catalog", html, "opds", "opds"),
        ("/opds/v2/catalog", "application/json", "opds", "opds"),
        ("/actuator/info", html, "opds", "login"),
    ] {
        for (server, expected) in [(&without_oauth2, expected), (&with_oauth2, expected_with_oauth2)] {
            let answer = server.get(path, &[("accept", accept)]).await;
            let actual = match (answer.header("location"), answer.header("link")) {
                (Some(location), _) => {
                    assert_eq!((answer.status.as_u16(), location), (302, "http://komga/login"));
                    "login"
                }
                (_, Some(_)) => "opds",
                _ => "basic",
            };
            assert_eq!(actual, expected, "{path} {accept}");
            assert!(actual == "login" || answer.status == 401);
        }
    }
    let answer = without_oauth2.get("/opds/v2/catalog", &[]).await;
    let link = r#"<http://komga/opds/v2/auth>; rel="http://opds-spec.org/auth/document"; type="application/opds-authentication+json""#;
    assert_eq!(answer.header("link"), Some(link));
    let content_type = "application/opds-authentication+json;charset=UTF-8";
    assert_eq!(answer.header("content-type"), Some(content_type));
    assert_eq!(answer.body, without_oauth2.get("/opds/v2/auth", &[]).await.body);
    assert_eq!(answer.json()["id"], "http://komga/opds/v2/auth");
}

#[tokio::test]
async fn logins_are_recorded() {
    let (server, user) = server().await;
    let key = server.state.user_lifecycle.create_api_key(&user, "my key").await;
    let key = key.unwrap().unwrap();
    let (_, remember_me) = server.login().await;
    let agent = ("user-agent", "test");
    server.me(&[("cookie", &remember_me), agent]).await;
    server
        .me(&[("x-api-key", &key.key), ("x-forwarded-for", "1.2.3.4")])
        .await;
    server
        .me(&[("authorization", &basic("USER@example.org", "wrong"))])
        .await;
    server.me(&[("authorization", &basic("nobody", "wrong"))]).await;
    server.me(&[("x-api-key", "wrong")]).await;
    server.me(&[]).await;

    let activities = server.activities(6).await;
    assert_eq!(activities.len(), 6);
    let summary: Vec<_> = activities
        .iter()
        .map(|a| {
            (
                a.source.as_deref().unwrap(),
                a.success,
                a.user_id.as_ref() == Some(&user.id),
                a.email.as_deref(),
                a.error.as_deref(),
            )
        })
        .collect();
    let bad = Some("Bad credentials");
    let expected = [
        ("Password", true, true, Some(EMAIL), None),
        ("RememberMe", true, true, Some(EMAIL), None),
        ("ApiKey", true, true, Some(EMAIL), None),
        ("Password", false, true, Some("USER@example.org"), bad),
        ("Password", false, false, Some("nobody"), bad),
        ("ApiKey", false, false, None, bad),
    ];
    assert_eq!(summary, expected);
    assert_eq!(activities[1].user_agent.as_deref(), Some("test"));
    assert_eq!(activities[2].ip.as_deref(), Some("1.2.3.4"));
    assert_eq!(activities[2].api_key_id, Some(key.id));
    assert_eq!(activities[2].api_key_comment.as_deref(), Some("my key"));
    // only a hash of the wrong key
    assert_eq!(activities[5].api_key_comment.as_ref().unwrap().len(), 32);
}

/// Browsers don't all have the same default, and this cookie is enough to log in.
#[tokio::test]
async fn remember_me_cookies_are_not_sent_by_other_sites() {
    let (server, _) = server().await;
    let authorization = basic(EMAIL, PASSWORD);
    let path = format!("{ME}?remember-me=true");
    let answer = server.get(&path, &[("authorization", &authorization)]).await;
    let cookies = answer.set_cookies();
    let cookie = cookies.iter().find(|c| c.starts_with(REMEMBER_ME)).unwrap();
    assert!(cookie.ends_with("; Path=/; HttpOnly; SameSite=Lax"), "{cookie}");
}

/// Anyone can create these activities, and they are kept for a month.
#[tokio::test]
async fn activities_have_a_limited_size() {
    let (server, _) = server().await;
    let long = "x".repeat(5000);
    let headers = [
        ("x-api-key", "wrong"),
        ("user-agent", &long),
        ("x-forwarded-for", &long),
    ];
    server.me(&headers).await;
    let name = "é".repeat(5000);
    server.me(&[("authorization", &basic(&name, "wrong"))]).await;
    for activity in server.activities(2).await {
        for text in [activity.user_agent, activity.ip, activity.email].into_iter().flatten() {
            assert!(text.chars().count() <= 512, "{}", text.len());
        }
    }
}

/// The original server has no limit.
#[tokio::test]
async fn passwords_can_not_be_guessed() {
    let (server, user) = server().await;
    let (cookie, _) = server.login().await;
    let login = async |password: &str, address: &str| {
        let authorization = basic(EMAIL, password);
        let forwarded = format!("{password}, {address}");
        let headers = [("authorization", &*authorization), ("x-forwarded-for", &forwarded)];
        server.me(&headers).await
    };
    // a device with an old password
    for _ in 0..15 {
        assert_eq!(login("old", "1.1.1.1").await.status, 401);
    }
    // all at once
    let passwords: Vec<String> = (0..20).map(|i| format!("wrong {i}")).collect();
    let answers = futures::future::join_all(passwords.iter().map(|p| login(p, "1.1.1.1"))).await;
    let count = |status| answers.iter().filter(|a| a.status == status).count();
    assert_eq!((count(401), count(429)), (9, 11));

    let answer = login(PASSWORD, "1.1.1.1").await;
    assert_eq!(answer.status, 429);
    assert_eq!(answer.json()["status"], 429);
    let seconds: u64 = answer.header("retry-after").unwrap().parse().unwrap();
    assert!((1..=301).contains(&seconds));
    // everything else still works
    assert_eq!(login("old", "1.1.1.1").await.status, 401);
    assert_eq!(login(PASSWORD, "2.2.2.2").await.status, 200);
    let nearest = ("x-forwarded-for", "1.1.1.1");
    assert_eq!(server.me(&[("cookie", &cookie), nearest]).await.status, 200);
    let key = server.state.user_lifecycle.create_api_key(&user, "x").await;
    let key = key.unwrap().unwrap().key;
    assert_eq!(server.me(&[("x-api-key", &key), nearest]).await.status, 200);
}
