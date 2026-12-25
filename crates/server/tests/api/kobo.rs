//! Ports `KoboControllerTest.kt`. The store is a fake one: nothing is sent to the real one.
use super::*;
use axum::Router;
use axum::extract::{Request as AxumRequest, State};
use axum::response::{IntoResponse, Response};
use komga_core::model::*;
use komga_db::dao;
use komga_db::dao::thumbnail::ThumbnailOwner;
use komga_service::{book_lifecycle, kobo, series_lifecycle};
use serde_json::json;
use std::sync::{Arc, Mutex};

const EPUB: &str = "application/epub+zip";
const TOKEN: &str = "x-kobo-synctoken";

/// What was sent to the store: the method and the address, the headers, and the body.
type Received = (String, HeaderMap, String);

/// The status, the headers, and the body.
type StoreAnswer = (u16, Vec<(&'static str, String)>, String);

struct Store {
    url: String,
    /// For all requests, until it is changed.
    answer: Mutex<StoreAnswer>,
    requests: Mutex<Vec<Received>>,
}

impl Store {
    async fn start() -> Arc<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let store = Arc::new(Store {
            url: format!("http://{}", listener.local_addr().unwrap()),
            answer: Mutex::new((200, vec![], String::new())),
            requests: Mutex::default(),
        });
        let router = Router::new().fallback(answer).with_state(store.clone());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        store
    }

    fn answers(&self, status: u16, headers: &[(&'static str, &str)], body: impl ToString) {
        let mut headers: Vec<_> = headers.iter().map(|(k, v)| (*k, v.to_string())).collect();
        if !headers.iter().any(|(k, _)| *k == "content-type") {
            headers.push(("content-type", "application/json".to_owned()));
        }
        *self.answer.lock().unwrap() = (status, headers, body.to_string());
    }

    fn received(&self) -> Vec<Received> {
        std::mem::take(&mut self.requests.lock().unwrap())
    }
}

async fn answer(State(store): State<Arc<Store>>, request: AxumRequest) -> Response {
    let (parts, body) = request.into_parts();
    let body = body.collect().await.unwrap().to_bytes();
    let received = (
        format!("{} {}", parts.method, parts.uri),
        parts.headers,
        String::from_utf8_lossy(&body).into_owned(),
    );
    store.requests.lock().unwrap().push(received);
    let (status, headers, body) = store.answer.lock().unwrap().clone();
    let mut response = (StatusCode::from_u16(status).unwrap(), body).into_response();
    for (name, value) in headers {
        response.headers_mut().insert(name, value.parse().unwrap());
    }
    response
}

struct Fixture {
    server: Server,
    store: Arc<Store>,
    user: KomgaUser,
    key: String,
    library: Library,
}

impl Fixture {
    async fn new(settings: &[(&str, &str)]) -> Self {
        let server = Server::new(settings).await;
        let store = Store::start().await;
        server.state.kobo_proxy.use_store(&store.url);
        let user = server
            .add_user("user@example.org", &[UserRole::KoboSync, UserRole::FileDownload])
            .await;
        let key = server.state.user_lifecycle.create_api_key(&user, "test").await.unwrap();
        let library = server.add_library("1", "library", "file:/library/").await;
        Fixture {
            server,
            store,
            user,
            key: key.unwrap().key,
            library,
        }
    }

    async fn use_proxy(&self, is_enabled: bool) {
        let settings = &self.server.state.settings;
        settings.update(|s| s.kobo_proxy = is_enabled).await.unwrap();
    }

    async fn call(&self, method: Method, path: &str, headers: &[(&str, &str)], body: &str) -> Answer {
        let path = format!("/kobo/{}{path}", self.key);
        self.server.send(request(method, &path, headers, body)).await
    }

    async fn get(&self, path: &str) -> Answer {
        self.call(Method::GET, path, &[], "").await
    }

    /// Books which can be synced. The files are in the directory of the server, and contain the name.
    async fn add_epubs(&self, name: &str, books: &[&str]) -> Vec<Book> {
        let directory = self.server._directory.path().join(name);
        std::fs::create_dir_all(&directory).unwrap();
        let date = "2020-01-31T10:00:00".parse().unwrap();
        let services = &self.server.state.services;
        let mut series = Series::new(name, format!("file:/{name}/"), date);
        series.library_id = self.library.id.clone();
        let series = series_lifecycle::create_series(services, &series).await.unwrap();
        let to_book = |name: &&str| {
            let path = directory.join(format!("{name}.epub"));
            std::fs::write(&path, name).unwrap();
            let mut book = Book::new(*name, komga_core::url::path_to_url(&path, false), date);
            book.library_id = self.library.id.clone();
            book.file_size = 5;
            book
        };
        let books: Vec<Book> = books.iter().map(to_book).collect();
        series_lifecycle::add_books(services, &series, books.clone())
            .await
            .unwrap();
        series_lifecycle::sort_books(services, &series).await.unwrap();
        for book in &books {
            self.edit_media(book, |_| {}).await;
        }
        let mut c = self.server.state.db.read().await.unwrap();
        let mut books = dao::book::find_all_by_series_id(&mut c, &series.id).await.unwrap();
        books.sort_by_key(|b| b.number);
        books
    }

    async fn edit_media(&self, book: &Book, change: impl FnOnce(&mut Media)) {
        let mut c = self.server.state.db.begin().await.unwrap();
        let mut media = dao::media::find_by_id(&mut c, &book.id).await.unwrap();
        media.status = MediaStatus::Ready;
        media.media_type = Some(EPUB.to_owned());
        change(&mut media);
        dao::media::update(&mut c, &media).await.unwrap();
        c.commit().await.unwrap();
    }

    async fn sync(&self, token: Option<&str>) -> Sync {
        let headers: Vec<_> = token.map(|t| (TOKEN, t)).into_iter().collect();
        let answer = self.call(Method::GET, "/v1/library/sync", &headers, "").await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
        Sync {
            items: answer.json().as_array().unwrap().clone(),
            should_continue: answer.header("x-kobo-sync") == Some("continue"),
            token: answer.header(TOKEN).unwrap().to_owned(),
        }
    }
}

struct Sync {
    items: Vec<Value>,
    should_continue: bool,
    token: String,
}

impl Sync {
    /// The type of each item, and the id of its book or read list.
    fn kinds(&self) -> Vec<(&str, &str)> {
        let kind = |item: &'static str, v: &Value, path: &str| v.pointer(path).map(|_| item);
        let of = |v: &'_ Value| {
            let kinds = [
                kind("NewEntitlement", v, "/NewEntitlement"),
                kind("ChangedEntitlement", v, "/ChangedEntitlement"),
                kind("ChangedProductMetadata", v, "/ChangedProductMetadata"),
                kind("ChangedReadingState", v, "/ChangedReadingState"),
                kind("NewTag", v, "/NewTag"),
                kind("ChangedTag", v, "/ChangedTag"),
                kind("DeletedTag", v, "/DeletedTag"),
            ];
            kinds.into_iter().flatten().next().unwrap_or("other")
        };
        let ids = [
            "/BookEntitlement/Id",
            "/EntitlementId",
            "/ReadingState/EntitlementId",
            "/Tag/Id",
        ];
        let id = |v: &'_ Value| -> usize { ids.iter().position(|p| v.pointer(p).is_some()).unwrap_or(0) };
        self.items
            .iter()
            .map(|v| {
                let kind = of(v);
                let inner = v.get(kind).unwrap_or(v);
                (
                    kind,
                    inner.pointer(ids[id(inner)]).and_then(Value::as_str).unwrap_or(""),
                )
            })
            .collect()
    }
}

#[tokio::test]
async fn given_user_when_syncing_for_the_first_time_then_books_are_synced() {
    let f = Fixture::new(&[("komga.kobo.sync-item-limit", "1")]).await;
    f.add_epubs("series1", &["1", "2"]).await;

    let first = f.sync(None).await;
    assert_eq!((first.items.len(), first.should_continue), (1, true));
    let token1 = kobo::from_base64(&first.token);
    assert!(token1.ongoing_sync_point_id.is_some() && token1.last_successful_sync_point_id.is_none());

    let second = f.sync(Some(&first.token)).await;
    assert_eq!((second.items.len(), second.should_continue), (1, false));
    let token2 = kobo::from_base64(&second.token);
    assert_eq!(token2.ongoing_sync_point_id, None);
    assert_eq!(token2.last_successful_sync_point_id, token1.ongoing_sync_point_id);
    assert_ne!(first.kinds(), second.kinds());
    // the store was not asked
    assert_eq!(f.store.received().len(), 0);
}

#[tokio::test]
async fn only_differences_are_sent_after_the_first_sync() {
    let f = Fixture::new(&[]).await;
    let books = f.add_epubs("series1", &["1", "2", "3", "4"]).await;
    let services = &f.server.state.services;
    for book in &books {
        let thumbnail = Thumbnail {
            selected: true,
            thumbnail: Some(vec![0]),
            ..Thumbnail::new(
                &book.id,
                ThumbnailType::Generated,
                "image/jpeg",
                Dimension { width: 1, height: 1 },
            )
        };
        let mut c = f.server.state.db.begin().await.unwrap();
        dao::thumbnail::insert(&mut c, ThumbnailOwner::Book, &thumbnail)
            .await
            .unwrap();
        c.commit().await.unwrap();
    }
    let first = f.sync(None).await;
    assert_eq!(first.items.len(), 4);
    let state = &first.items[0]["NewEntitlement"]["ReadingState"];
    assert_eq!(state["StatusInfo"]["Status"], "ReadyToRead");
    let nothing = f.sync(Some(&first.token)).await;
    assert_eq!((nothing.kinds(), nothing.should_continue), (vec![], false));

    let new = f.add_epubs("series2", &["5"]).await.remove(0);
    let mut changed = books[1].clone();
    changed.file_size = 100;
    let mut c = f.server.state.db.begin().await.unwrap();
    dao::book::update(&mut c, &changed).await.unwrap();
    c.commit().await.unwrap();
    book_lifecycle::soft_delete_many(services, vec![books[2].clone()])
        .await
        .unwrap();
    book_lifecycle::mark_read_progress_completed(services, &books[0].id, &f.user)
        .await
        .unwrap();
    let second = f.sync(Some(&nothing.token)).await;
    assert_eq!(
        second.kinds(),
        [
            ("NewEntitlement", new.id.as_str()),
            ("NewEntitlement", changed.id.as_str()),
            ("ChangedProductMetadata", changed.id.as_str()),
            ("ChangedEntitlement", books[2].id.as_str()),
            ("ChangedReadingState", books[0].id.as_str()),
            ("NewTag", SYNC_POINT_ON_DECK_ID),
        ]
    );
    let removed = &second.items[3]["ChangedEntitlement"];
    assert_eq!(removed["BookEntitlement"]["IsRemoved"], true);
    assert_eq!(removed["BookMetadata"]["Title"], books[2].id);
    assert_eq!(removed["ReadingState"], Value::Null);
    let read = &second.items[4]["ChangedReadingState"]["ReadingState"];
    assert_eq!(read["StatusInfo"]["Status"], "Finished");
    let tag = json!([{"RevisionId": changed.id, "Type": "ProductRevisionTagItem"}]);
    assert_eq!(second.items[5]["NewTag"]["Tag"]["Items"], tag);
    assert_eq!(f.sync(Some(&second.token)).await.kinds(), []);
    // the previous sync points were deleted
    let mut c = f.server.state.db.read().await.unwrap();
    let count = c.count(komga_db::sql::select_all("sync_point")).await.unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn sync_points_of_others_are_not_used() {
    let f = Fixture::new(&[]).await;
    f.add_epubs("series1", &["1"]).await;
    let first = f.sync(None).await;
    let other = f.server.add_user("other@example.org", &[UserRole::KoboSync]).await;
    let key = f.server.state.user_lifecycle.create_api_key(&other, "other").await;
    let path = format!("/kobo/{}/v1/library/sync", key.unwrap().unwrap().key);
    let answer = f.server.get(&path, &[(TOKEN, &first.token)]).await;
    // everything is new for them, and nothing changed for the first one
    assert_eq!(answer.json().as_array().unwrap().len(), 1);
    assert_eq!(f.sync(Some(&first.token)).await.items.len(), 0);
}

/// The original fails on such a book, and forgets the others.
#[tokio::test]
async fn books_deleted_during_a_sync_are_left_out() {
    let f = Fixture::new(&[("komga.kobo.sync-item-limit", "1")]).await;
    let books = f.add_epubs("series1", &["1", "2", "3"]).await;
    let first = f.sync(None).await;
    let sent = first.kinds()[0].1.to_owned();
    let mut left = books.into_iter().filter(|b| b.id != sent);
    let deleted = left.next().unwrap();
    book_lifecycle::delete_one(&f.server.state.services, deleted)
        .await
        .unwrap();
    let mut token = first.token;
    let mut found = vec![];
    loop {
        let next = f.sync(Some(&token)).await;
        found.extend(next.kinds().into_iter().map(|(_, id)| id.to_owned()));
        token = next.token;
        if !next.should_continue {
            break;
        }
    }
    assert_eq!(found, [left.next().unwrap().id]);
}

#[tokio::test]
async fn items_of_the_store_come_last() {
    let f = Fixture::new(&[("komga.kobo.sync-item-limit", "1")]).await;
    f.use_proxy(true).await;
    let books = f.add_epubs("series1", &["1", "2"]).await;

    // the store is only asked once all our books were sent
    let first = f.sync(Some("store.token")).await;
    assert!(first.should_continue);
    assert_eq!(f.store.received().len(), 0);

    let item = r#"[{"NewEntitlement": {"Big": 12345678901234567890123, "Float": 1.0E10}}]"#;
    let headers = [("x-kobo-synctoken", "store.token2"), ("x-kobo-sync", "Continue")];
    f.store.answers(200, &headers, item);
    let headers = [
        (TOKEN, first.token.as_str()),
        ("x-kobo-deviceid", "device"),
        ("authorization", "Bearer x"),
        ("cookie", "a=b"),
        ("x-forwarded-for", "10.0.0.1"),
    ];
    let answer = f
        .call(Method::GET, "/v1/library/sync?Filter=ALL&a=%20b", &headers, "")
        .await;
    // unchanged
    assert!(
        answer
            .body
            .contains(r#"{"Big": 12345678901234567890123, "Float": 1.0E10}"#)
    );
    assert_eq!(answer.json().as_array().unwrap().len(), 2);
    assert_eq!(answer.header("x-kobo-sync"), Some("continue"));
    let token = kobo::from_base64(answer.header(TOKEN).unwrap());
    assert_eq!(token.raw_kobo_sync_token, "store.token2");
    assert!(token.ongoing_sync_point_id.is_some() && token.last_successful_sync_point_id.is_none());
    let (target, sent, _) = f.store.received().remove(0);
    assert_eq!(target, "GET /v1/library/sync?Filter=ALL&a=%20b");
    assert_eq!(sent[TOKEN], "store.token");
    assert_eq!(sent["x-kobo-deviceid"], "device");
    assert_eq!(sent["authorization"], "Bearer x");
    assert!(!sent.contains_key("cookie") && !sent.contains_key("x-forwarded-for"));

    // the next page only has items of the store
    f.store.answers(200, &[("x-kobo-synctoken", "store.token3")], "[1, 2]");
    let last = f.sync(answer.header(TOKEN)).await;
    assert_eq!((last.items.len(), last.should_continue), (2, false));
    let token = kobo::from_base64(&last.token);
    assert_eq!(token.raw_kobo_sync_token, "store.token3");
    assert!(token.ongoing_sync_point_id.is_none() && token.last_successful_sync_point_id.is_some());
    assert_eq!(books.len(), 2);
}

#[tokio::test]
async fn our_books_are_synced_when_the_store_fails() {
    let f = Fixture::new(&[]).await;
    f.use_proxy(true).await;
    let mut token = "store.token".to_owned();
    let failures = [
        (500, "application/json", "[]"),
        (401, "application/json", "{}"),
        (200, "application/json", "{}"),
        (200, "application/json", "[1"),
        (200, "text/html", "<html>"),
    ];
    for (i, (status, content_type, body)) in failures.into_iter().enumerate() {
        f.add_epubs(&format!("series{i}"), &["book"]).await;
        let headers = [("content-type", content_type), ("x-kobo-synctoken", "store.lost")];
        f.store.answers(status, &headers, body);
        let sync = f.sync(Some(&token)).await;
        assert_eq!((sync.items.len(), sync.should_continue), (1, false), "{body}");
        token = sync.token;
        assert_eq!(kobo::from_base64(&token).raw_kobo_sync_token, "store.token");
    }
    assert_eq!(f.store.received().len(), failures.len());
}

#[tokio::test]
async fn unknown_paths_are_sent_to_the_store() {
    let f = Fixture::new(&[]).await;
    let types = [("content-type", "text/plain"), (TOKEN, "KOMGA.e30")];
    let answer = f.call(Method::POST, "/v1/analytics/event", &types, "a").await;
    assert_eq!((answer.status, answer.body.as_str()), (StatusCode::OK, "{}"));
    assert_eq!(answer.header("content-type"), Some("application/json;charset=utf-8"));
    assert_eq!(f.store.received().len(), 0);

    f.use_proxy(true).await;
    let headers = [("x-kobo-apitoken", "e30="), ("set-cookie", "a=b"), ("etag", "x")];
    f.store.answers(202, &headers, r#"{"a": 1}"#);
    let answer = f.call(Method::POST, "/v1/analytics/event?x=1", &types, "a").await;
    assert_eq!(
        (answer.status, answer.body.as_str()),
        (StatusCode::ACCEPTED, r#"{"a": 1}"#)
    );
    assert_eq!(answer.header("x-kobo-apitoken"), Some("e30="));
    assert!(answer.header("set-cookie").is_none() && answer.header("etag").is_none());
    let (target, sent, body) = f.store.received().remove(0);
    assert_eq!((target.as_str(), body.as_str()), ("POST /v1/analytics/event?x=1", "a"));
    assert_eq!(sent["content-type"], "text/plain");
    assert!(!sent.contains_key(TOKEN));

    f.store.answers(200, &[], "{}");
    f.call(Method::POST, "/v1/x", &[], "").await;
    assert_eq!(f.store.received().remove(0).1["content-length"], "0");

    // books which are not ours
    let state = r#"{"ReadingStates": []}"#;
    for (method, path, body) in [
        (Method::GET, "/v1/library/nope/metadata", ""),
        (Method::GET, "/v1/library/nope/state", ""),
        (Method::PUT, "/v1/library/nope/state", state),
        (Method::DELETE, "/v1/library/nope", ""),
    ] {
        f.store.answers(200, &[], "[]");
        let answer = f.call(method.clone(), path, &[], body).await;
        assert_eq!((answer.status, answer.body.as_str()), (StatusCode::OK, "[]"), "{path}");
        let (target, _, sent) = f.store.received().remove(0);
        assert_eq!((target, sent.as_str()), (format!("{method} {path}"), body));
        f.store.answers(404, &[], "{}");
        let answer = f.call(method, path, &[], body).await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND);
        assert_eq!(answer.json()["message"], "Not Found");
        f.store.received();
    }
    // ours stay here
    let book = f.add_epubs("series1", &["1"]).await.remove(0);
    for path in ["metadata", "state"] {
        let answer = f.get(&format!("/v1/library/{}/{path}", book.id)).await;
        assert_eq!(answer.json().as_array().unwrap().len(), 1);
    }
    assert_eq!(f.store.received().len(), 0);
}

#[tokio::test]
async fn devices_can_authenticate() {
    let f = Fixture::new(&[]).await;
    let login = async |body: &str| f.call(Method::POST, "/v1/auth/device", &[], body).await;
    f.store.answers(200, &[], r#"{"AccessToken":"store"}"#);
    let answer = login(r#"{"UserKey": "key"}"#).await.json();
    assert_eq!(
        (&answer["UserKey"], &answer["TokenType"]),
        (&json!("key"), &json!("Bearer"))
    );
    assert_eq!(answer["AccessToken"].as_str().unwrap().len(), 24);
    assert_eq!(login("{}").await.json()["UserKey"], "");
    assert_eq!(login("").await.status, StatusCode::BAD_REQUEST);

    f.use_proxy(true).await;
    assert_eq!(login("{}").await.body, r#"{"AccessToken":"store"}"#);
    f.store.answers(500, &[], "{}");
    assert_eq!(login("{}").await.json()["TokenType"], "Bearer");
}

#[tokio::test]
async fn given_kobo_proxy_is_enabled_when_requesting_cover_of_unknown_book_then_redirect_response_is_returned() {
    let f = Fixture::new(&[]).await;
    let path = "/v1/books/nonexistent/thumbnail/800/800/false/image.jpg";
    assert_eq!(f.get(path).await.status, StatusCode::NOT_FOUND);
    f.use_proxy(true).await;
    let expected = "https://cdn.kobo.com/book-images/nonexistent/800/800/false/image.jpg";
    for path in [path, "/v1/books/nonexistent/thumbnail/800/800/80/true/image.jpg"] {
        let answer = f.get(path).await;
        assert_eq!(answer.status, StatusCode::TEMPORARY_REDIRECT);
        assert_eq!(answer.header("location"), Some(expected));
    }
}

#[tokio::test]
async fn covers_are_jpeg() {
    let f = Fixture::new(&[]).await;
    let book = f.add_epubs("series1", &["1"]).await.remove(0);
    let thumbnail = Thumbnail {
        thumbnail: Some(fixtures::png()),
        ..Thumbnail::new(
            &book.id,
            ThumbnailType::UserUploaded,
            "image/png",
            Dimension { width: 30, height: 40 },
        )
    };
    let mut c = f.server.state.db.begin().await.unwrap();
    dao::thumbnail::insert(&mut c, ThumbnailOwner::Book, &thumbnail)
        .await
        .unwrap();
    c.commit().await.unwrap();
    let path = format!("/v1/books/{}/thumbnail/10/10/false/image.jpg", thumbnail.id);
    let cover = f.get(&path).await;
    assert_eq!(cover.header("content-type"), Some("image/jpeg"));
    assert!(cover.body.contains("JFIF"));
    // like any unknown path
    let json = f.call(Method::GET, &path, &[("accept", "application/json")], "").await;
    assert_eq!(json.body, "{}");
}

/// The address is the one of each client, also when they ask at the same time.
#[tokio::test]
async fn given_partial_host_header_when_getting_initialization_then_img_urls_are_correct() {
    let f = Fixture::new(&[]).await;
    let path = format!("/kobo/{}/v1/initialization", f.key);
    let forwarded = &[("x-forwarded-proto", "https"), ("x-forwarded-host", "demo.komga.org")][..];
    let get = async |host: &str, headers: &[(&str, &str)], expected: &str| {
        let mut request = request(Method::GET, &path, headers, "");
        request.headers_mut().insert("host", host.parse().unwrap());
        let answer = f.server.send(request).await;
        assert_eq!(answer.header("x-kobo-apitoken"), Some("e30="));
        let resources = &answer.json()["Resources"];
        assert_eq!(resources["image_host"], expected);
        let books = format!("{expected}/kobo/{}/v1/books/{{ImageId}}/thumbnail", f.key);
        assert_eq!(
            resources["image_url_template"],
            format!("{books}/{{Width}}/{{Height}}/false/image.jpg")
        );
        assert_eq!(
            resources["image_url_quality_template"],
            format!("{books}/{{Width}}/{{Height}}/{{Quality}}/{{IsGreyscale}}/image.jpg")
        );
        assert_eq!(resources["library_sync"], "https://storeapi.kobo.com/v1/library/sync");
    };
    for (kobo_port, port) in [(None, 25600), (Some(8085), 8085)] {
        let settings = &f.server.state.settings;
        settings.update(|s| s.kobo_port = kobo_port).await.unwrap();
        let (address, name) = (format!("http://127.0.0.1:{port}"), format!("http://localhost:{port}"));
        tokio::join!(
            get("127.0.0.1", &[], &address),
            get("localhost", &[], &name),
            get("127.0.0.1", forwarded, "https://demo.komga.org"),
        );
    }
}

#[tokio::test]
async fn resources_of_the_store_are_used_when_there_are_any() {
    let f = Fixture::new(&[]).await;
    f.use_proxy(true).await;
    let path = "/v1/initialization";
    f.store
        .answers(200, &[], r#"{"Resources": {"image_host": "x", "new": 1}}"#);
    let resources = f.get(path).await.json()["Resources"].clone();
    let names: Vec<_> = resources.as_object().unwrap().keys().collect();
    let expected = ["image_host", "new", "image_url_template", "image_url_quality_template"];
    assert_eq!(names, expected);
    assert_eq!(resources["image_host"], "http://komga:25600");

    for (status, body) in [(200, "{}"), (200, r#"{"Resources": null}"#), (500, "{}")] {
        f.store.answers(status, &[], body);
        assert!(f.get(path).await.json()["Resources"]["library_sync"].is_string());
    }
    // the device has to log in again
    f.store.answers(401, &[], "{}");
    assert_eq!(f.get(path).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn reading_states_are_exchanged() {
    let f = Fixture::new(&[]).await;
    let book = f.add_epubs("series1", &["1"]).await.remove(0);
    let position = |href: &str, position, progression, total_progression| R2Locator {
        href: href.to_owned(),
        media_type: "application/xhtml+xml".to_owned(),
        locations: Some(R2Location {
            progression: Some(progression),
            position: Some(position),
            total_progression: Some(total_progression),
            ..Default::default()
        }),
        ..Default::default()
    };
    f.edit_media(&book, |media| {
        media.page_count = 4;
        media.files = ["a.xhtml", "b.xhtml"]
            .map(|name| MediaFile {
                file_name: name.to_owned(),
                media_type: None,
                sub_type: None,
                file_size: None,
            })
            .into();
        media.extension = Some(MediaExtension::Epub(Box::new(MediaExtensionEpub {
            positions: vec![
                position("a.xhtml", 1, 0.0, 0.0),
                position("a.xhtml", 2, 0.5, 0.25),
                position("b.xhtml", 3, 0.0, 0.5),
                position("b.xhtml", 4, 0.5, 1.0),
            ],
            ..Default::default()
        })));
    })
    .await;
    let path = format!("/v1/library/{}/state", book.id);
    let state = f.get(&path).await.json();
    assert_eq!(state[0]["StatusInfo"]["Status"], "ReadyToRead");

    let update = async |date: &str, status: &str, bookmark: Value| {
        let mut bookmark = bookmark;
        bookmark["LastModified"] = date.into();
        let state = json!({"ReadingStates": [{"EntitlementId": book.id, "LastModified": date,
            "CurrentBookmark": bookmark, "Statistics": {"LastModified": date},
            "StatusInfo": {"LastModified": date, "Status": status}}]});
        f.call(Method::PUT, &path, &[], &state.to_string()).await
    };
    let span = json!({"Source": "a.xhtml", "Type": "KoboSpan", "Value": "kobo.3.1"});
    let bookmark = json!({"ContentSourceProgressPercent": 50, "ProgressPercent": 60, "Location": span});
    let answer = update("2024-06-02T00:00:00Z", "Reading", bookmark.clone()).await;
    let expected = json!({"RequestResult": "Success", "UpdateResults": [{"EntitlementId": book.id,
        "CurrentBookmarkResult": {"Result": "Success"}, "StatisticsResult": {"Result": "Ignored"},
        "StatusInfoResult": {"Result": "Success"}}]});
    assert_eq!(answer.json(), expected);
    let saved = f.get(&path).await.json();
    assert_eq!(saved[0]["StatusInfo"]["Status"], "Reading");
    let bookmark_saved = &saved[0]["CurrentBookmark"];
    assert_eq!(
        bookmark_saved["Location"],
        json!({"Value": "kobo.3.1", "Type": "KoboSpan", "Source": "a.xhtml"})
    );
    // the one of the position, not of the device
    assert_eq!(bookmark_saved["ProgressPercent"], 25.0);
    let mut c = f.server.state.db.read().await.unwrap();
    let progress = dao::read_progress::find_by_book_id_and_user_id_or_null(&mut c, &book.id, &f.user.id).await;
    assert_eq!(progress.unwrap().unwrap().device_name, "test");
    drop(c);

    // the newest one wins
    let old = update("2024-06-01T00:00:00Z", "Reading", bookmark.clone()).await;
    assert_eq!(
        (old.status, &old.json()["RequestResult"]),
        (StatusCode::OK, &json!("Failure"))
    );

    // the last position is used, whatever the device says
    let finished = update("2024-06-03T00:00:00Z", "Finished", bookmark).await;
    assert_eq!(finished.json()["RequestResult"], "Success");
    let saved = f.get(&path).await.json();
    assert_eq!(saved[0]["StatusInfo"]["Status"], "Finished");
    assert_eq!(saved[0]["CurrentBookmark"]["Location"]["Source"], "b.xhtml");

    let source = json!({"Source": "a.xhtml"});
    for bookmark in [
        json!({"Location": source}),
        json!({"ContentSourceProgressPercent": 1}),
        json!({}),
    ] {
        let answer = update("2024-06-04T00:00:00Z", "Reading", bookmark).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST);
    }
    for body in ["", "{}", r#"{"ReadingStates": []}"#, "{"] {
        let answer = f.call(Method::PUT, &path, &[], body).await;
        assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{body}");
    }
}

#[tokio::test]
async fn books_can_be_downloaded() {
    let f = Fixture::new(&[]).await;
    let books = f.add_epubs("séries", &["book 1", "book 2"]).await;
    f.edit_media(&books[1], |m| m.epub_is_kepub = true).await;
    let file = |book: &Book, query: &str| format!("/v1/books/{}/file/epub{query}", book.id);
    let url = async |book: &Book| {
        let metadata = f.get(&format!("/v1/library/{}/metadata", book.id)).await.json();
        let download = metadata[0]["DownloadUrls"][0].clone();
        let url = download["Url"].as_str().unwrap().to_owned();
        let query = url.split_once('?').unwrap().1.to_owned();
        assert_eq!(
            url,
            format!("http://komga:25600/kobo/{}{}?{query}", f.key, file(book, ""))
        );
        (download["Format"].clone(), download["Size"].clone(), query)
    };
    assert_eq!(
        url(&books[0]).await,
        (json!("EPUB3"), json!(5), "convert_kepub=false".into())
    );
    assert_eq!(
        url(&books[1]).await,
        (json!("KEPUB"), json!(5), "convert_kepub=false".into())
    );
    let original = f.get(&file(&books[0], "?convert_kepub=false")).await;
    assert_eq!(
        (original.body.as_str(), original.header("content-type")),
        ("book 1", Some(EPUB))
    );

    // a program which adds a line
    let program = f.server._directory.path().join("kepubify");
    std::fs::write(&program, "#!/bin/sh\ncp \"$1\" \"$3\"; echo kepub >> \"$3\"\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&program, PermissionsExt::from_mode(0o755)).unwrap();
    let settings = &f.server.state.settings;
    let program = program.to_str().unwrap().to_owned();
    settings.update(|s| s.kepubify_path = Some(program)).await.unwrap();
    let converter = &f.server.state.services.kepub_converter;
    while !converter.is_available() {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        url(&books[0]).await,
        (json!("KEPUB"), json!(5), "convert_kepub=true".into())
    );
    for _ in 0..2 {
        let converted = f.get(&file(&books[0], "?convert_kepub=true")).await;
        assert_eq!(
            (converted.status, converted.body.as_str()),
            (StatusCode::OK, "book 1kepub\n")
        );
        assert_eq!(converted.header("content-length"), Some("12"));
        let name = converted.header("content-disposition").unwrap();
        assert!(name.ends_with("filename*=UTF-8''book%201.kepub.epub"), "{name}");
        // the size is known now
        assert_eq!(url(&books[0]).await.1, 12);
    }
    let refused = f.get(&file(&books[1], "?convert_kepub=true")).await;
    assert_eq!(refused.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(
        f.get(&file(&books[0], "?convert_kepub=x")).await.status,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        f.get("/v1/books/x/file/epub?convert_kepub=true").await.status,
        StatusCode::NOT_FOUND
    );

    // fixed layouts are never converted
    f.edit_media(&books[0], |m| {
        m.extension = Some(MediaExtension::Epub(Box::new(MediaExtensionEpub {
            is_fixed_layout: true,
            ..Default::default()
        })));
    })
    .await;
    assert_eq!(
        url(&books[0]).await,
        (json!("EPUB3FL"), json!(5), "convert_kepub=false".into())
    );

    let mut user = f.user.clone();
    user.roles.shift_remove(&UserRole::FileDownload);
    let mut c = f.server.state.db.begin().await.unwrap();
    dao::komga_user::update(&mut c, &user).await.unwrap();
    c.commit().await.unwrap();
    for query in ["", "?convert_kepub=true"] {
        assert_eq!(f.get(&file(&books[0], query)).await.status, StatusCode::FORBIDDEN);
    }
}
