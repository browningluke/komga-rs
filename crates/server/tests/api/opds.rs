//! Ports `OpdsControllerTest.kt`, with tests for the parts of both versions which it doesn't cover.
use super::*;
use fixtures::*;
use komga_core::event::DomainEvent;
use komga_core::model::*;
use komga_db::dao;
use komga_service::{book_lifecycle, read_list_lifecycle, series_collection_lifecycle, series_lifecycle};

const ENTRY: &str = "<entry>";

async fn server() -> Server {
    let server = Server::new(&[]).await;
    server.add_library("1", "Library", "file:/library1").await;
    server
}

/// The texts of an element in the entries of a feed.
fn texts<'a>(feed: &'a Answer, name: &str) -> Vec<&'a str> {
    assert_eq!(feed.status, StatusCode::OK, "{}", feed.body);
    let (open, close) = (format!("<{name}>"), format!("</{name}>"));
    let text = |entry: &'a str| entry.split_once(&open)?.1.split_once(&close).map(|(text, _)| text);
    feed.body.split(ENTRY).skip(1).filter_map(text).collect()
}

/// Gives a page to the books, which are then ready.
async fn set_ready(server: &Server, books: &[Book]) {
    let mut c = server.state.db.begin().await.unwrap();
    for book in books {
        let media = dao::media::find_by_id(&mut c, &book.id).await.unwrap();
        let page = BookPage {
            file_name: "1.jpg".into(),
            media_type: "image/jpeg".into(),
            dimension: None,
            file_hash: String::new(),
            file_size: None,
        };
        let media = Media {
            status: MediaStatus::Ready,
            media_type: Some("application/zip".into()),
            pages: vec![page],
            page_count: 1,
            ..media
        };
        dao::media::update(&mut c, &media).await.unwrap();
    }
    c.commit().await.unwrap();
}

async fn set_title_sort(server: &Server, series: &Series, title_sort: &str) {
    let mut c = server.state.db.begin().await.unwrap();
    let mut metadata = dao::series_metadata::find_by_id(&mut c, &series.id).await.unwrap();
    metadata.title_sort = title_sort.to_owned();
    dao::series_metadata::update(&mut c, &metadata).await.unwrap();
    c.commit().await.unwrap();
}

#[tokio::test]
async fn given_user_with_access_to_a_single_library_when_getting_series_then_only_gets_series_from_this_library() {
    let server = server().await;
    server.add_library("other", "other", "file:/other").await;
    let (series, _) = server.add_series("1", "series", &["1"]).await;
    server.add_series("other", "otherSeries", &["2"]).await;

    let user = limited_to(&["1"]);
    let feed = server.get_as(&user, "/opds/v1.2/series").await;
    assert_eq!(texts(&feed, "id"), [series.id.as_str()]);

    let libraries = server.get_as(&user, "/opds/v1.2/libraries").await;
    assert_eq!(texts(&libraries, "title"), ["Library"]);
    for version in ["v1.2", "v2"] {
        for (id, expected) in [("1", 200), ("other", 403), ("nope", 404)] {
            let answer = server.get_as(&user, &format!("/opds/{version}/libraries/{id}")).await;
            assert_eq!(answer.status, expected, "{version} {id}");
        }
    }
}

#[tokio::test]
async fn given_user_only_allowed_content_with_specific_age_rating_then_only_gets_series_that_satisfies_this_criteria() {
    let server = server().await;
    let (series_10, _) = server.add_series("1", "series_10", &["1"]).await;
    let (series_5, _) = server.add_series("1", "series_5", &["1"]).await;
    let (series_15, _) = server.add_series("1", "series_15", &["1"]).await;
    let (series, _) = server.add_series("1", "series_no", &["1"]).await;
    for (series, age) in [(&series_10, 10), (&series_5, 5), (&series_15, 15)] {
        server.restrict_series(series, Some(age), &[]).await;
    }

    let user = restricted(Some((10, AllowExclude::AllowOnly)), &[], &[]);
    for (series, expected) in [(&series_5, 200), (&series_10, 200), (&series_15, 403), (&series, 403)] {
        for version in ["v1.2", "v2"] {
            let answer = server
                .get_as(&user, &format!("/opds/{version}/series/{}", series.id))
                .await;
            assert_eq!(answer.status, expected, "{version} {}", series.name);
        }
    }
    let feed = server.get_as(&user, "/opds/v1.2/series").await;
    assert_eq!(texts(&feed, "id"), [&series_10.id, &series_5.id]);
}

#[tokio::test]
async fn given_user_disallowed_content_with_specific_age_rating_then_only_gets_series_that_satisfies_this_criteria() {
    let server = server().await;
    let (series_10, _) = server.add_series("1", "series_10", &["1"]).await;
    let (series_18, _) = server.add_series("1", "series_18", &["1"]).await;
    let (series_16, _) = server.add_series("1", "series_16", &["1"]).await;
    let (series, _) = server.add_series("1", "series_no", &["1"]).await;
    for (series, age) in [(&series_10, 10), (&series_18, 18), (&series_16, 16)] {
        server.restrict_series(series, Some(age), &[]).await;
    }

    let user = restricted(Some((16, AllowExclude::Exclude)), &[], &[]);
    for (series, expected) in [(&series, 200), (&series_10, 200), (&series_16, 403), (&series_18, 403)] {
        let answer = server.get_as(&user, &format!("/opds/v1.2/series/{}", series.id)).await;
        assert_eq!(answer.status, expected, "{}", series.name);
    }
    let feed = server.get_as(&user, "/opds/v1.2/series").await;
    assert_eq!(texts(&feed, "id"), [&series_10.id, &series.id]);
}

#[tokio::test]
async fn given_series_with_title_sort_when_requesting_via_opds_then_series_are_sorted_by_title_sort() {
    let server = server().await;
    let (alpha, _) = server.add_series("1", "TheAlpha", &[]).await;
    set_title_sort(&server, &alpha, "Alpha, The").await;
    server.add_series("1", "Beta", &[]).await;
    let feed = server.get_as(&admin(), "/opds/v1.2/series").await;
    assert_eq!(texts(&feed, "title"), ["TheAlpha", "Beta"]);
}

#[tokio::test]
async fn given_series_when_requesting_via_opds_then_series_are_sorted_insensitive_of_case() {
    let server = server().await;
    for name in ["a", "b", "B", "C"] {
        server.add_series("1", name, &[]).await;
    }
    let feed = server.get_as(&admin(), "/opds/v1.2/series").await;
    let titles = texts(&feed, "title");
    assert_eq!((titles[0], titles[3]), ("a", "C"));
    assert!(titles[1..3].iter().all(|title| title.eq_ignore_ascii_case("b")));
}

#[tokio::test]
async fn given_series_when_requesting_via_opds_then_deleted_series_are_not_returned() {
    let server = server().await;
    let (alpha, _) = server.add_series("1", "Alpha", &[]).await;
    server.add_series("1", "Beta", &[]).await;
    let mut c = server.state.db.begin().await.unwrap();
    let deleted = Series {
        deleted_date: Some(now()),
        ..alpha
    };
    dao::series::update(&mut c, &deleted, true).await.unwrap();
    c.commit().await.unwrap();
    let feed = server.get_as(&admin(), "/opds/v1.2/series").await;
    assert_eq!(texts(&feed, "title"), ["Beta"]);
}

/// Adds the second one after the others.
async fn series_with_unordered_books(server: &Server) -> (Series, Vec<Book>, Book) {
    let (series, books) = server.add_series("1", "series", &["1", "3"]).await;
    let date = "2020-01-31T10:00:00".parse().unwrap();
    let added = Book {
        library_id: "1".into(),
        series_id: series.id.clone(),
        ..Book::new("2", "file:/series/2.cbz", date)
    };
    let services = &server.state.services;
    series_lifecycle::add_books(services, &series, vec![added.clone()])
        .await
        .unwrap();
    series_lifecycle::sort_books(services, &series).await.unwrap();
    (series, books, added)
}

#[tokio::test]
async fn given_books_with_unordered_index_when_requesting_via_opds_then_books_are_ordered() {
    let server = server().await;
    let (series, books, added) = series_with_unordered_books(&server).await;
    set_ready(&server, &books).await;
    set_ready(&server, &[added]).await;
    let feed = server
        .get_as(&admin(), &format!("/opds/v1.2/series/{}", series.id))
        .await;
    assert_eq!(texts(&feed, "title"), ["1", "2", "3"]);
}

#[tokio::test]
async fn given_books_not_ready_when_requesting_via_opds_then_no_books_are_returned() {
    let server = server().await;
    let (series, books, _) = series_with_unordered_books(&server).await;
    set_ready(&server, &books).await;
    let feed = server
        .get_as(&admin(), &format!("/opds/v1.2/series/{}", series.id))
        .await;
    assert_eq!(texts(&feed, "title"), ["1", "3"]);
}

#[tokio::test]
async fn given_deleted_ready_books_when_requesting_via_opds_then_no_books_are_returned() {
    let server = server().await;
    let (series, books, added) = series_with_unordered_books(&server).await;
    set_ready(&server, &books).await;
    set_ready(&server, std::slice::from_ref(&added)).await;
    let mut c = server.state.db.begin().await.unwrap();
    let book = dao::book::find_by_id_or_null(&mut c, &added.id).await.unwrap().unwrap();
    let deleted = Book {
        deleted_date: Some(now()),
        ..book
    };
    dao::book::update(&mut c, &deleted).await.unwrap();
    c.commit().await.unwrap();
    let feed = server
        .get_as(&admin(), &format!("/opds/v1.2/series/{}", series.id))
        .await;
    assert_eq!(texts(&feed, "title"), ["1", "3"]);
}

/// The expected XML and JSON have the same form as those of the original server.
#[tokio::test]
async fn entries_of_books() {
    let server = server().await;
    let (series, books) = server.add_series("1", "series", &["a;b #1"]).await;
    set_ready(&server, &books).await;
    let user = server.add_user("reader@example.org", &[]).await;
    let id = &books[0].id;

    let feed = server.get_as(&user, &format!("/opds/v1.2/series/{}", series.id)).await;
    let links = format!(
        "<link type=\"image/jpeg\" rel=\"http://opds-spec.org/image/thumbnail\" \
         href=\"http://komga/opds/v1.2/books/{id}/thumbnail/small\"/>\
         <link type=\"image/jpeg\" rel=\"http://opds-spec.org/image\" \
         href=\"http://komga/opds/v1.2/books/{id}/thumbnail\"/>\
         <link type=\"application/zip\" rel=\"http://opds-spec.org/acquisition\" \
         href=\"http://komga/opds/v1.2/books/{id}/file/ab%20%231.cbz\"/>\
         <link href=\"http://komga/opds/v1.2/books/{id}/pages/{{pageNumber}}\" \
         xmlns:pse=\"http://vaemendis.net/opds-pse/ns\" pse:count=\"1\" type=\"image/jpeg\" \
         rel=\"http://vaemendis.net/opds-pse/stream\"/></entry></feed>"
    );
    assert!(feed.body.ends_with(&links), "{}", feed.body);
    assert_eq!(texts(&feed, "content"), ["cbz - 0 B"]);
    assert_eq!(feed.header("content-type"), Some("application/atom+xml"));

    let feed = server.get_as(&user, "/opds/v1.2/books/latest").await;
    assert_eq!(texts(&feed, "title"), ["series 0: a;b #1"]);

    book_lifecycle::mark_read_progress(&server.state.services, &books[0], &user, 1)
        .await
        .unwrap();
    let feed = server.get_as(&user, "/opds/v1.2/books/latest").await;
    assert!(
        feed.body.contains(" pse:lastRead=\"1\" pse:lastReadDate=\"20"),
        "{}",
        feed.body
    );

    let feed = server.get_as(&user, &format!("/opds/v2/series/{}", series.id)).await;
    assert_eq!(feed.header("content-type"), Some("application/opds+json"));
    let feed = feed.json();
    assert_eq!(feed["metadata"]["title"], "series");
    assert_eq!(feed["metadata"]["numberOfItems"], 1);
    let publication = &feed["publications"][0];
    assert_eq!(publication["metadata"]["title"], "a;b #1");
    let image = format!("http://komga/opds/v2/books/{id}/thumbnail");
    assert_eq!(publication["images"][0]["href"], image);
}

#[tokio::test]
async fn pages_of_a_feed() {
    let server = server().await;
    for name in ["a", "b", "c", "d", "e"] {
        server.add_series("1", name, &[]).await;
    }
    let rels = |feed: &str| -> Vec<String> {
        let links = feed.split("<link ").skip(1).take(4);
        let rel = |link: &str| link.split("rel=\"").nth(1)?.split('"').next().map(str::to_owned);
        links.filter_map(rel).filter(|rel| rel != "subsection").collect()
    };
    for (page, expected) in [
        (0, &["self", "start", "next"][..]),
        (1, &["self", "start", "previous", "next"]),
        (2, &["self", "start", "previous"]),
    ] {
        let feed = server
            .get_as(&admin(), &format!("/opds/v1.2/series?size=2&page={page}"))
            .await;
        assert_eq!(rels(&feed.body), expected, "page {page}");
    }
    let feed = server
        .get_as(&admin(), "/opds/v1.2/series?size=2&publisher=&search=")
        .await;
    // the original doesn't keep the size
    let next = "href=\"http://komga/opds/v1.2/series?search=&amp;publisher&amp;page=1\"";
    assert!(feed.body.contains(next), "{}", feed.body);
}

#[tokio::test]
async fn links_use_the_address_of_the_proxy() {
    let server = server().await;
    server.add_user("reader@example.org", &[]).await;
    let headers = [
        ("authorization", &*basic("reader@example.org", PASSWORD)),
        ("x-forwarded-host", "comics.example.org:8443"),
        ("x-forwarded-proto", "https"),
        ("x-forwarded-prefix", "/komga"),
        ("accept", "application/atom+xml;profile=opds-catalog, */*;q=0.1"),
    ];
    for path in ["/opds/v1.2/catalog", "/opds/v1.2/search", "/opds/v2/catalog"] {
        let answer = server.get(path, &headers).await;
        assert!(
            answer.body.contains("https://comics.example.org:8443/komga/opds/v"),
            "{path}"
        );
        assert!(!answer.body.contains("http://komga"), "{path}");
        let is_xml = path.starts_with("/opds/v1.2");
        let expected = if is_xml {
            "application/atom+xml;profile=opds-catalog"
        } else {
            "application/opds+json"
        };
        assert_eq!(answer.header("content-type"), Some(expected), "{path}");
    }
}

#[tokio::test]
async fn navigation_of_libraries() {
    let server = server().await;
    let (series, books) = server.add_series("1", "series", &["book"]).await;
    let titles = async |path: &str| -> Vec<String> {
        let feed = server.get_as(&admin(), path).await.json();
        let links = feed["navigation"].as_array().unwrap().iter();
        links.map(|link| link["title"].as_str().unwrap().to_owned()).collect()
    };
    assert_eq!(titles("/opds/v2/catalog").await, ["Recommended", "Browse"]);

    let collection = SeriesCollection {
        series_ids: vec![series.id],
        ..SeriesCollection::new("shelf")
    };
    let services = &server.state.services;
    series_collection_lifecycle::add_collection(services, &collection)
        .await
        .unwrap();
    let read_list = ReadList {
        book_ids: [(0, books[0].id.clone())].into(),
        ..ReadList::new("list")
    };
    read_list_lifecycle::add_read_list(services, &read_list).await.unwrap();
    let all = ["Recommended", "Browse", "Collections", "Read lists"];
    assert_eq!(titles("/opds/v2/libraries/1/browse").await, all);

    let feed = server.get_as(&admin(), "/opds/v2/libraries/1/collections").await.json();
    let link = serde_json::json!({
        "title": "shelf",
        "href": format!("http://komga/opds/v2/collections/{}", collection.id),
        "type": "application/opds+json",
    });
    assert_eq!(feed["groups"][0]["navigation"], serde_json::json!([link]));
}

#[tokio::test]
async fn posters_are_always_jpeg() {
    let server = server().await;
    let (_, books) = server.add_series("1", "series", &["book"]).await;
    let id = &books[0].id;
    for path in [
        "v1.2/books/ID/thumbnail",
        "v2/books/ID/thumbnail",
        "v1.2/books/ID/thumbnail/small",
    ] {
        let answer = server
            .get_as(&admin(), &format!("/opds/{}", path.replace("ID", id)))
            .await;
        assert_eq!(answer.status, StatusCode::NOT_FOUND, "{path}");
    }
    let poster = server
        .upload_as(&admin(), &format!("/api/v1/books/{id}/thumbnails"), &png())
        .await;
    assert_eq!(poster.status, StatusCode::OK);
    for path in [
        "v1.2/books/ID/thumbnail",
        "v2/books/ID/thumbnail",
        "v1.2/books/ID/thumbnail/small",
    ] {
        let answer = server
            .get_as(&admin(), &format!("/opds/{}", path.replace("ID", id)))
            .await;
        assert_eq!(answer.header("content-type"), Some("image/jpeg"), "{path}");
        assert!(answer.body.contains("JFIF"), "{path}");
    }
}

/// Like in the original, it is published twice for collections and read lists.
#[tokio::test]
async fn events_of_a_selected_poster() {
    let server = server().await;
    let services = &server.state.services;
    let (series, books) = server.add_series("1", "series", &["book"]).await;
    let collection = SeriesCollection {
        series_ids: vec![series.id.clone()],
        ..SeriesCollection::new("shelf")
    };
    series_collection_lifecycle::add_collection(services, &collection)
        .await
        .unwrap();
    let read_list = ReadList {
        book_ids: [(0, books[0].id.clone())].into(),
        ..ReadList::new("list")
    };
    read_list_lifecycle::add_read_list(services, &read_list).await.unwrap();

    for (path, id, expected) in [
        ("books", &books[0].id, 1),
        ("series", &series.id, 1),
        ("collections", &collection.id, 2),
        ("readlists", &read_list.id, 2),
    ] {
        let posters = format!("/api/v1/{path}/{id}/thumbnails");
        let poster = server
            .upload_as(&admin(), &format!("{posters}?selected=false"), &png())
            .await;
        let poster = poster.json()["id"].as_str().unwrap().to_owned();
        let mut events = services.events.subscribe();
        let selected = format!("{posters}/{poster}/selected");
        let answer = server.send_as(&admin(), Method::PUT, &selected, "").await;
        assert_eq!(answer.status, StatusCode::ACCEPTED, "{path}");
        let mut count = 0;
        while let Ok(event) = events.try_recv() {
            use DomainEvent::*;
            let (ThumbnailBookAdded(poster)
            | ThumbnailSeriesAdded(poster)
            | ThumbnailCollectionAdded(poster)
            | ThumbnailReadListAdded(poster)) = &*event
            else {
                panic!("{path}: {event:?}");
            };
            assert!(poster.selected && poster.thumbnail.is_none(), "{path}");
            count += 1;
        }
        assert_eq!(count, expected, "{path}");
    }
}
