//! Ports the tests of the controllers, and of the security.
mod actuator;
mod authentication;
mod book;
mod claim;
mod client_settings;
mod content_restriction_checker;
mod file_system;
mod fixtures;
mod fonts;
mod kobo;
mod kosync;
mod library;
mod oauth2;
mod opds;
mod page_hash;
mod read_list;
mod referential;
mod series;
mod series_collection;
mod settings;
mod small_controllers;
mod transient_books;
mod user;

use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use http_body_util::BodyExt;
use komga_core::config::Config;
use komga_core::model::{KomgaUser, UserRole};
use komga_db::dao::komga_user;
use komga_server::state::AppState;
use komga_server::web::security::KomgaPrincipal;
use serde_json::Value;
use std::path::Path;
use tower::ServiceExt;

const PASSWORD: &str = "password";

/// Not in the database.
fn user(roles: &[UserRole]) -> KomgaUser {
    KomgaUser {
        roles: roles.iter().copied().collect(),
        ..KomgaUser::new("user@example.org", "")
    }
}

struct Server {
    state: AppState,
    /// For the search index.
    _directory: tempfile::TempDir,
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Server {
    async fn new(settings: &[(&str, &str)]) -> Self {
        let databases = ["komga.database.file", "komga.tasks-db.file", "komga.sessions-db.file"];
        let databases = databases.map(|name| (name, ":memory:"));
        let directory = tempfile::tempdir().unwrap();
        let config_dir = [("komga.config-dir", directory.path().to_str().unwrap())];
        let settings = databases.iter().chain(&config_dir).chain(settings);
        let settings = settings.map(|(k, v)| (k.to_string(), v.to_string()));
        let nowhere = Path::new("/nonexistent");
        let config = Config::load_from(&[], settings, nowhere).unwrap();
        let state = AppState::with_web_interfaces(config, nowhere.into()).await.unwrap();
        Server {
            state,
            _directory: directory,
        }
    }

    /// The password is [`PASSWORD`], with a hash which is fast.
    async fn add_user(&self, email: &str, roles: &[UserRole]) -> KomgaUser {
        let mut user = KomgaUser::new(email, bcrypt::hash(PASSWORD, 4).unwrap());
        user.roles = roles.iter().copied().collect();
        let mut c = self.state.db.begin().await.unwrap();
        komga_user::insert(&mut c, &user).await.unwrap();
        c.commit().await.unwrap();
        user
    }

    async fn find_user(&self, id: &str) -> Option<KomgaUser> {
        let mut c = self.state.db.read().await.unwrap();
        komga_user::find_by_id_or_null(&mut c, id).await.unwrap()
    }

    async fn send(&self, request: Request<Body>) -> Answer {
        let response = komga_server::app(self.state.clone()).oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let body = body.collect().await.unwrap().to_bytes();
        Answer {
            status: parts.status,
            headers: parts.headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        }
    }

    async fn get(&self, path: &str, headers: &[(&str, &str)]) -> Answer {
        self.send(request(Method::GET, path, headers, "")).await
    }

    /// Without the authentication, like `WithMockCustomUser`.
    async fn send_as(&self, user: &KomgaUser, method: Method, path: &str, body: &str) -> Answer {
        let headers = [("content-type", "application/json")];
        let mut request = request(method, path, &headers, body);
        request.extensions_mut().insert(KomgaPrincipal::new(user.clone()));
        self.send(request).await
    }
}

fn request(method: Method, path: &str, headers: &[(&str, &str)], body: &str) -> Request<Body> {
    let mut request = Request::builder().method(method).uri(path).header("host", "komga");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    request.body(Body::from(body.to_string())).unwrap()
}

fn basic(email: &str, password: &str) -> String {
    format!("Basic {}", BASE64_STANDARD.encode(format!("{email}:{password}")))
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(|v| v.to_str().unwrap())
    }

    fn set_cookies(&self) -> Vec<&str> {
        let values = self.headers.get_all("set-cookie").iter();
        values.map(|v| v.to_str().unwrap()).collect()
    }

    /// `name=value` of a cookie in the response, to send it back.
    fn cookie(&self, name: &str) -> Option<&str> {
        let mut cookies = self.set_cookies().into_iter();
        let cookie = cookies.find(|c| c.starts_with(&format!("{name}=")))?;
        cookie.split(';').next()
    }
}
