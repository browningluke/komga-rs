//! The behaviour of the server around the controllers. Expected values were recorded from the original server.
use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::middleware::from_fn_with_state;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use http_body_util::BodyExt;
use komga_core::config::Config;
use komga_core::model::{KomgaUser, UserRole};
use komga_server::state::AppState;
use komga_server::web::error::ApiError;
use komga_server::web::json::{JsonBody, ValidJson};
use komga_server::web::multipart::Upload;
use komga_server::web::negotiation::{JSON, OCTET_STREAM, produces};
use komga_server::web::params::Params;
use komga_server::web::request::RequestInfo;
use komga_server::web::response::{
    Resource, check_not_modified, download, not_modified, not_modified_headers, resource,
};
use komga_server::web::security::KomgaPrincipal;
use komga_server::web::validation::{Validate, Violations};
use komga_server::web::{filters, security};
use serde::Deserialize;
use std::path::Path;
use tempfile::TempDir;
use tower::ServiceExt;

const INDEX: &str = r#"<link href="/a.png"><script src="js/app.js"></script><script th:inline="javascript">base = /*[(${"'" + baseUrl + "'"})]*/ '/'</script>"#;

struct Server {
    router: Router,
    state: AppState,
    _directory: TempDir,
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

impl Server {
    /// `routes` replace the ones of the server.
    async fn new(settings: &[(&str, &str)], routes: Option<Router<AppState>>) -> Self {
        let directory = tempfile::tempdir().unwrap();
        for (path, content) in [
            ("index.html", INDEX),
            ("index-next.html", "next"),
            ("js/app.js", "0123456789"),
            ("css/a b.css", "x{}"),
            ("manifest.json", "{}"),
            ("swagger-ui/index.html", "swagger"),
            ("secret.txt", "secret"),
        ] {
            let path = directory.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, content).unwrap();
        }
        let databases = ["komga.database.file", "komga.tasks-db.file", "komga.sessions-db.file"];
        let databases = databases.map(|name| (name, ":memory:"));
        let config_dir = [("komga.config-dir", directory.path().to_str().unwrap())];
        let variables = databases
            .iter()
            .chain(&config_dir)
            .chain(settings)
            .map(|(k, v)| (k.to_string(), v.to_string()));
        let config = Config::load_from(&[], variables, directory.path()).unwrap();
        let state = AppState::with_web_interfaces(config, directory.path().to_path_buf())
            .await
            .unwrap();
        let router = match routes {
            None => komga_server::app(state.clone()),
            Some(routes) => {
                let routes = routes
                    .layer(from_fn_with_state(state.clone(), security::authorize))
                    .with_state(state.clone());
                Router::new()
                    .fallback_service(routes)
                    .layer(from_fn_with_state(state.clone(), filters::filter))
            }
        };
        Server {
            router,
            state,
            _directory: directory,
        }
    }

    async fn send(&self, request: Request<Body>) -> Answer {
        let response = self.router.clone().oneshot(request).await.unwrap();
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
}

fn request(method: Method, path: &str, headers: &[(&str, &str)], body: impl Into<Body>) -> Request<Body> {
    let mut request = Request::builder().method(method).uri(path);
    if !headers.iter().any(|(name, _)| *name == "host") {
        request = request.header("host", "komga:25600");
    }
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    request.body(body.into()).unwrap()
}

fn with_roles(mut request: Request<Body>, roles: &[UserRole]) -> Request<Body> {
    let mut user = KomgaUser::new("user@example.org", "");
    user.roles = roles.iter().copied().collect();
    request.extensions_mut().insert(KomgaPrincipal::new(user));
    request
}

impl Answer {
    fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", |v| v.to_str().unwrap())
    }

    fn all(&self, name: &str) -> Vec<&str> {
        self.headers.get_all(name).iter().map(|v| v.to_str().unwrap()).collect()
    }

    /// The body, without the date.
    fn error(&self) -> String {
        let start = "{\"timestamp\":\"2026-12-25T11:06:39.401+00:00\",".len();
        assert!(self.body.starts_with("{\"timestamp\":\"20"), "{}", self.body);
        format!("{{{}", &self.body[start..])
    }
}

const CACHE_PRIVATE: &str = "max-age=0, must-revalidate, private";

#[tokio::test]
async fn unknown_paths() {
    let server = Server::new(&[], None).await;
    for path in [
        "/",
        "/nope",
        "/book/0DBTWY6S0KNX9",
        "/classic",
        "/classic/",
        "/classic/a/b",
        "/robots.txt",
    ] {
        let answer = server.get(path, &[("accept", "application/json")]).await;
        assert_eq!(answer.status, 200, "{path}");
        assert_eq!(answer.header("content-type"), "text/html;charset=UTF-8");
        assert!(answer.headers.get("cache-control").is_none() && answer.headers.get("vary").is_none());
        assert_eq!(
            answer.body,
            r#"<link href="/a.png"><script src="/js/app.js"></script><script>base = '/'</script>"#
        );
    }
    for path in ["/next", "/next/", "/next/x"] {
        assert_eq!(server.get(path, &[]).await.body, "next", "{path}");
    }

    let answer = server.send(request(Method::POST, "/nope", &[], "")).await;
    assert_eq!((answer.status.as_u16(), answer.header("allow")), (405, "GET"));
    assert_eq!(
        answer.error(),
        r#"{"status":405,"error":"Method Not Allowed","message":"Method 'POST' is not supported.","path":"/nope"}"#
    );
    let answer = server.send(request(Method::OPTIONS, "/nope", &[], "")).await;
    assert_eq!(
        (answer.status.as_u16(), answer.header("allow")),
        (200, "GET,HEAD,OPTIONS")
    );

    for path in ["/apifoo", "/API/nope"] {
        let answer = server.get(path, &[]).await;
        assert_eq!(answer.status, 404);
        let message =
            format!(r#"{{"status":404,"error":"Not Found","message":"No endpoint GET {path}.","path":"{path}"}}"#);
        assert_eq!(answer.error(), message);
    }
    for path in ["/api/v1/doesnotexist", "/opds/v2/doesnotexist", "/sse/v1/doesnotexist"] {
        let answer = server.send(with_roles(request(Method::GET, path, &[], ""), &[])).await;
        assert_eq!(answer.status, 404, "{path}");
        assert!(answer.headers.get("cache-control").is_none());
        assert_eq!(answer.header("x-frame-options"), "SAMEORIGIN");
    }
}

#[tokio::test]
async fn next_ui_can_be_the_default() {
    let server = Server::new(&[], None).await;
    let update = server.state.settings.update(|s| s.next_ui_as_default = true);
    update.await.unwrap();
    assert_eq!(server.get("/", &[]).await.body, "next");
    assert_ne!(server.get("/classic", &[]).await.body, "next");
}

#[tokio::test]
async fn users_are_needed_except_on_public_paths() {
    let server = Server::new(&[], None).await;
    for path in [
        "/api/nope",
        "/api/v1/releases",
        "/sse/v1/events",
        "/opds/v1.2/catalog",
        "/actuator/info",
    ] {
        let answer = server.get(path, &[]).await;
        assert_eq!(answer.status, 401, "{path}");
        assert_eq!(answer.header("www-authenticate"), "Basic realm=\"Realm\"");
        assert!(answer.headers.get("cache-control").is_none());
        let message = format!(r#"{{"status":401,"error":"Unauthorized","message":"Unauthorized","path":"{path}"}}"#);
        assert_eq!(answer.error(), message);
    }
    let answer = server
        .get("/api/v1/releases", &[("x-requested-with", "XMLHttpRequest")])
        .await;
    assert_eq!((answer.status.as_u16(), answer.body.as_str()), (401, ""));
    assert!(answer.headers.get("www-authenticate").is_none());
    assert!(answer.headers.get("cache-control").is_none());

    for path in ["/kobo/nope", "/koreader/nope"] {
        for request in [
            request(Method::GET, path, &[], ""),
            with_roles(request(Method::GET, path, &[], ""), &[UserRole::Admin]),
        ] {
            let answer = server.send(request).await;
            assert_eq!(
                (answer.status.as_u16(), answer.header("x-frame-options")),
                (403, "DENY"),
                "{path}"
            );
        }
    }

    // the handler checks the role
    let answer = server
        .send(with_roles(
            request(Method::GET, "/api/v1/releases", &[], ""),
            &[UserRole::PageStreaming],
        ))
        .await;
    assert_eq!(
        (answer.status.as_u16(), answer.header("cache-control")),
        (403, CACHE_PRIVATE)
    );
    assert_eq!(
        answer.error(),
        r#"{"status":403,"error":"Forbidden","message":"Forbidden","path":"/api/v1/releases"}"#
    );
}

#[tokio::test]
async fn ambiguous_paths_are_refused() {
    let server = Server::new(&[], None).await;
    for path in [
        "/x;a=b",
        "//x",
        "/a//b",
        "/api/v1/books/%25",
        "/css/../secret.txt",
        "/css/%2e%2e/secret.txt",
    ] {
        let answer = server.get(path, &[]).await;
        assert_eq!(answer.status, 400, "{path}");
        let message =
            format!(r#"{{"status":400,"error":"Bad Request","message":"No message available","path":"{path}"}}"#);
        assert_eq!(answer.error(), message);
    }
    let answer = server
        .send(request(Method::from_bytes(b"FOO").unwrap(), "/", &[], ""))
        .await;
    assert_eq!((answer.status.as_u16(), answer.body.as_str()), (400, ""));
}

#[tokio::test]
async fn static_files() {
    let server = Server::new(&[], None).await;
    let answer = server.get("/js/app.js", &[("accept", "application/json")]).await;
    assert_eq!((answer.status.as_u16(), answer.body.as_str()), (200, "0123456789"));
    assert_eq!(answer.header("cache-control"), "max-age=31536000, public");
    assert_eq!(answer.header("content-type"), "text/javascript");
    assert_eq!(answer.header("accept-ranges"), "bytes");
    assert_eq!(answer.header("content-length"), "10");
    let last_modified = answer.header("last-modified").to_string();

    let answer = server.get("/js/app.js", &[("if-modified-since", &last_modified)]).await;
    assert_eq!((answer.status.as_u16(), answer.body.as_str()), (304, ""));
    assert_eq!(answer.header("cache-control"), "max-age=31536000, public");
    assert_eq!(answer.header("last-modified"), last_modified);

    let answer = server.get("/js/app.js", &[("range", "bytes=2-4")]).await;
    assert_eq!((answer.status.as_u16(), answer.body.as_str()), (206, "234"));
    assert_eq!(answer.header("content-range"), "bytes 2-4/10");
    assert_eq!(answer.header("content-length"), "3");

    let answer = server.get("/js/app.js", &[("range", "bytes=99-")]).await;
    assert_eq!(
        (answer.status.as_u16(), answer.header("content-range")),
        (416, "bytes */10")
    );
    assert_eq!(answer.header("cache-control"), "max-age=31536000, public");
    assert_eq!(answer.header("content-disposition"), "inline;filename=f.txt");
    assert_eq!(
        answer.error(),
        r#"{"status":416,"error":"Requested range not satisfiable","message":"No message available","path":"/js/app.js"}"#
    );

    let answer = server.send(request(Method::HEAD, "/js/app.js", &[], "")).await;
    assert_eq!((answer.status.as_u16(), answer.header("content-length")), (200, "10"));
    let answer = server.send(request(Method::OPTIONS, "/js/app.js", &[], "")).await;
    assert_eq!(
        (answer.status.as_u16(), answer.header("allow")),
        (200, "GET,HEAD,OPTIONS")
    );
    let answer = server.send(request(Method::POST, "/js/app.js", &[], "")).await;
    assert_eq!((answer.status.as_u16(), answer.header("allow")), (405, "GET, HEAD"));

    assert_eq!(server.get("/css/a%20b.css", &[]).await.body, "x{}");
    let answer = server.get("/manifest.json", &[]).await;
    assert_eq!(answer.header("cache-control"), "no-store");
    assert_eq!(answer.header("content-type"), "application/json");
    let answer = server.get("/swagger-ui/index.html", &[]).await;
    assert_eq!((answer.body.as_str(), answer.header("cache-control")), ("swagger", ""));
    // a file which is not in the list is a path of the web interface
    assert!(server.get("/secret.txt", &[]).await.body.contains("<script"));

    for (path, name) in [
        ("/js/nope.js", "nope.js"),
        ("/js/", ""),
        ("/js", ""),
        ("/favicon.ico", "favicon.ico"),
        ("/swagger-ui/", "swagger-ui"),
        ("/swagger-ui/nope.js", "swagger-ui/nope.js"),
        ("/webjars/swagger-ui/index.html", "swagger-ui/index.html"),
    ] {
        let answer = server.get(path, &[]).await;
        let message =
            format!(r#"{{"status":404,"error":"Not Found","message":"No static resource {name}.","path":"{path}"}}"#);
        assert_eq!(answer.error(), message);
    }
}

#[tokio::test]
async fn openapi_and_swagger() {
    let server = Server::new(&[], None).await;
    let answer = server.get("/v3/api-docs", &[]).await;
    assert_eq!(answer.header("content-type"), "application/json");
    assert!(
        answer
            .body
            .starts_with(r#"{"openapi":"3.1.0","info":{"description":"Komga REST API."#)
    );
    assert!(
        answer
            .body
            .contains(r#""servers":[{"url":"http://komga:25600","description":"Generated server url"}]"#)
    );
    let answer = server.get("/v3/api-docs.yaml", &[]).await;
    assert_eq!(answer.header("content-type"), "application/vnd.oai.openapi");
    assert!(answer.body.starts_with("openapi: 3.1.0\ninfo:\n"));

    let proxy = [
        ("x-forwarded-prefix", "/a"),
        ("x-forwarded-proto", "https"),
        ("x-forwarded-host", "foo.com"),
    ];
    let answer = server.get("/v3/api-docs/swagger-config", &proxy).await;
    assert_eq!(
        answer.body,
        r#"{"configUrl":"/a/v3/api-docs/swagger-config","oauth2RedirectUrl":"https://foo.com/a/swagger-ui/oauth2-redirect.html","url":"/a/v3/api-docs","validatorUrl":""}"#
    );
    let answer = server.get("/swagger-ui.html", &proxy).await;
    assert_eq!(
        (answer.status.as_u16(), answer.header("location")),
        (302, "/a/swagger-ui/index.html")
    );
    let answer = server.get("/swagger-ui/swagger-initializer.js", &proxy).await;
    assert_eq!(answer.header("cache-control"), "no-store");
    assert!(answer.body.contains(r#""configUrl":"/a/v3/api-docs/swagger-config""#));
}

#[tokio::test]
async fn context_path() {
    let server = Server::new(&[("SERVER_SERVLET_CONTEXT_PATH", "/komga")], None).await;
    for path in ["/", "/komgafoo", "/nope", "/api/v1/claim"] {
        assert_eq!(server.get(path, &[]).await.status, 404, "{path}");
    }
    let answer = server.get("/komga", &[]).await;
    assert_eq!(
        (answer.status.as_u16(), answer.header("location")),
        (302, "http://komga:25600/komga/")
    );
    // only a prefix of the whole path makes it an API, so this is the web interface
    for path in ["/komga/", "/komga/nope", "/komga/apifoo"] {
        assert_eq!(
            server.get(path, &[]).await.body,
            r#"<link href="/komga/a.png"><script src="/komga/js/app.js"></script><script>base = '/komga/'</script>"#,
            "{path}"
        );
    }
    let answer = server.get("/komga/api/nope", &[]).await;
    assert!(answer.error().ends_with(r#""path":"/komga/api/nope"}"#));
    assert_eq!(server.get("/komga/js/app.js", &[]).await.body, "0123456789");
    let answer = server.get("/komga/swagger-ui.html", &[]).await;
    assert_eq!(answer.header("location"), "/komga/swagger-ui/index.html");
    // the prefix of the proxy replaces the context path for links, but scripts use the original one
    let answer = server.get("/komga/", &[("x-forwarded-prefix", "/p")]).await;
    assert_eq!(
        answer.body,
        r#"<link href="/p/a.png"><script src="/p/js/app.js"></script><script>base = '/komga/'</script>"#
    );
}

// Routes to test what controllers use

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Creation {
    name: String,
    root: String,
}

impl Validate for Creation {
    fn validate(&self, violations: &mut Violations) {
        violations.not_blank("name", &self.name);
        violations.not_blank("root", &self.root);
    }
}

const LAST_MODIFIED: i64 = 1_798_194_292;

async fn page(method: Method, headers: HeaderMap) -> Response {
    let date = chrono::DateTime::from_timestamp(LAST_MODIFIED, 0).unwrap();
    if check_not_modified(&method, &headers, date) {
        return not_modified(date);
    }
    (
        [(header::CONTENT_TYPE, "image/png")],
        not_modified_headers(date),
        "image",
    )
        .into_response()
}

async fn file(State(state): State<AppState>) -> Result<Response, ApiError> {
    let path = state.web_interfaces.directory.join("js/app.js");
    download(&path, "Éclair 01.cbz", Some("application/zip")).await
}

async fn upload(mut upload: Upload) -> Result<String, ApiError> {
    let file = upload.file("file")?;
    let selected = upload.params.bool("selected", true)?;
    Ok(format!("{} {} {selected}", file.name, file.bytes.len()))
}

fn controllers() -> Router<AppState> {
    let json = Router::new()
        .route(
            "/api/v1/claim",
            get(|| async { Json(serde_json::json!({"isClaimed": true})) }).post(|| async {}),
        )
        .route(
            "/api/v1/libraries",
            post(|ValidJson(body): ValidJson<Creation>| async { body.name }),
        )
        .route(
            "/api/v1/any",
            axum::routing::patch(|JsonBody(body): JsonBody<serde_json::Value>| async { Json(body) }),
        )
        .route("/api/v1/upload", post(upload))
        .route(
            "/api/v1/missing",
            get(|| async { ApiError::from(StatusCode::NOT_FOUND) }),
        )
        .route(
            "/api/v1/conflict",
            get(|| async { ApiError::new(StatusCode::CONFLICT, "<b>") }),
        )
        .route("/api/v1/panic", get(|| async { ApiError::internal("password=secret") }))
        .route(
            "/api/v3/missing",
            get(|| async { ApiError::from(StatusCode::NOT_FOUND) }),
        )
        .route(
            "/api/v3/body",
            post(|ValidJson(body): ValidJson<Creation>| async { body.name }),
        )
        .route(
            "/api/v3/notable-entities",
            get(|params: Params| async move { params.bool("unpaged", false).map(|b| b.to_string()) }),
        );
    Router::new()
        .merge(produces(JSON, json))
        .merge(produces(
            OCTET_STREAM,
            Router::new().route("/api/v1/books/{id}/file", get(file)),
        ))
        .route("/opds/v2/books/{id}/file", get(file))
        .route("/api/v1/page", get(page))
        .route(
            "/api/v1/font",
            get(|headers: HeaderMap| async move {
                resource(&headers, HeaderMap::new(), Resource::Bytes("0123".into())).await
            }),
        )
        .route(
            "/kobo/{token}/url",
            get(|info: RequestInfo| async move { info.base_url() }),
        )
        .route("/url", get(|info: RequestInfo| async move { info.base_url() }))
}

fn admin(method: Method, path: &str, headers: &[(&str, &str)], body: impl Into<Body>) -> Request<Body> {
    with_roles(
        request(method, path, headers, body),
        &[UserRole::Admin, UserRole::KoboSync],
    )
}

#[tokio::test]
async fn headers_and_etags() {
    let server = Server::new(&[], Some(controllers())).await;
    let answer = server.get("/api/v1/claim", &[]).await;
    assert_eq!(answer.body, r#"{"isClaimed":true}"#);
    let etag = "\"0c1925f40ed80f7eef8eda0eb7bb03e58\"";
    for (name, value) in [
        ("cache-control", CACHE_PRIVATE),
        ("etag", etag),
        ("content-type", "application/json"),
        ("content-length", "18"),
        ("x-content-type-options", "nosniff"),
        ("x-xss-protection", "0"),
        ("x-frame-options", "SAMEORIGIN"),
        ("strict-transport-security", ""),
    ] {
        assert_eq!(answer.header(name), value, "{name}");
    }
    let vary = [
        "Origin",
        "Access-Control-Request-Method",
        "Access-Control-Request-Headers",
    ];
    assert_eq!(answer.all("vary"), vary);

    for tag in [etag, &format!("W/{etag}"), &format!("\"a\", {etag}")] {
        let answer = server.get("/api/v1/claim", &[("if-none-match", tag)]).await;
        assert_eq!((answer.status.as_u16(), answer.body.as_str()), (304, ""), "{tag}");
        assert_eq!(
            (answer.header("etag"), answer.header("cache-control")),
            (etag, CACHE_PRIVATE)
        );
        assert_eq!(answer.header("content-type"), "");
    }
    assert_eq!(server.get("/api/v1/claim", &[("if-none-match", "*")]).await.status, 200);
    let answer = server
        .send(request(Method::HEAD, "/api/v1/claim", &[("if-none-match", etag)], ""))
        .await;
    assert_eq!((answer.status.as_u16(), answer.header("etag")), (200, ""));
    assert_eq!(answer.header("content-length"), "18");

    let answer = server.get("/api/v1/claim", &[("x-forwarded-proto", "https")]).await;
    assert_eq!(
        answer.header("strict-transport-security"),
        "max-age=31536000 ; includeSubDomains"
    );

    let answer = server.send(request(Method::OPTIONS, "/api/v1/claim", &[], "")).await;
    assert_eq!(
        (answer.status.as_u16(), answer.header("allow")),
        (200, "GET,HEAD,POST,OPTIONS")
    );
    assert_eq!(answer.header("cache-control"), CACHE_PRIVATE);
    let answer = server.send(request(Method::DELETE, "/api/v1/claim", &[], "")).await;
    assert_eq!((answer.status.as_u16(), answer.header("allow")), (405, "GET, POST"));
    assert_eq!(answer.header("cache-control"), "");
}

#[tokio::test]
async fn conditional_pages() {
    let server = Server::new(&[], Some(controllers())).await;
    let date = "Fri, 25 Dec 2026 10:24:52 GMT";
    let answer = server.send(admin(Method::GET, "/api/v1/page", &[], "")).await;
    assert_eq!((answer.status.as_u16(), answer.header("last-modified")), (200, date));
    // one from the interceptor and one from the handler
    assert_eq!(answer.all("cache-control"), [CACHE_PRIVATE, CACHE_PRIVATE]);
    assert_eq!(answer.header("etag"), "\"078805a221a988e79ef3f42d7c5bfd418\"");
    let answer = server
        .send(admin(Method::GET, "/api/v1/page", &[("if-modified-since", date)], ""))
        .await;
    assert_eq!(
        (
            answer.status.as_u16(),
            answer.header("last-modified"),
            answer.header("etag")
        ),
        (304, date, "")
    );
}

#[tokio::test]
async fn downloads_are_streamed() {
    let server = Server::new(&[], Some(controllers())).await;
    for path in ["/api/v1/books/1/file", "/opds/v2/books/1/file"] {
        let answer = server
            .send(admin(Method::GET, path, &[("range", "bytes=0-1")], ""))
            .await;
        assert_eq!((answer.status.as_u16(), answer.body.as_str()), (200, "0123456789"));
        assert_eq!(answer.header("etag"), "");
        assert_eq!(answer.header("content-length"), "10");
        assert_eq!(answer.header("content-type"), "application/zip");
        assert_eq!(
            answer.header("content-disposition"),
            "attachment; filename=\"=?UTF-8?Q?=C3=89clair_01.cbz?=\"; filename*=UTF-8''%C3%89clair%2001.cbz"
        );
    }
    let answer = server
        .send(admin(Method::GET, "/api/v1/font", &[("range", "bytes=1-2")], ""))
        .await;
    assert_eq!((answer.status.as_u16(), answer.body.as_str()), (206, "12"));
    let error = download(Path::new("/nope"), "x", None).await.unwrap_err();
    assert_eq!(
        (error.status().as_u16(), error.message()),
        (404, "File not found, it may have moved")
    );
}

#[tokio::test]
async fn error_formats() {
    let server = Server::new(&[], Some(controllers())).await;
    let get = async |path: &str, accept: &str| server.send(admin(Method::GET, path, &[("accept", accept)], "")).await;
    let json = r#"{"status":404,"error":"Not Found","message":"404 NOT_FOUND","path":"/api/v1/missing"}"#;
    for (accept, content_type) in [
        ("*/*", "application/json"),
        ("application/json, text/plain, */*", "application/json"),
        ("application/*", "application/json"),
    ] {
        let answer = get("/api/v1/missing", accept).await;
        assert_eq!(
            (answer.header("content-type"), answer.error().as_str()),
            (content_type, json),
            "{accept}"
        );
        assert_eq!(answer.header("cache-control"), CACHE_PRIVATE);
    }
    let answer = get(
        "/api/v1/conflict",
        "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
    )
    .await;
    assert_eq!(
        (answer.status.as_u16(), answer.header("content-type")),
        (409, "text/html;charset=UTF-8")
    );
    assert!(
        answer
            .body
            .starts_with("<html><body><h1>Whitelabel Error Page</h1><p>This application has no")
    );
    assert!(answer.body.ends_with(
        "<div>There was an unexpected error (type=Conflict, status=409).</div><div>&lt;b&gt;</div></body></html>"
    ));

    let not_acceptable = "Acceptable representations: [application/json].";
    let answer = get("/api/v1/missing", "application/problem+json").await;
    assert_eq!(
        (answer.status.as_u16(), answer.header("accept")),
        (406, "application/json")
    );
    assert_eq!(answer.header("content-type"), "application/problem+json");
    assert_eq!(answer.header("cache-control"), "");
    assert!(answer.body.contains(not_acceptable));
    let answer = get("/api/v1/missing", "application/xml").await;
    assert_eq!(answer.header("content-type"), "application/xml;charset=UTF-8");
    assert!(answer.body.starts_with("<Map><timestamp>") && answer.body.contains(not_acceptable));
    for accept in ["text/plain", "foo"] {
        let answer = get("/api/v1/missing", accept).await;
        assert_eq!((answer.status.as_u16(), answer.body.as_str()), (406, ""), "{accept}");
    }

    let answer = get("/api/v1/panic", "*/*").await;
    assert_eq!(answer.status, 500);
    assert!(!answer.body.contains("secret"));
}

#[tokio::test]
async fn problem_details() {
    let server = Server::new(&[], Some(controllers())).await;
    let answer = server
        .send(admin(Method::GET, "/api/v3/notable-entities?unpaged=xx", &[], ""))
        .await;
    assert_eq!(
        (answer.status.as_u16(), answer.header("content-type")),
        (400, "application/problem+json")
    );
    assert_eq!(
        answer.body,
        r#"{"type":"about:blank","title":"Bad Request","status":400,"detail":"Failed to convert 'unpaged' with value: 'xx'","instance":"/api/v3/notable-entities"}"#
    );
    let headers = [("content-type", "application/json")];
    let body = r#"{"name":" ","root":"x"}"#;
    let answer = server.send(admin(Method::POST, "/api/v3/body", &headers, body)).await;
    assert_eq!(answer.header("content-type"), "application/problem+json");
    assert_eq!(
        answer.body,
        r#"{"type":"about:blank","title":"Bad Request","status":400,"detail":"Invalid request content.","instance":"/api/v3/body","violations":[{"field":"name","message":"must not be blank"}]}"#
    );
    let answer = server.send(admin(Method::GET, "/api/v3/missing", &[], "")).await;
    assert_eq!(
        answer.body,
        r#"{"type":"about:blank","title":"Not Found","status":404,"instance":"/api/v3/missing"}"#
    );
    // the method is checked before the controller is known
    let answer = server
        .send(admin(Method::POST, "/api/v3/notable-entities", &[], ""))
        .await;
    assert_eq!(answer.header("content-type"), "application/json");
}

#[tokio::test]
async fn bodies() {
    let server = Server::new(&[], Some(controllers())).await;
    let send = async |content_type: &str, body: &'static str| {
        server
            .send(admin(
                Method::POST,
                "/api/v1/libraries",
                &[("content-type", content_type)],
                body,
            ))
            .await
    };
    assert_eq!(
        send("application/json", r#"{"NAME":"a","root":"b","x":1}"#).await.body,
        "a"
    );
    assert_eq!(
        send("application/foo+json;charset=utf-8", r#"{"name":"a","root":"b"}"#)
            .await
            .body,
        "a"
    );
    let answer = send("application/json", r#"{"name":" ","root":""}"#).await;
    assert_eq!(
        (answer.status.as_u16(), answer.header("content-type")),
        (400, "application/json")
    );
    assert_eq!(
        answer.body,
        r#"{"violations":[{"fieldName":"name","message":"must not be blank"},{"fieldName":"root","message":"must not be blank"}]}"#
    );
    let answer = send("application/json", r#"{"name":" "}"#).await;
    assert!(
        answer.error().contains(r#""message":"JSON parse error: "#),
        "{}",
        answer.body
    );
    let answer = send("text/plain", "x").await;
    assert_eq!(
        (answer.status.as_u16(), answer.header("cache-control")),
        (415, CACHE_PRIVATE)
    );
    assert!(answer.body.contains("Content-Type 'text/plain' is not supported."));
    assert!(!answer.header("accept").is_empty());
    // without a type, only a body is refused
    let answer = server.send(admin(Method::PATCH, "/api/v1/any", &[], "")).await;
    assert_eq!(answer.status, 400);
    assert!(answer.body.contains("Required request body is missing"));
    let answer = server.send(admin(Method::PATCH, "/api/v1/any", &[], "{}")).await;
    assert!(
        answer
            .body
            .contains("Content-Type 'application/octet-stream' is not supported.")
    );
    assert!(!answer.header("accept-patch").is_empty());
}

#[tokio::test]
async fn uploads() {
    let settings = [
        ("SPRING_SERVLET_MULTIPART_MAXFILESIZE", "10B"),
        ("SPRING_SERVLET_MULTIPART_MAXREQUESTSIZE", "2KB"),
    ];
    let server = Server::new(&settings, Some(controllers())).await;
    let send = async |parts: &[(&str, &str)]| {
        let mut body = String::new();
        for (disposition, content) in parts {
            body += &format!("--b\r\nContent-Disposition: form-data; {disposition}\r\n\r\n{content}\r\n");
        }
        body += "--b--\r\n";
        let headers = [("content-type", "multipart/form-data; boundary=b")];
        server.send(admin(Method::POST, "/api/v1/upload", &headers, body)).await
    };
    let file = "name=\"file\"; filename=\"a.png\"";
    assert_eq!(send(&[(file, "0123456789")]).await.body, "a.png 10 true");
    assert_eq!(
        send(&[(file, "x"), ("name=\"selected\"", "false")]).await.body,
        "a.png 1 false"
    );
    let answer = send(&[(file, "x"), ("name=\"selected\"", "zz")]).await;
    assert!(
        answer
            .body
            .contains("required type 'boolean'; Invalid boolean value [zz]")
    );
    let answer = send(&[("name=\"file\"", "abc")]).await;
    assert!(answer.body.contains("Required part 'file' is not present."));

    let large = "x".repeat(3000);
    for parts in [&[(file, "0123456789a")][..], &[("name=\"other\"", large.as_str())]] {
        let answer = send(parts).await;
        assert_eq!(
            (answer.status.as_u16(), answer.header("content-type")),
            (413, "application/problem+json")
        );
        assert_eq!(answer.header("cache-control"), "");
        assert_eq!(
            answer.body,
            r#"{"type":"about:blank","title":"Payload Too Large","status":413,"detail":"Maximum upload size exceeded","instance":"/api/v1/upload"}"#
        );
    }

    let answer = server.send(admin(Method::POST, "/api/v1/upload", &[], "")).await;
    assert_eq!(
        (answer.status.as_u16(), answer.header("accept")),
        (415, "multipart/form-data")
    );
    assert!(answer.body.contains("Content-Type 'null' is not supported."));
    let headers = [("content-type", "multipart/form-data")];
    let answer = server.send(admin(Method::POST, "/api/v1/upload", &headers, "x")).await;
    assert_eq!(answer.status, 500);
    assert!(answer.body.contains("Failed to parse multipart servlet request"));
}

#[tokio::test]
async fn cors() {
    let origin = ("origin", "http://localhost:8081");
    let server = Server::new(&[("KOMGA_CORS_ALLOWEDORIGINS", origin.1)], Some(controllers())).await;
    let answer = server.get("/api/v1/claim", &[origin]).await;
    assert_eq!(answer.status, 200);
    assert_eq!(answer.header("access-control-allow-origin"), origin.1);
    assert_eq!(
        answer.header("access-control-expose-headers"),
        "Content-Disposition, X-Auth-Token"
    );
    assert_eq!(answer.header("access-control-allow-credentials"), "true");
    assert_eq!(answer.header("access-control-allow-methods"), "");

    let answer = server.get("/api/v1/claim", &[("origin", "http://evil")]).await;
    assert_eq!(
        (answer.status.as_u16(), answer.body.as_str()),
        (403, "Invalid CORS request")
    );
    assert_eq!(answer.header("content-type"), "");
    assert_eq!(answer.all("vary").len(), 3);
    // the same origin, directly and behind a proxy
    let answer = server.get("/api/v1/claim", &[("origin", "http://komga:25600")]).await;
    assert_eq!(
        (answer.status.as_u16(), answer.header("access-control-allow-origin")),
        (200, "")
    );
    let proxy = [
        ("origin", "https://foo.com"),
        ("x-forwarded-proto", "https"),
        ("x-forwarded-host", "foo.com"),
    ];
    assert_eq!(server.get("/api/v1/claim", &proxy).await.status, 200);
    // only APIs are checked
    assert_eq!(server.get("/url", &[("origin", "http://evil")]).await.status, 200);

    let preflight = async |server: &Server, origin: &str, method: &str| {
        let headers = [
            ("origin", origin),
            ("access-control-request-method", method),
            ("access-control-request-headers", "x-foo, content-type"),
        ];
        // no user is needed
        server
            .send(request(Method::OPTIONS, "/api/v1/libraries", &headers, ""))
            .await
    };
    let answer = preflight(&server, origin.1, "PATCH").await;
    assert_eq!((answer.status.as_u16(), answer.body.as_str()), (200, ""));
    assert_eq!(
        answer.header("access-control-allow-methods"),
        "GET,HEAD,POST,PUT,PATCH,DELETE,OPTIONS,TRACE"
    );
    assert_eq!(answer.header("access-control-allow-headers"), "x-foo, content-type");
    assert_eq!(answer.header("access-control-max-age"), "1800");
    assert_eq!(preflight(&server, origin.1, "FOO").await.status, 403);
    let answer = preflight(&server, "http://evil", "GET").await;
    assert_eq!((answer.status.as_u16(), answer.header("content-length")), (403, ""));
    assert_eq!(answer.body, "Invalid CORS request");
    // it ends there even if there is nothing to allow
    let answer = preflight(&server, "http://komga:25600", "GET").await;
    assert_eq!(
        (answer.status.as_u16(), answer.header("access-control-allow-origin")),
        (200, "")
    );
    // the settings are not for other paths
    let headers = [origin, ("access-control-request-method", "GET")];
    assert_eq!(
        server.send(request(Method::OPTIONS, "/url", &headers, "")).await.status,
        403
    );

    // without settings, only preflight requests are refused
    let server = Server::new(&[], Some(controllers())).await;
    let answer = server.get("/api/v1/claim", &[origin]).await;
    assert_eq!(
        (answer.status.as_u16(), answer.header("access-control-allow-origin")),
        (200, "")
    );
    assert_eq!(preflight(&server, origin.1, "GET").await.status, 403);
}

#[tokio::test]
async fn urls_behind_a_proxy() {
    let server = Server::new(&[], Some(controllers())).await;
    let proxy = [
        ("x-forwarded-proto", "https"),
        ("x-forwarded-host", "foo.com"),
        ("x-forwarded-prefix", "/a"),
    ];
    assert_eq!(server.get("/url", &proxy).await.body, "https://foo.com/a");
    let answer = server.get("/url", &[("x-forwarded-port", "zz")]).await;
    assert_eq!((answer.status.as_u16(), answer.body.as_str()), (400, ""));

    // Kobo devices don't send the port
    let kobo = async |server: &Server, headers: &[(&str, &str)]| {
        server
            .send(admin(Method::GET, "/kobo/token/url", headers, ""))
            .await
            .body
    };
    assert_eq!(kobo(&server, &[("host", "komga")]).await, "http://komga:25600");
    assert_eq!(
        kobo(&server, &[("host", "komga"), ("x-forwarded-for", "1.2.3.4")]).await,
        "http://komga"
    );
    let update = server.state.settings.update(|s| s.kobo_port = Some(80));
    update.await.unwrap();
    assert_eq!(kobo(&server, &[("host", "komga:1")]).await, "http://komga");

    let server = Server::new(&[("SERVER_FORWARDHEADERSSTRATEGY", "none")], Some(controllers())).await;
    assert_eq!(server.get("/url", &proxy).await.body, "http://komga:25600");
}

#[tokio::test]
async fn headers_of_static_files_and_refused_requests() {
    let server = Server::new(&[], None).await;
    for path in ["/js/app.js", "/js/nope.js", "/manifest.json"] {
        assert_eq!(server.get(path, &[]).await.all("vary").len(), 3, "{path}");
    }
    let answer = server.send(request(Method::OPTIONS, "/js/nope.js", &[], "")).await;
    assert_eq!(answer.status, 404);
    // the router doesn't tell which methods exist
    let answer = server.send(request(Method::POST, "/api/v1/releases", &[], "")).await;
    assert_eq!((answer.status.as_u16(), answer.header("allow")), (401, ""));
    // images can't be used to download something else
    assert_eq!(server.get("/favicon.ico", &[]).await.header("content-disposition"), "");
}

#[tokio::test]
async fn trace_is_refused_like_tomcat_does() {
    let server = Server::new(&[], None).await;
    for path in ["/", "/api/v1/claim", "/api/v1/nope"] {
        let answer = server.send(request(Method::TRACE, path, &[], "")).await;
        assert_eq!(
            (answer.status.as_u16(), answer.header("allow")),
            (400, "HEAD, DELETE, POST, GET, OPTIONS, PUT")
        );
        assert_eq!(answer.body, "");
    }
}

#[tokio::test]
async fn changes_are_finished_when_the_client_leaves() {
    let server = Server::new(&[], None).await;
    // the response is never read, and the request is only started
    let headers = [("x-komga-email", "a@example.org"), ("x-komga-password", "password")];
    let claim = request(Method::POST, "/api/v1/claim", &headers, "");
    let response = server.router.clone().oneshot(claim);
    let started = tokio::time::timeout(std::time::Duration::from_millis(1), response).await;
    assert!(started.is_err(), "hashing a password needs more time");
    for _ in 0..500 {
        if server.get("/api/v1/claim", &[]).await.body == r#"{"isClaimed":true}"# {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the change was cancelled");
}
