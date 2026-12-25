//! Logins with a provider which can misbehave. The error codes were recorded from the original server, with the same
//! answers of the provider.
use super::*;
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_SHA256};
use axum::extract::{Request as AxumRequest, State};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use chrono::Utc;
use serde_json::json;
use std::sync::{Arc, Mutex};

/// What the provider answers next.
#[derive(Default, Clone)]
struct Scenario {
    /// Replace the default ones. Nulls remove them.
    claims: Value,
    /// Signed by a key which is not published.
    wrong_key: bool,
    algorithm: Option<&'static str>,
    /// The status and the body of the token endpoint.
    token: Option<(u16, Value)>,
    user_info: Option<(u16, Value)>,
    emails: Value,
}

struct Provider {
    url: String,
    keys: [KeyPair; 2],
    scenario: Mutex<Scenario>,
    nonce: Mutex<Value>,
    /// The path and the body of all requests.
    requests: Mutex<Vec<(String, String)>>,
}

fn encode(bytes: impl AsRef<[u8]>) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(bytes)
}

/// The modulus is the first number in the key: a sequence of 2 integers.
fn modulus(key: &KeyPair) -> Vec<u8> {
    let der = key.public_key().as_ref();
    let start = der.windows(4).position(|w| w == [0x02, 0x82, 0x01, 0x01]).unwrap() + 5;
    der[start..start + 256].to_vec()
}

impl Provider {
    async fn start() -> Arc<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let key = || KeyPair::generate(KeySize::Rsa2048).unwrap();
        let provider = Arc::new(Provider {
            url: format!("http://{}", listener.local_addr().unwrap()),
            keys: [key(), key()],
            scenario: Mutex::default(),
            nonce: Mutex::default(),
            requests: Mutex::default(),
        });
        let router = Router::new().fallback(answer).with_state(provider.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        provider
    }

    fn id_token(&self, scenario: &Scenario) -> String {
        let now = Utc::now().timestamp();
        let mut claims = json!({"iss": self.url, "sub": "sub", "aud": "komga", "exp": now + 3600, "iat": now,
            "nonce": *self.nonce.lock().unwrap(), "email": "user@example.org", "email_verified": true});
        for (name, value) in scenario.claims.as_object().into_iter().flatten() {
            claims[name] = value.clone();
        }
        let header = json!({"alg": scenario.algorithm.unwrap_or("RS256"), "kid": "1"});
        let message = format!("{}.{}", encode(header.to_string()), encode(claims.to_string()));
        let key = &self.keys[scenario.wrong_key as usize];
        let mut signature = vec![0; key.public_modulus_len()];
        key.sign(
            &RSA_PKCS1_SHA256,
            &SystemRandom::new(),
            message.as_bytes(),
            &mut signature,
        )
        .unwrap();
        match scenario.algorithm {
            Some("none") => format!("{message}."),
            _ => format!("{message}.{}", encode(signature)),
        }
    }
}

async fn answer(State(provider): State<Arc<Provider>>, request: AxumRequest) -> Response {
    let path = request.uri().path().to_string();
    let body = request.into_body().collect().await.unwrap().to_bytes();
    let body = String::from_utf8_lossy(&body).into_owned();
    provider.requests.lock().unwrap().push((path.clone(), body));
    let scenario = provider.scenario.lock().unwrap().clone();
    let url = &provider.url;
    let (status, body) = match path.as_str() {
        "/.well-known/openid-configuration" => {
            let metadata = json!({"issuer": url, "authorization_endpoint": format!("{url}/authorize"),
                "token_endpoint": format!("{url}/token"), "userinfo_endpoint": format!("{url}/user"),
                "jwks_uri": format!("{url}/jwks")});
            (200, metadata)
        }
        "/jwks" => {
            let n = encode(modulus(&provider.keys[0]));
            (
                200,
                json!({"keys": [{"kty": "RSA", "kid": "1", "use": "sig", "e": "AQAB", "n": n}]}),
            )
        }
        "/token" => scenario.token.clone().unwrap_or_else(|| {
            let id_token = provider.id_token(&scenario);
            (
                200,
                json!({"access_token": "a", "token_type": "Bearer", "id_token": id_token}),
            )
        }),
        "/user" => scenario.user_info.unwrap_or((200, json!({"sub": "sub", "id": 1}))),
        "/user/emails" => (200, scenario.emails),
        _ => (404, json!({})),
    };
    (StatusCode::from_u16(status).unwrap(), Json(body)).into_response()
}

struct Fixture {
    provider: Arc<Provider>,
    server: Server,
}

async fn fixture(settings: &[(&str, &str)]) -> Fixture {
    let provider = Provider::start().await;
    let url = &provider.url;
    let client = "spring.security.oauth2.client";
    let mut all = vec![
        (format!("{client}.registration.oidc.client-id"), "komga".to_string()),
        (format!("{client}.registration.oidc.client-secret"), "secret".into()),
        (format!("{client}.registration.oidc.client-name"), "My Provider".into()),
        (format!("{client}.registration.oidc.scope"), "openid,email".into()),
        (format!("{client}.provider.oidc.issuer-uri"), url.clone()),
        (format!("{client}.registration.public.client-id"), "komga".into()),
        (
            format!("{client}.registration.public.client-authentication-method"),
            "none".into(),
        ),
        (format!("{client}.registration.public.provider"), "oidc".into()),
        (format!("{client}.registration.public.scope"), "openid".into()),
        (format!("{client}.registration.github.client-id"), "komga".into()),
        (format!("{client}.registration.github.client-secret"), "secret".into()),
        (format!("{client}.registration.github.scope"), "user:email".into()),
        (format!("{client}.provider.github.token-uri"), format!("{url}/token")),
        (format!("{client}.provider.github.user-info-uri"), format!("{url}/user")),
    ];
    all.extend(settings.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let all: Vec<_> = all.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let server = Server::new(&all).await;
    server.add_user("user@example.org", &[]).await;
    Fixture { provider, server }
}

/// The parameters of a URL.
fn query(url: &str) -> Vec<(String, String)> {
    let url: reqwest::Url = url.parse().unwrap();
    url.query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect()
}

fn get<'a>(query: &'a [(String, String)], name: &str) -> &'a str {
    query.iter().find(|(k, _)| k == name).map_or("", |(_, v)| v)
}

impl Fixture {
    /// Starts a login. Returns the cookie and the state.
    async fn start(&self, registration: &str) -> (String, String) {
        let path = format!("/oauth2/authorization/{registration}");
        let answer = self.server.get(&path, &[]).await;
        assert_eq!(answer.status, 302, "{}", answer.body);
        let query = query(answer.header("location").unwrap());
        *self.provider.nonce.lock().unwrap() = json!(get(&query, "nonce"));
        let cookie = answer.cookie("KOMGA-SESSION").unwrap().to_string();
        (cookie, get(&query, "state").to_string())
    }

    async fn callback(&self, registration: &str, query: &str, cookie: &str) -> Answer {
        let path = format!("/login/oauth2/code/{registration}?{query}");
        self.server.get(&path, &[("cookie", cookie)]).await
    }

    /// Returns `ok`, or the error on the login page.
    async fn login(&self, registration: &str, scenario: Scenario) -> String {
        *self.provider.scenario.lock().unwrap() = scenario;
        let (cookie, state) = self.start(registration).await;
        let answer = self
            .callback(registration, &format!("code=c&state={state}"), &cookie)
            .await;
        let result = result(&answer);
        if result == "ok" {
            let session = answer.cookie("KOMGA-SESSION").unwrap();
            assert_ne!(session, cookie);
            let answer = self.server.get("/api/v2/users/me", &[("cookie", session)]).await;
            assert_eq!(answer.status, 200);
        }
        // the id from before the login is never the one of a user
        let answer = self.server.get("/api/v2/users/me", &[("cookie", &cookie)]).await;
        assert_eq!(answer.status, 401);
        result
    }
}

fn result(answer: &Answer) -> String {
    assert_eq!(answer.status, 302, "{}", answer.body);
    let location = answer.header("location").unwrap();
    if location == "http://komga/?server_redirect=Y" {
        return "ok".into();
    }
    let error = location.strip_prefix("http://komga/login?server_redirect=Y&error=");
    error.unwrap_or_else(|| panic!("{location}")).to_string()
}

#[tokio::test]
async fn authorization_requests() {
    let f = fixture(&[]).await;
    let get_query = async |registration: &str| {
        let path = format!("/oauth2/authorization/{registration}");
        let answer = f.server.get(&path, &[]).await;
        query(answer.header("location").unwrap())
    };
    let oidc = get_query("oidc").await;
    let names: Vec<_> = oidc.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        ["response_type", "client_id", "scope", "state", "redirect_uri", "nonce"]
    );
    assert_eq!(get(&oidc, "scope"), "openid email");
    assert_eq!(get(&oidc, "redirect_uri"), "http://komga/login/oauth2/code/oidc");
    assert_eq!((get(&oidc, "state").len(), get(&oidc, "nonce").len()), (44, 43));
    assert_ne!(get(&oidc, "state"), get(&get_query("oidc").await, "state"));

    // without a secret, PKCE is used
    let public = get_query("public").await;
    assert_eq!(get(&public, "code_challenge_method"), "S256");
    assert_eq!(f.login("public", Scenario::default()).await, "ok");
    let requests = f.provider.requests.lock().unwrap().clone();
    let (_, body) = requests.iter().rfind(|(path, _)| path == "/token").unwrap();
    let verifier = body.rsplit_once("&code_verifier=").unwrap().1;
    assert!(verifier.len() == 128 && !body.contains("client_secret"));

    let github = get_query("github").await;
    assert_eq!(get(&github, "nonce"), "");

    assert_eq!(f.server.get("/oauth2/authorization/unknown", &[]).await.status, 500);
    let providers = f.server.get("/api/v1/oauth2/providers", &[]).await.json();
    assert_eq!(providers[0], json!({"name": "My Provider", "registrationId": "oidc"}));
    // the discovery is only done once
    let discoveries = requests
        .iter()
        .filter(|(path, _)| path.starts_with("/.well-known"))
        .count();
    assert_eq!(discoveries, 2);
}

#[tokio::test]
async fn oidc_logins() {
    let f = fixture(&[]).await;
    let now = Utc::now().timestamp();
    let claims = |claims: Value| Scenario {
        claims,
        ..Scenario::default()
    };
    let user_info = |status, body| Scenario {
        user_info: Some((status, body)),
        ..Scenario::default()
    };
    let token = |status, body| Scenario {
        token: Some((status, body)),
        ..Scenario::default()
    };
    let algorithm = |name| Scenario {
        algorithm: Some(name),
        ..Scenario::default()
    };
    for (name, scenario, expected) in [
        ("valid", Scenario::default(), "ok"),
        ("case", claims(json!({"email": "USER@example.org"})), "ok"),
        ("no email", claims(json!({"email": null})), "ERR_1028"),
        ("not verified", claims(json!({"email_verified": false})), "ERR_1026"),
        (
            "unknown if verified",
            claims(json!({"email_verified": null})),
            "ERR_1027",
        ),
        ("unknown user", claims(json!({"email": "new@example.org"})), "ERR_1025"),
        ("nonce", claims(json!({"nonce": "x"})), "invalid_nonce"),
        ("no nonce", claims(json!({"nonce": null})), "invalid_nonce"),
        ("issuer", claims(json!({"iss": "http://evil"})), "invalid_id_token"),
        ("audience", claims(json!({"aud": "other"})), "invalid_id_token"),
        ("expired", claims(json!({"exp": now - 120})), "invalid_id_token"),
        ("not signed", algorithm("none"), "invalid_id_token"),
        ("algorithm", algorithm("HS256"), "invalid_id_token"),
        (
            "key",
            Scenario {
                wrong_key: true,
                ..Scenario::default()
            },
            "invalid_id_token",
        ),
        (
            "the ID token wins",
            user_info(200, json!({"sub": "sub", "email": "x@y.z"})),
            "ok",
        ),
        (
            "subject",
            user_info(200, json!({"sub": "other"})),
            "invalid_user_info_response",
        ),
        ("no subject", user_info(200, json!({})), "invalid_user_info_response"),
        ("user info", user_info(401, json!({})), "invalid_user_info_response"),
        ("code", token(400, json!({"error": "invalid_grant"})), "invalid_grant"),
        ("token", token(500, json!({})), "invalid_token_response"),
        (
            "no token",
            token(200, json!({"token_type": "Bearer"})),
            "invalid_id_token",
        ),
        (
            "type",
            token(200, json!({"token_type": "mac"})),
            "invalid_token_response",
        ),
    ] {
        assert_eq!(f.login("oidc", scenario).await, expected, "{name}");
    }
}

#[tokio::test]
async fn callbacks_are_only_valid_once_and_for_the_same_browser() {
    let f = fixture(&[]).await;
    let (cookie, state) = f.start("oidc").await;
    let valid = format!("code=c&state={state}");
    for (query, cookie, expected) in [
        (valid.as_str(), "", "authorization_request_not_found"),
        ("code=c&state=x", &cookie, "authorization_request_not_found"),
        ("code=c", &cookie, "invalid_request"),
        (&format!("state={state}"), &cookie, "invalid_request"),
        ("", &cookie, "invalid_request"),
        (&valid, &cookie, "ok"),
        (&valid, &cookie, "authorization_request_not_found"),
    ] {
        assert_eq!(result(&f.callback("oidc", query, cookie).await), expected, "{query}");
    }
    // the error of the provider is shown, but can't change the URL
    let (cookie, state) = f.start("oidc").await;
    let query = format!("error=access_denied%26a%0d%0a&state={state}");
    let answer = f.callback("oidc", &query, &cookie).await;
    assert_eq!(result(&answer), "access_denied%26a%0D%0A");
}

#[tokio::test]
async fn accounts_can_be_created() {
    let settings = [
        ("komga.oauth2-account-creation", "true"),
        ("komga.oidc-email-verification", "false"),
    ];
    let f = fixture(&settings).await;
    let scenario = Scenario {
        claims: json!({"email": "new@example.org", "email_verified": null}),
        ..Scenario::default()
    };
    for _ in 0..2 {
        assert_eq!(f.login("oidc", scenario.clone()).await, "ok");
    }
    let mut c = f.server.state.db.read().await.unwrap();
    let users = komga_user::find_all(&mut c).await.unwrap();
    assert_eq!(users.len(), 2);
    let user = users.iter().find(|u| u.email == "new@example.org").unwrap();
    assert_eq!(user.roles, [UserRole::FileDownload, UserRole::PageStreaming].into());
}

/// Ports `GithubOAuth2UserService.kt`.
#[tokio::test]
async fn github_logins() {
    let f = fixture(&[]).await;
    let email = |verified, primary| json!([{"email": "user@example.org", "verified": verified, "primary": primary}]);
    let scenario = |emails: Value, public: Value| Scenario {
        emails,
        user_info: Some((200, json!({"id": 1, "email": public}))),
        ..Scenario::default()
    };
    for (emails, public, expected) in [
        (json!([]), json!("user@example.org"), "ok"),
        (email(true, true), json!(null), "ok"),
        (email(false, true), json!(null), "ERR_1024"),
        (email(true, false), json!(null), "ERR_1024"),
        (json!({}), json!(null), "ERR_1024"),
    ] {
        assert_eq!(
            f.login("github", scenario(emails.clone(), public)).await,
            expected,
            "{emails}"
        );
    }
    let no_id = Scenario {
        user_info: Some((200, json!({"email": "user@example.org"}))),
        ..Scenario::default()
    };
    assert_eq!(f.login("github", no_id).await, "invalid_user_info_response");
}
