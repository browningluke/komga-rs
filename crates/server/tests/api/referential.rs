//! Which filter is used by each controller. The values themselves are tested with the DAO.
use super::*;
use komga_core::model::*;
use komga_db::Conn;
use komga_db::dao;

/// Two libraries with one series, which has a book. Everything has the name of the library.
async fn insert(c: &mut Conn, name: &str) -> (Library, Series, Book) {
    let library = Library::new(name, format!("file:/{name}/"));
    dao::library::insert(c, &library).await.unwrap();
    let date = "2020-01-31T10:00:00".parse().unwrap();
    let mut series = Series::new(name, format!("file:/{name}/s/"), date);
    series.library_id = library.id.clone();
    dao::series::insert(c, &series).await.unwrap();
    let tag = |kind: &str| [format!("{name}-{kind}")].into();
    let metadata = SeriesMetadata {
        series_id: series.id.clone(),
        genres: tag("genre"),
        tags: tag("series"),
        sharing_labels: tag("label"),
        publisher: name.into(),
        language: if name == "a" { "en" } else { "fr" }.into(),
        age_rating: (name == "a").then_some(10),
        ..SeriesMetadata::new(name)
    };
    dao::series_metadata::insert(c, &metadata).await.unwrap();
    let mut book = Book::new(name, format!("file:/{name}/s/1.cbz"), date);
    (book.library_id, book.series_id) = (library.id.clone(), series.id.clone());
    dao::book::insert(c, &book).await.unwrap();
    let book_metadata = BookMetadata {
        book_id: book.id.clone(),
        tags: tag("book"),
        authors: vec![Author::new(name, "writer")],
        notable_entities: vec![NotableEntity::new("team", name)],
        ..BookMetadata::new(name, "1", 1.0)
    };
    dao::book_metadata::insert(c, &book_metadata).await.unwrap();
    let aggregation = BookMetadataAggregation {
        series_id: series.id.clone(),
        authors: book_metadata.authors,
        notable_entities: book_metadata.notable_entities,
        tags: book_metadata.tags,
        release_date: if name == "a" { "2001-02-03" } else { "1999-01-01" }.parse().ok(),
        summary: String::new(),
        summary_number: String::new(),
        created_date: date,
        last_modified_date: date,
    };
    dao::book_metadata_aggregation::insert(c, &aggregation).await.unwrap();
    (library, series, book)
}

#[tokio::test]
async fn filters() {
    let server = Server::new(&[]).await;
    let mut c = server.state.db.begin().await.unwrap();
    let (library, series, _) = insert(&mut c, "a").await;
    let (other_library, ..) = insert(&mut c, "b").await;
    c.commit().await.unwrap();
    let everything = user(&[]);
    let only_a = KomgaUser {
        shared_all_libraries: false,
        shared_libraries_ids: [library.id.clone()].into(),
        ..user(&[])
    };

    let (by_library, by_series) = (format!("library_id={}", library.id), format!("series_id={}", series.id));
    let both = format!("library_id={},{}", library.id, other_library.id);
    // v1: values for everything, for a library, and for a series
    for (path, all, of_a) in [
        ("genres", r#"["a-genre","b-genre"]"#, r#"["a-genre"]"#),
        ("sharing-labels", r#"["a-label","b-label"]"#, r#"["a-label"]"#),
        (
            "tags",
            r#"["a-book","a-series","b-book","b-series"]"#,
            r#"["a-book","a-series"]"#,
        ),
        ("tags/series", r#"["a-series","b-series"]"#, r#"["a-series"]"#),
        ("tags/book", r#"["a-book","b-book"]"#, r#"["a-book"]"#),
        ("languages", r#"["en","fr"]"#, r#"["en"]"#),
        ("publishers", r#"["a","b"]"#, r#"["a"]"#),
        ("age-ratings", r#"["None","10"]"#, r#"["10"]"#),
        ("series/release-dates", r#"["2001","1999"]"#, r#"["2001"]"#),
        (
            "authors",
            r#"[{"name":"a","role":"writer"},{"name":"b","role":"writer"}]"#,
            r#"[{"name":"a","role":"writer"}]"#,
        ),
    ] {
        let get = async |user: &KomgaUser, query: &str| {
            let path = format!("/api/v1/{path}?{query}");
            server.send_as(user, Method::GET, &path, "").await.body
        };
        assert_eq!(get(&everything, "").await, all, "{path}");
        assert_eq!(
            get(&everything, "library_id=").await,
            if path == "tags/series" || path == "authors" {
                "[]"
            } else {
                all
            }
        );
        assert_eq!(get(&everything, &by_library).await, of_a, "{path}");
        assert_eq!(get(&only_a, "").await, of_a, "{path}");
        if path != "tags/series" && path != "authors" {
            assert_eq!(get(&everything, &both).await, all, "{path}");
            assert_eq!(get(&only_a, &both).await, of_a, "{path}");
        }
    }
    for path in ["tags/book", "authors"] {
        let path = format!("/api/v1/{path}?{by_series}");
        let answer = server.send_as(&everything, Method::GET, &path, "").await;
        assert!(
            answer.body.contains("\"a") && !answer.body.contains("\"b"),
            "{}",
            answer.body
        );
    }

    // v2 and v3
    for (path, of_a) in [
        ("v2/authors", r#"[{"name":"a","role":"writer"}]"#),
        ("v2/authors/names", r#"["a"]"#),
        ("v2/authors/roles", r#"["writer"]"#),
        ("v2/genres", r#"["a-genre"]"#),
        ("v2/sharing-labels", r#"["a-label"]"#),
        ("v2/languages", r#"["en"]"#),
        ("v2/publishers", r#"["a"]"#),
        ("v2/tags", r#"["a-book","a-series"]"#),
        ("v2/series/release-years", r#"["2001"]"#),
        ("v2/age-ratings", "[10]"),
        ("v3/notable-entities", r#"[{"kind":"team","name":"a"}]"#),
        ("v3/notable-entities/kinds", r#"["team"]"#),
        ("v3/notable-entities/names", r#"["a"]"#),
    ] {
        let path = format!("/api/{path}?unpaged=true&{by_library}");
        let answer = server.send_as(&everything, Method::GET, &path, "").await;
        assert_eq!(answer.json()["content"].to_string(), of_a, "{path}");
        let answer = server
            .send_as(&everything, Method::GET, &path.replace("unpaged=true", "unpaged=x"), "")
            .await;
        assert_eq!(answer.status, 400, "{path}");
    }
    let path = format!("/api/v2/tags?include=SERIES&{by_series}");
    let answer = server.send_as(&everything, Method::GET, &path, "").await;
    assert_eq!(answer.json()["content"].to_string(), r#"["a-series"]"#);
    let answer = server
        .send_as(&everything, Method::GET, "/api/v2/tags?include=both", "")
        .await;
    let message = answer.json()["message"].to_string();
    assert!(
        message.contains("org.gotson.komga.domain.model.FilterTags"),
        "{message}"
    );
}

/// Unlike Komga, whose first version only looks at libraries.
#[tokio::test]
async fn restrictions_of_users_apply_to_all_versions() {
    let server = Server::new(&[]).await;
    let mut c = server.state.db.begin().await.unwrap();
    let (library, series, book) = insert(&mut c, "a").await;
    let (hidden_library, hidden_series, hidden_book) = insert(&mut c, "b").await;
    let collection = SeriesCollection {
        series_ids: vec![series.id.clone(), hidden_series.id.clone()],
        ..SeriesCollection::new("collection")
    };
    dao::series_collection::insert(&mut c, &collection).await.unwrap();
    let read_list = ReadList {
        book_ids: [(0, book.id.clone()), (1, hidden_book.id.clone())].into(),
        ..ReadList::new("read list")
    };
    dao::read_list::insert(&mut c, &read_list).await.unwrap();
    c.commit().await.unwrap();
    // `a` has the age rating 10, and `b` has none
    let age = AgeRestriction {
        age: 10,
        restriction: AllowExclude::AllowOnly,
    };
    let none: [&str; 0] = [];
    let users = [
        ContentRestrictions::new(None, none, ["b-label"]),
        ContentRestrictions::new(None, ["a-label"], none),
        ContentRestrictions::new(Some(age), none, none),
    ]
    .map(|restrictions| KomgaUser {
        restrictions,
        ..user(&[])
    });
    let libraries = format!("library_id={},{}", library.id, hidden_library.id);
    let in_collection = format!("collection_id={}", collection.id);
    let lists = [
        ("genres", r#"["a-genre"]"#),
        ("sharing-labels", r#"["a-label"]"#),
        ("tags", r#"["a-book","a-series"]"#),
        ("tags/series", r#"["a-series"]"#),
        ("tags/book", r#"["a-book"]"#),
        ("languages", r#"["en"]"#),
        ("publishers", r#"["a"]"#),
        ("age-ratings", r#"["10"]"#),
        ("series/release-dates", r#"["2001"]"#),
        ("authors", r#"[{"name":"a","role":"writer"}]"#),
        ("authors/names", r#"["a"]"#),
    ];
    for user in &users {
        for (path, expected) in lists {
            for query in ["", &libraries, &in_collection] {
                if query == libraries && (path == "authors" || path == "tags/series") {
                    // only a single library
                    continue;
                }
                let answer = server
                    .send_as(user, Method::GET, &format!("/api/v1/{path}?{query}"), "")
                    .await;
                assert_eq!(answer.body, expected, "{path}?{query}");
            }
        }
        for path in [
            format!("genres?library_id={}", hidden_library.id),
            format!("authors?library_id={}", hidden_library.id),
            format!("tags/series?library_id={}", hidden_library.id),
            format!("authors?series_id={}", hidden_series.id),
            format!("tags/book?series_id={}", hidden_series.id),
        ] {
            let answer = server.send_as(user, Method::GET, &format!("/api/v1/{path}"), "").await;
            assert_eq!(answer.body, "[]", "{path}");
        }
        let path = format!("/api/v1/tags/book?readlist_id={}", read_list.id);
        assert_eq!(server.send_as(user, Method::GET, &path, "").await.body, r#"["a-book"]"#);
        for path in [
            "libraries/browse".to_owned(),
            format!("libraries/{}/browse", hidden_library.id),
        ] {
            let answer = server.send_as(user, Method::GET, &format!("/opds/v2/{path}"), "").await;
            assert_eq!(answer.status, 200);
            assert!(!answer.body.contains("publisher=b"), "{}", answer.body);
        }
    }
}
