//! Ports `BookControllerTest.kt` and `BookControllerPageTest.kt`. Also has what the tests of series need.
use super::*;
use axum::body::Bytes;
use chrono::NaiveDateTime;
use komga_core::event::DomainEvent;
use komga_core::model::*;
use komga_core::task::TaskKind;
use komga_db::dao;
use komga_server::web::response::http_date;
use komga_service::{book_lifecycle, series_lifecycle};
use std::path::PathBuf;

pub const DEFAULT_ROLES: &[UserRole] = &[UserRole::PageStreaming, UserRole::FileDownload];

pub async fn add_library(server: &Server, name: &str) -> Library {
    let library = Library::new(name, format!("file:/{name}/"));
    let mut c = server.state.db.begin().await.unwrap();
    dao::library::insert(&mut c, &library).await.unwrap();
    c.commit().await.unwrap();
    library
}

/// Books have the name and the URL of `books`.
pub async fn add_series(server: &Server, library: &Library, name: &str, books: &[(&str, &str)]) -> (Series, Vec<Book>) {
    let date: NaiveDateTime = "2020-01-31T10:00:00".parse().unwrap();
    let mut series = Series::new(name, format!("file:/{name}/"), date);
    series.library_id = library.id.clone();
    let series = series_lifecycle::create_series(&server.state.services, &series)
        .await
        .unwrap();
    let to_book = |(name, url): &(&str, &str)| {
        let mut book = Book::new(*name, *url, date);
        book.library_id = library.id.clone();
        book
    };
    let books = books.iter().map(to_book).collect();
    series_lifecycle::add_books(&server.state.services, &series, books)
        .await
        .unwrap();
    series_lifecycle::sort_books(&server.state.services, &series)
        .await
        .unwrap();
    let mut c = server.state.db.read().await.unwrap();
    let books = dao::book::find_all_by_series_id(&mut c, &series.id).await.unwrap();
    (series, books)
}

pub async fn edit_series_metadata(server: &Server, series_id: &str, edit: impl FnOnce(&mut SeriesMetadata)) {
    let mut c = server.state.db.begin().await.unwrap();
    let mut metadata = dao::series_metadata::find_by_id(&mut c, series_id).await.unwrap();
    edit(&mut metadata);
    dao::series_metadata::update(&mut c, &metadata).await.unwrap();
    c.commit().await.unwrap();
}

async fn edit_book_metadata(server: &Server, book_id: &str, edit: impl FnOnce(&mut BookMetadata)) {
    let mut c = server.state.db.begin().await.unwrap();
    let mut metadata = dao::book_metadata::find_by_id(&mut c, book_id).await.unwrap();
    edit(&mut metadata);
    dao::book_metadata::update(&mut c, &metadata).await.unwrap();
    c.commit().await.unwrap();
}

async fn book_metadata(server: &Server, book_id: &str) -> BookMetadata {
    let mut c = server.state.db.read().await.unwrap();
    dao::book_metadata::find_by_id(&mut c, book_id).await.unwrap()
}

pub async fn edit_media(server: &Server, book_id: &str, edit: impl FnOnce(&mut Media)) {
    let mut c = server.state.db.begin().await.unwrap();
    let mut media = dao::media::find_by_id(&mut c, book_id).await.unwrap();
    edit(&mut media);
    dao::media::update(&mut c, &media).await.unwrap();
    c.commit().await.unwrap();
}

/// As if the book was analyzed, with 10 pages.
pub async fn set_ready(server: &Server, book_id: &str) {
    edit_media(server, book_id, |media| {
        media.status = MediaStatus::Ready;
        media.media_type = Some("application/zip".into());
        media.page_count = 10;
        media.pages = (1..=10).map(|n| page(&n.to_string())).collect();
    })
    .await;
}

fn page(name: &str) -> BookPage {
    BookPage {
        file_name: name.into(),
        media_type: "image/jpeg".into(),
        dimension: None,
        file_hash: String::new(),
        file_size: None,
    }
}

fn libraries(ids: &[&str]) -> KomgaUser {
    KomgaUser {
        shared_all_libraries: false,
        shared_libraries_ids: ids.iter().map(|id| id.to_string()).collect(),
        ..user(DEFAULT_ROLES)
    }
}

pub fn no_library() -> KomgaUser {
    libraries(&[])
}

pub fn restricted(age: Option<(i32, AllowExclude)>, allow: &[&str], exclude: &[&str]) -> KomgaUser {
    let age = age.map(|(age, restriction)| AgeRestriction { age, restriction });
    KomgaUser {
        restrictions: ContentRestrictions::new(age, allow.iter().copied(), exclude.iter().copied()),
        ..user(DEFAULT_ROLES)
    }
}

/// Users with restrictions, and which of the series made by [`add_restricted_series`] they can see.
pub fn restrictions() -> Vec<(KomgaUser, &'static [&'static str])> {
    use AllowExclude::{AllowOnly, Exclude};
    vec![
        (restricted(Some((10, AllowOnly)), &[], &[]), &["age10", "age5"]),
        (
            restricted(Some((10, Exclude)), &[], &[]),
            &["adult", "age5", "cute", "kids", "none"],
        ),
        (restricted(None, &["kids", "cute"], &[]), &["cute", "kids"]),
        (
            restricted(None, &[], &["kids", "cute"]),
            &["adult", "age10", "age15", "age5", "none", "teen16"],
        ),
        (
            restricted(Some((10, AllowOnly)), &["kids"], &["adult", "teen"]),
            &["age10", "age5", "kids"],
        ),
        (restricted(Some((16, Exclude)), &["teen"], &[]), &[]),
    ]
}

/// Each with one book which has the same name.
pub async fn add_restricted_series(server: &Server, library: &Library) -> Vec<(Series, Book)> {
    let mut all = vec![];
    for (name, age, labels) in [
        ("age5", Some(5), &[][..]),
        ("age10", Some(10), &[]),
        ("age15", Some(15), &[]),
        ("none", None, &[]),
        ("kids", None, &["kids"]),
        ("cute", None, &["cute", "other"]),
        ("adult", None, &["adult"]),
        ("teen16", Some(16), &["teen"]),
    ] {
        let (series, mut books) = add_series(server, library, name, &[(name, "file:/x.cbz")]).await;
        edit_series_metadata(server, &series.id, |m| {
            m.age_rating = age;
            m.sharing_labels = labels.iter().map(|l| l.to_string()).collect();
        })
        .await;
        all.push((series, books.remove(0)));
    }
    all
}

pub fn names(answer: &Answer) -> Vec<String> {
    assert_eq!(answer.status, 200, "{}", answer.body);
    let json = answer.json();
    let content = json["content"].as_array().unwrap().iter();
    content.map(|item| item["name"].as_str().unwrap().to_string()).collect()
}

/// A small archive with real images, and a file which is not one.
fn write_cbz(directory: &tempfile::TempDir, name: &str) -> PathBuf {
    let path = directory.path().join(name);
    let mut zip = komga_media::zip_file::ZipWriter::new(std::fs::File::create(&path).unwrap());
    zip.add("1.jpg", IMAGE).unwrap();
    zip.add("2.jpg", &b"not an image"[..]).unwrap();
    zip.add("big.jpg", IMAGE).unwrap();
    zip.finish().unwrap();
    path
}

const IMAGE: &[u8] = include_bytes!("../../../media/tests/fixtures/images/rgb420.jpg");

#[tokio::test]
async fn given_user_with_access_to_a_single_library_when_getting_books_then_only_gets_books_from_this_library() {
    let server = Server::new(&[]).await;
    let (library, other) = (add_library(&server, "1").await, add_library(&server, "other").await);
    add_series(&server, &library, "series", &[("1", "file:/1")]).await;
    add_series(&server, &other, "otherSeries", &[("2", "file:/2")]).await;
    let answer = server
        .send_as(&libraries(&[&library.id]), Method::GET, "/api/v1/books", "")
        .await;
    assert_eq!(names(&answer), ["1"]);
}

#[tokio::test]
async fn given_user_with_restrictions_when_getting_books_then_only_gets_books_that_satisfy_them() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    let all = add_restricted_series(&server, &library).await;
    for (user, expected) in restrictions() {
        for (series, book) in &all {
            let allowed = expected.contains(&series.name.as_str());
            let path = format!("/api/v1/books/{}", book.id);
            let answer = server.send_as(&user, Method::GET, &path, "").await;
            assert_eq!(
                answer.status,
                if allowed { 200 } else { 403 },
                "{} {:?}",
                series.name,
                user.restrictions
            );
        }
        let answer = server
            .send_as(&user, Method::GET, "/api/v1/books?sort=metadata.title", "")
            .await;
        assert_eq!(names(&answer), expected, "{:?}", user.restrictions);
    }
}

#[tokio::test]
async fn users_without_access_or_role_are_refused() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    let (_, books) = add_series(&server, &library, "series", &[("1", "file:/1")]).await;
    let base = format!("/api/v1/books/{}", books[0].id);
    for path in [
        "",
        "/thumbnail",
        "/file",
        "/pages",
        "/pages/1",
        "/pages/1/raw",
        "/pages/1/thumbnail",
        "/positions",
    ] {
        let answer = server
            .send_as(&no_library(), Method::GET, &format!("{base}{path}"), "")
            .await;
        assert_eq!(answer.status, 403, "{path}");
    }
    for path in ["/pages/1", "/pages/1/raw", "/file"] {
        let answer = server
            .send_as(&user(&[]), Method::GET, &format!("{base}{path}"), "")
            .await;
        assert_eq!(answer.status, 403, "{path}");
    }
    for (method, path, body) in [
        (Method::POST, "/analyze", ""),
        (Method::POST, "/metadata/refresh", ""),
        (Method::PATCH, "/metadata", "{}"),
        (Method::DELETE, "/file", ""),
        (Method::PUT, "/thumbnails/1/selected", ""),
        (Method::DELETE, "/thumbnails/1", ""),
    ] {
        let answer = server
            .send_as(&user(DEFAULT_ROLES), method, &format!("{base}{path}"), body)
            .await;
        assert_eq!(answer.status, 403, "{path}");
    }
    for (method, path, body) in [
        (Method::GET, "/api/v1/books/duplicates", ""),
        (Method::PATCH, "/api/v1/books/metadata", "{}"),
        (Method::PUT, "/api/v1/books/thumbnails", ""),
    ] {
        let answer = server.send_as(&user(DEFAULT_ROLES), method, path, body).await;
        assert_eq!(answer.status, 403, "{path}");
    }
}

#[tokio::test]
async fn names_of_other_endpoints_are_not_books() {
    let server = Server::new(&[]).await;
    for path in [
        "books/list",
        "books/metadata",
        "books/thumbnails",
        "books/import",
        "series/list",
    ] {
        let answer = server
            .send_as(&user(DEFAULT_ROLES), Method::GET, &format!("/api/v1/{path}"), "")
            .await;
        assert_eq!(answer.status, 404, "{path}");
    }
}

#[tokio::test]
async fn given_media_not_ready_when_getting_book_then_returns_not_found() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    let (_, books) = add_series(&server, &library, "series", &[("1", "file:/missing")]).await;
    let user = user(DEFAULT_ROLES);
    let get = async |path: &str| {
        let path = format!("/api/v1/books/{}{path}", books[0].id);
        server.send_as(&user, Method::GET, &path, "").await
    };
    assert_eq!(get("/thumbnail").await.status, 404);
    let answer = get("/file").await;
    assert_eq!(answer.status, 404);
    assert_eq!(answer.json()["message"], "File not found, it may have moved");
    for (status, message) in [
        (MediaStatus::Unknown, "Book has not been analyzed yet"),
        (MediaStatus::Outdated, "Book is outdated and must be re-analyzed"),
        (MediaStatus::Error, "Book analysis failed"),
        (MediaStatus::Unsupported, "Book format is not supported"),
    ] {
        edit_media(&server, &books[0].id, |media| media.status = status).await;
        let answer = get("/pages").await;
        assert_eq!(
            (answer.status.as_u16(), &answer.json()["message"]),
            (404, &Value::from(message))
        );
        assert_eq!(get("/pages/1").await.status, 404);
        assert_eq!(get("/pages/1/thumbnail").await.status, 404);
        assert_eq!(get("/manifest").await.status, 404);
    }
}

#[tokio::test]
async fn given_book_with_pages_when_getting_non_existent_page_then_returns_bad_request() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    let (_, books) = add_series(&server, &library, "series", &[("1", "file:/1")]).await;
    set_ready(&server, &books[0].id).await;
    for page in ["25", "-5", "0", "x", "2147483647?zero_based=true"] {
        let path = format!("/api/v1/books/{}/pages/{page}", books[0].id);
        let answer = server.send_as(&user(DEFAULT_ROLES), Method::GET, &path, "").await;
        assert_eq!(answer.status, 400, "{page}");
    }
}

#[tokio::test]
async fn pages_of_archives() {
    let server = Server::new(&[]).await;
    let directory = tempfile::tempdir().unwrap();
    let path = write_cbz(&directory, "a.cbz");
    let library = add_library(&server, "1").await;
    let url = format!("file:{}", path.display());
    let (_, books) = add_series(&server, &library, "series", &[("Été", &url)]).await;
    let services = &server.state.services;
    book_lifecycle::analyze_and_persist(services, &books[0]).await.unwrap();
    // the second one is not an image anymore
    edit_media(&server, &books[0].id, |media| {
        media.pages.insert(1, page("2.jpg"));
        media.pages.push(page("missing.jpg"));
        media.page_count = 4;
    })
    .await;
    let user = user(DEFAULT_ROLES);
    let get = async |path: &str| {
        let path = format!("/api/v1/books/{}/pages/{path}", books[0].id);
        server.send_as(&user, Method::GET, &path, "").await
    };
    let answer = get("1").await;
    assert_eq!(answer.status, 200);
    assert_eq!(answer.header("content-type"), Some("image/jpeg"));
    let disposition = "inline; filename=\"=?UTF-8?Q?=C3=89t=C3=A9-1.jpg?=\"; filename*=UTF-8''%C3%89t%C3%A9-1.jpg";
    assert_eq!(answer.header("content-disposition"), Some(disposition));
    let policy = "default-src 'none'; style-src 'unsafe-inline'; sandbox";
    assert_eq!(answer.header("content-security-policy"), Some(policy));
    assert_eq!(answer.headers.get_all("cache-control").iter().count(), 2);
    assert_eq!(get("0?zero_based=true").await.body, answer.body);

    assert_eq!(get("1?convert=png").await.header("content-type"), Some("image/png"));
    assert_eq!(get("1?convert=JPEG").await.body, answer.body);
    assert_eq!(get("1/thumbnail").await.header("content-type"), Some("image/jpeg"));
    let invalid = get("1?convert=webp").await;
    assert_eq!(invalid.status, 400);
    assert_eq!(invalid.json()["message"], "Invalid conversion format: webp");
    // only for PDF
    assert_eq!(get("1/raw").await.status, 400);

    // damaged pages are errors, and the server goes on
    assert_eq!(get("2").await.status, 200);
    for path in ["2?convert=png", "2/thumbnail", "4"] {
        assert_eq!(get(path).await.status, 500, "{path}");
    }
    std::fs::write(&path, b"PK\x03\x04 not an archive").unwrap();
    assert_eq!(get("1").await.status, 500);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(get("1").await.status, 404);
}

#[tokio::test]
async fn pages_of_pdf_can_be_images_or_documents() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/pdf/komga.pdf");
    let url = format!("file:{}", path.canonicalize().unwrap().display());
    let (_, books) = add_series(&server, &library, "series", &[("1", &url)]).await;
    let services = &server.state.services;
    book_lifecycle::analyze_and_persist(services, &books[0]).await.unwrap();
    for (accept, query, expected) in [
        ("*/*", "", "application/pdf"),
        ("application/pdf", "", "application/pdf"),
        ("application/pdf", "?contentNegotiation=false", "image/jpeg"),
        ("image/avif", "", "image/jpeg"),
    ] {
        let path = format!("/api/v1/books/{}/pages/1{query}", books[0].id);
        let mut request = request(Method::GET, &path, &[("accept", accept)], "");
        request
            .extensions_mut()
            .insert(KomgaPrincipal::new(user(DEFAULT_ROLES)));
        let answer = server.send(request).await;
        assert_eq!(
            (answer.status.as_u16(), answer.header("content-type")),
            (200, Some(expected)),
            "{accept}"
        );
    }
}

#[tokio::test]
async fn given_series_with_multiple_books_when_getting_siblings_then_it_is_returned_or_not_found() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    let books = [("1", "file:/1"), ("2", "file:/2"), ("3", "file:/3")];
    let (_, books) = add_series(&server, &library, "series", &books).await;
    for (index, previous, next) in [(0, None, Some("2")), (1, Some("1"), Some("3")), (2, Some("2"), None)] {
        for (path, expected) in [("previous", previous), ("next", next)] {
            let path = format!("/api/v1/books/{}/{path}", books[index].id);
            let answer = server.send_as(&user(DEFAULT_ROLES), Method::GET, &path, "").await;
            match expected {
                Some(name) => assert_eq!(answer.json()["name"], name),
                None => assert_eq!(answer.status, 404),
            }
        }
    }
}

#[tokio::test]
async fn only_administrators_can_see_the_full_url_of_books() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    let (series, books) = add_series(&server, &library, "series", &[("1", "file:/a/1.cbr")]).await;
    for (user, expected) in [(user(DEFAULT_ROLES), "1.cbr"), (user(&[UserRole::Admin]), "/a/1.cbr")] {
        for path in [
            "/api/v1/books",
            "/api/v1/books/latest",
            &format!("/api/v1/series/{}/books", series.id),
        ] {
            let answer = server.send_as(&user, Method::GET, path, "").await;
            assert_eq!(answer.json()["content"][0]["url"], expected, "{path}");
        }
        let path = format!("/api/v1/books/{}", books[0].id);
        assert_eq!(
            server.send_as(&user, Method::GET, &path, "").await.json()["url"],
            expected
        );
    }
}

pub fn thumbnail(owner_id: &str, content: &[u8]) -> Thumbnail {
    Thumbnail {
        thumbnail: Some(content.to_vec()),
        ..Thumbnail::new(
            owner_id,
            ThumbnailType::Generated,
            "",
            Dimension { width: 0, height: 0 },
        )
    }
}

#[tokio::test]
async fn given_request_with_cache_headers_when_getting_thumbnail_then_returns_304_until_it_changes() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    let (series, books) = add_series(&server, &library, "series", &[("1", "file:/1")]).await;
    let add = async |content: &[u8]| {
        let thumbnail = thumbnail(&books[0].id, content);
        let added =
            book_lifecycle::add_thumbnail_for_book(&server.state.services, thumbnail, MarkSelectedPreference::Yes);
        added.await.unwrap();
    };
    add(b"first").await;
    let get = async |path: &str, etag: &str| {
        let mut request = request(Method::GET, path, &[("if-none-match", etag)], "");
        request
            .extensions_mut()
            .insert(KomgaPrincipal::new(user(DEFAULT_ROLES)));
        server.send(request).await
    };
    // the one of a series is the one of its first book
    for path in [
        format!("/api/v1/books/{}/thumbnail", books[0].id),
        format!("/api/v1/series/{}/thumbnail", series.id),
    ] {
        add(b"first").await;
        let answer = get(&path, "").await;
        assert_eq!(
            (answer.status.as_u16(), answer.header("content-type")),
            (200, Some("image/jpeg"))
        );
        let etag = answer.header("etag").unwrap();
        assert_eq!(get(&path, etag).await.status, 304);
        add(b"second").await;
        let answer = get(&path, etag).await;
        assert_eq!((answer.status.as_u16(), answer.body.as_str()), (200, "second"));
    }
}

#[tokio::test]
async fn given_request_with_if_modified_since_when_getting_page_then_returns_304() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    let (_, books) = add_series(&server, &library, "series", &[("1", "file:/1")]).await;
    let mut c = server.state.db.read().await.unwrap();
    let media = dao::media::find_by_id(&mut c, &books[0].id).await.unwrap();
    drop(c);
    let date = http_date(komga_server::api::common_book::get_book_last_modified(&media));
    for path in [
        "/pages/1",
        "/pages/1/raw",
        "/pages/1/thumbnail",
        "/positions",
        "/resource/a.woff",
    ] {
        let path = format!("/api/v1/books/{}{path}", books[0].id);
        let mut request = request(Method::GET, &path, &[("if-modified-since", date.to_str().unwrap())], "");
        request
            .extensions_mut()
            .insert(KomgaPrincipal::new(user(DEFAULT_ROLES)));
        let answer = server.send(request).await;
        assert_eq!((answer.status.as_u16(), answer.body.as_str()), (304, ""), "{path}");
        assert_eq!(answer.header("last-modified"), date.to_str().ok());
    }
}

#[tokio::test]
async fn updates_of_metadata_are_validated() {
    let server = Server::new(&[]).await;
    let admin = user(&[UserRole::Admin]);
    let library = add_library(&server, "1").await;
    let (_, books) = add_series(&server, &library, "series", &[("1", "file:/1")]).await;
    for body in [
        r#"{"title":""}"#,
        r#"{"number":""}"#,
        r#"{"authors":"[{"name":""}]"}"#,
        // isbn 10, and an invalid check digit
        r#"{"isbn":"1617290459"}"#,
        r#"{"isbn":"978-123-456-789-6"}"#,
    ] {
        let answer = server
            .send_as(&admin, Method::PATCH, "/api/v1/books/1/metadata", body)
            .await;
        assert_eq!(answer.status, 400, "{body}");
        let batch = format!(r#"{{"{}":{body}}}"#, books[0].id);
        let answer = server
            .send_as(&admin, Method::PATCH, "/api/v1/books/metadata", &batch)
            .await;
        assert_eq!(answer.status, 400, "{body}");
    }
    let answer = server
        .send_as(&admin, Method::PATCH, "/api/v1/books/1/metadata", "{}")
        .await;
    assert_eq!(answer.status, 404);
    assert_eq!(book_metadata(&server, &books[0].id).await.title, "1");
}

#[tokio::test]
async fn given_valid_json_when_updating_metadata_then_fields_are_updated() {
    let server = Server::new(&[]).await;
    let admin = user(&[UserRole::Admin]);
    let library = add_library(&server, "1").await;
    let (series, books) = add_series(&server, &library, "series", &[("1", "file:/1")]).await;
    let mut events = server.state.events.subscribe();
    let body = r#"{"title":"newTitle","titleLock":true,"summary":"newSummary","summaryLock":true,"number":"newNumber",
        "numberLock":true,"numberSort":1.0,"numberSortLock":true,"releaseDate":"2020-01-01","releaseDateLock":true,
        "authors":[{"name":"newAuthor","role":"newAuthorRole"},{"name":"newAuthor2","role":"newAuthorRole2"}],
        "authorsLock":true,"tags":["tag"],"tagsLock":true,"isbn":"978-161-729-045-9abc xxxoefj","isbnLock":true}"#;
    let path = format!("/api/v1/books/{}/metadata", books[0].id);
    assert_eq!(server.send_as(&admin, Method::PATCH, &path, body).await.status, 204);
    let m = book_metadata(&server, &books[0].id).await;
    assert_eq!(
        (m.title.as_str(), m.summary.as_str(), m.number.as_str()),
        ("newTitle", "newSummary", "newNumber")
    );
    assert_eq!((m.number_sort, m.release_date), (1.0, "2020-01-01".parse().ok()));
    assert_eq!(
        m.authors,
        [
            Author::new("newAuthor", "newauthorrole"),
            Author::new("newAuthor2", "newauthorrole2")
        ]
    );
    assert!(m.tags.iter().eq(["tag"]) && m.isbn == "9781617290459");
    let locks = [
        m.title_lock,
        m.summary_lock,
        m.number_lock,
        m.number_sort_lock,
        m.release_date_lock,
    ];
    assert!(locks.iter().all(|l| *l) && m.authors_lock && m.tags_lock && m.isbn_lock);
    assert!(matches!(&*events.try_recv().unwrap(), DomainEvent::BookUpdated(b) if b.id == books[0].id));
    assert!(
        tasks(&server)
            .await
            .contains(&TaskKind::AggregateSeriesMetadata { series_id: series.id })
    );
}

#[tokio::test]
async fn null_unsets_fields_and_missing_fields_are_untouched() {
    let server = Server::new(&[]).await;
    let admin = user(&[UserRole::Admin]);
    let library = add_library(&server, "1").await;
    let (_, books) = add_series(&server, &library, "series", &[("1", "file:/1")]).await;
    edit_book_metadata(&server, &books[0].id, |m| {
        m.authors = vec![Author::new("Author", "role")];
        m.release_date = "2020-01-01".parse().ok();
        m.tags = ["tag".to_string()].into();
        m.summary = "summary".into();
        m.isbn = "9781617290459".into();
    })
    .await;
    let before = book_metadata(&server, &books[0].id).await;
    let path = format!("/api/v1/books/{}/metadata", books[0].id);
    assert_eq!(server.send_as(&admin, Method::PATCH, &path, "{}").await.status, 204);
    let same = BookMetadata {
        last_modified_date: before.last_modified_date,
        ..book_metadata(&server, &books[0].id).await
    };
    assert_eq!(same, before);

    // by batch, where unknown books are ignored
    let body = format!(
        r#"{{"nope":{{"title":"x"}},"{}":{{"summary":"","isbn":""}}}}"#,
        books[0].id
    );
    let answer = server
        .send_as(&admin, Method::PATCH, "/api/v1/books/metadata", &body)
        .await;
    assert_eq!(answer.status, 204);
    let blank = book_metadata(&server, &books[0].id).await;
    assert!(blank.summary.is_empty() && blank.isbn.is_empty() && !blank.tags.is_empty());

    let body = r#"{"authors":null,"releaseDate":null,"tags":null,"summary":null,"isbn":null}"#;
    assert_eq!(server.send_as(&admin, Method::PATCH, &path, body).await.status, 204);
    let unset = book_metadata(&server, &books[0].id).await;
    assert!(unset.authors.is_empty() && unset.release_date.is_none() && unset.tags.is_empty());
}

#[tokio::test]
async fn read_progress_of_a_book() {
    let server = Server::new(&[]).await;
    let (reader, other) = (
        server.add_user("reader@example.org", DEFAULT_ROLES).await,
        server.add_user("other@example.org", DEFAULT_ROLES).await,
    );
    for body in [r#"{"completed": false}"#, "{}", r#"{"page":0}"#] {
        let answer = server
            .send_as(&reader, Method::PATCH, "/api/v1/books/1/read-progress", body)
            .await;
        assert_eq!(answer.status, 400, "{body}");
    }
    let library = add_library(&server, "1").await;
    let (_, books) = add_series(&server, &library, "series", &[("1", "file:/1"), ("2", "file:/2")]).await;
    set_ready(&server, &books[0].id).await;
    let path = format!("/api/v1/books/{}", books[0].id);
    let progress_path = format!("{path}/read-progress");
    for (body, page, completed) in [
        (r#"{"page": 5}"#, 5, false),
        (r#"{"completed": true}"#, 10, true),
        (r#"{"page": 3, "completed": false}"#, 3, false),
        (r#"{"page": 3, "completed": true}"#, 10, true),
    ] {
        assert_eq!(
            server
                .send_as(&reader, Method::PATCH, &progress_path, body)
                .await
                .status,
            204
        );
        let progress = server.send_as(&reader, Method::GET, &path, "").await.json()["readProgress"].clone();
        assert_eq!(
            (&progress["page"], &progress["completed"]),
            (&page.into(), &completed.into())
        );
    }
    let answer = server
        .send_as(&reader, Method::PATCH, &progress_path, r#"{"page":11}"#)
        .await;
    assert_eq!(
        answer.json()["message"],
        "Page argument (11) must be within 1 and book page count (10)"
    );

    for user in [&reader, &other] {
        let answer = server.send_as(user, Method::GET, "/api/v1/books", "").await;
        assert_eq!(answer.json()["totalElements"], 2);
    }
    assert_eq!(
        server.send_as(&reader, Method::DELETE, &progress_path, "").await.status,
        204
    );
    let book = server.send_as(&reader, Method::GET, &path, "").await.json();
    assert!(book["readProgress"].is_null());
}

#[tokio::test]
async fn given_book_with_unicode_name_when_getting_book_file_then_attachment_name_is_correct() {
    let server = Server::new(&[]).await;
    let directory = tempfile::tempdir().unwrap();
    let path = write_cbz(&directory, "アキラ.cbz");
    let library = add_library(&server, "1").await;
    let url = komga_core::url::path_to_url(&path, false);
    let (_, books) = add_series(&server, &library, "series", &[("アキラ", &url)]).await;
    for name in ["", "/anything.cbz"] {
        let path = format!("/api/v1/books/{}/file{name}", books[0].id);
        let answer = server.send_as(&user(DEFAULT_ROLES), Method::GET, &path, "").await;
        assert_eq!(answer.status, 200);
        let disposition = answer.header("content-disposition").unwrap();
        assert!(disposition.contains("%E3%82%A2%E3%82%AD%E3%83%A9.cbz"), "{disposition}");
    }
}

#[tokio::test]
async fn posters_can_be_uploaded_selected_and_deleted() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    let (series, books) = add_series(&server, &library, "series", &[("1", "file:/1"), ("2", "file:/2")]).await;
    let services = &server.state.services;
    let generated = thumbnail(&books[0].id, b"generated");
    let generated = book_lifecycle::add_thumbnail_for_book(services, generated, MarkSelectedPreference::Yes);
    let generated = generated.await.unwrap();

    for base in [
        format!("/api/v1/books/{}", books[0].id),
        format!("/api/v1/series/{}", series.id),
    ] {
        let answer = upload(&server, &format!("{base}/thumbnails?selected=false"), IMAGE).await;
        assert_eq!(answer.status, 200, "{}", answer.body);
        let poster = answer.json();
        assert_eq!(
            (&poster["type"], &poster["selected"]),
            (&"USER_UPLOADED".into(), &false.into())
        );
        assert_eq!(
            (&poster["mediaType"], &poster["width"]),
            (&"image/jpeg".into(), &300.into())
        );
        let poster = format!("{base}/thumbnails/{}", poster["id"].as_str().unwrap());
        let admin = user(&[UserRole::Admin]);
        assert_eq!(
            server
                .send_as(&admin, Method::PUT, &format!("{poster}/selected"), "")
                .await
                .status,
            202
        );
        let list = server
            .send_as(&admin, Method::GET, &format!("{base}/thumbnails"), "")
            .await
            .json();
        let selected = list.as_array().unwrap().iter().filter(|t| t["selected"] == true);
        assert_eq!(selected.map(|t| &t["type"]).collect::<Vec<_>>(), ["USER_UPLOADED"]);
        assert_eq!(server.send_as(&admin, Method::DELETE, &poster, "").await.status, 202);
        assert_eq!(server.send_as(&admin, Method::DELETE, &poster, "").await.status, 404);
        assert_eq!(
            upload(&server, &format!("{base}/thumbnails"), b"text").await.status,
            415
        );
    }
    let admin = user(&[UserRole::Admin]);
    // only uploaded ones can be deleted, and only the ones of the book
    for book in &books {
        let path = format!("/api/v1/books/{}/thumbnails/{}", book.id, generated.id);
        assert_eq!(server.send_as(&admin, Method::DELETE, &path, "").await.status, 400);
    }
    assert_eq!(
        upload(&server, "/api/v1/books/nope/thumbnails", IMAGE).await.status,
        404
    );
}

async fn upload(server: &Server, path: &str, content: &[u8]) -> Answer {
    let start = "--x\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.jpg\"\r\n\r\n";
    let body: Bytes = [start.as_bytes(), content, b"\r\n--x--\r\n"].concat().into();
    let headers = [("content-type", "multipart/form-data; boundary=x")];
    let mut request = request(Method::POST, path, &headers, "");
    *request.body_mut() = Body::from(body);
    request
        .extensions_mut()
        .insert(KomgaPrincipal::new(user(&[UserRole::Admin])));
    server.send(request).await
}

/// What is in the queue. Nothing runs in the tests.
pub async fn tasks(server: &Server) -> Vec<TaskKind> {
    let mut c = server.state.services.databases.tasks.read().await.unwrap();
    let tasks = dao::tasks::find_all(&mut c).await.unwrap();
    tasks.into_iter().map(|task| task.kind).collect()
}

/// Whatever is in a file, the answer is never a panic, and the server goes on.
#[tokio::test]
async fn damaged_files_are_errors() {
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../media/tests/fixtures");
    let mut files: Vec<PathBuf> = ["archives", "epub", "pdf"]
        .iter()
        .flat_map(|d| std::fs::read_dir(fixtures.join(d)).unwrap())
        .map(|f| f.unwrap().path())
        .collect();
    files.sort();
    let urls: Vec<String> = files.iter().map(|f| komga_core::url::path_to_url(f, false)).collect();
    let books: Vec<(&str, &str)> = urls.iter().map(|url| ("book", url.as_str())).collect();
    let (_, books) = add_series(&server, &library, "series", &books).await;
    let user = user(DEFAULT_ROLES);
    for book in books {
        book_lifecycle::analyze_and_persist(&server.state.services, &book)
            .await
            .unwrap();
        // also try the ones which are refused by the analysis
        edit_media(&server, &book.id, |media| {
            media.status = MediaStatus::Ready;
            media.pages.push(page("0.jpg"));
            media.page_count = media.pages.len() as i32;
        })
        .await;
        for path in [
            "pages",
            "pages/1",
            "pages/1?convert=png",
            "pages/1/raw",
            "pages/1/thumbnail",
            "manifest",
            "file",
        ] {
            let path = format!("/api/v1/books/{}/{path}", book.id);
            let answer = server.send_as(&user, Method::GET, &path, "").await;
            assert!(!answer.body.is_empty(), "{path} {}", book.url);
            assert!(!answer.body.contains("panic"), "{path} {}", book.url);
        }
    }
}

/// Fonts don't need a user, so what the book says about them can't be trusted.
#[tokio::test]
async fn resources_without_a_user_have_the_type_of_their_extension() {
    const DECLARED: &str = "text/html";
    let server = Server::new(&[]).await;
    let library = add_library(&server, "1").await;
    let names = ["a.svg", "a.WOFF", "a.woff2", "a.ttf", "a.otf", "a.eot", "a.xhtml"];
    let mut content = vec![];
    let mut zip = komga_media::zip_file::ZipStream::default();
    for name in names {
        zip.start_entry(name, &mut content).unwrap();
        zip.write_content(b"<form>", &mut content);
        zip.end_entry(&mut content);
    }
    zip.finish(&mut content);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("a.epub");
    std::fs::write(&path, content).unwrap();
    let url = komga_core::url::path_to_url(&path, false);
    let (_, books) = add_series(&server, &library, "series", &[("a", &url)]).await;
    edit_media(&server, &books[0].id, |media| {
        media.status = MediaStatus::Ready;
        media.media_type = Some("application/epub+zip".into());
        let file = |name: &str| MediaFile {
            file_name: name.into(),
            media_type: Some(DECLARED.into()),
            sub_type: None,
            file_size: None,
        };
        media.files = names.map(file).into();
    })
    .await;
    let reader = user(DEFAULT_ROLES);
    for (name, expected) in [
        ("a.svg", "image/svg+xml"),
        ("a.WOFF", "font/woff"),
        ("a.woff2", "font/woff2"),
        ("a.ttf", "font/ttf"),
        ("a.otf", "font/otf"),
        ("a.eot", "application/vnd.ms-fontobject"),
    ] {
        let path = format!("/api/v1/books/{}/resource/{name}", books[0].id);
        let answer = server.get(&path, &[]).await;
        assert_eq!(
            (answer.status.as_u16(), answer.body.as_str()),
            (200, "<form>"),
            "{name}"
        );
        assert_eq!(answer.header("content-type"), Some(expected));
        let policy = answer.header("content-security-policy").unwrap();
        assert!(policy.split(';').any(|p| p.trim() == "sandbox"), "{policy}");
        // the web reader puts them in frames
        let answer = server.send_as(&reader, Method::GET, &path, "").await;
        assert_eq!(answer.header("content-type"), Some(DECLARED));
        let policy = answer.header("content-security-policy");
        assert_eq!(policy, Some("script-src 'none'; object-src 'none';"));
    }
    let path = format!("/api/v1/books/{}/resource/a.xhtml", books[0].id);
    assert_eq!(server.get(&path, &[]).await.status, 401);
}
