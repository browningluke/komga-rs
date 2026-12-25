//! Ports `SeriesCollectionControllerTest.kt`.
use super::fixtures::*;
use super::*;
use komga_core::model::{AllowExclude, SeriesCollection};
use komga_db::dao;
use komga_service::series_collection_lifecycle::add_collection;
use serde_json::json;

const ROUTE: &str = "/api/v1/collections";

async fn add(server: &Server, name: &str, ordered: bool, series_ids: Vec<String>) -> String {
    let collection = SeriesCollection {
        ordered,
        series_ids,
        ..SeriesCollection::new(name)
    };
    add_collection(&server.state.services, &collection).await.unwrap().id
}

/// Two libraries with 5 series each, and the ids of the collections `Lib1`, `Lib2`, and `Lib1+2`.
async fn setup() -> (Server, [String; 3], Vec<String>) {
    let server = Server::new(&[]).await;
    let mut ids = vec![];
    for (library, first) in [("1", 1), ("2", 6)] {
        server.add_library(library, library, &format!("file:/{library}")).await;
        for i in first..first + 5 {
            ids.push(server.add_series(library, &format!("Series_{i}"), &[]).await.0.id);
        }
    }
    let collections = [
        add(&server, "Lib1", false, ids[..5].to_vec()).await,
        add(&server, "Lib2", false, ids[5..].to_vec()).await,
        add(&server, "Lib1+2", true, ids.clone()).await,
    ];
    (server, collections, ids)
}

fn named(names: &[(&str, bool)]) -> Vec<(String, bool)> {
    names
        .iter()
        .map(|(name, filtered)| (name.to_string(), *filtered))
        .collect()
}

#[tokio::test]
async fn users_only_see_their_libraries() {
    let (server, [_, lib2, both], series) = setup().await;
    let all = server.get_as(&user(&[]), ROUTE).await.json();
    let expected = named(&[("Lib1", false), ("Lib1+2", false), ("Lib2", false)]);
    assert_eq!((filtered(&all), &all["totalElements"]), (expected, &json!(3)));
    let limited = limited_to(&["1"]);
    let some = server.get_as(&limited, ROUTE).await.json();
    let expected = named(&[("Lib1", false), ("Lib1+2", true)]);
    assert_eq!((filtered(&some), &some["totalElements"]), (expected, &json!(2)));

    let path = format!("{ROUTE}/{both}");
    for (user, count) in [(user(&[]), 10), (limited, 5)] {
        let collection = server.get_as(&user, &path).await.json();
        assert_eq!(collection["seriesIds"], json!(series[..count]));
        assert_eq!(collection["filtered"], count == 5);
        let page = server.get_as(&user, &format!("{path}/series")).await.json();
        assert_eq!(ids(&page), series[..count]);
    }
    for path in ["", "/series", "/thumbnail", "/thumbnails", "/thumbnails/x"] {
        let path = format!("{ROUTE}/{lib2}{path}");
        assert_eq!(server.get_as(&limited_to(&["1"]), &path).await.status, 404, "{path}");
    }
    let of_library = server.get_as(&user(&[]), &format!("{ROUTE}?library_id=2")).await;
    let expected = named(&[("Lib1+2", false), ("Lib2", false)]);
    assert_eq!(filtered(&of_library.json()), expected);
}

#[tokio::test]
async fn collections_are_sorted_paged_and_searched() {
    let (server, _, series) = setup().await;
    let get = async |query: &str| server.get_as(&user(&[]), &format!("{ROUTE}?{query}")).await.json();
    let names = |page: &Value| {
        let names = filtered(page).into_iter().map(|(name, _)| name);
        names.collect::<Vec<_>>().join(" ")
    };
    assert_eq!(names(&get("sort=name,desc").await), "Lib2 Lib1+2 Lib1");
    let page = get("size=2&page=1").await;
    assert_eq!((names(&page), &page["totalPages"]), ("Lib2".to_owned(), &json!(2)));
    assert_eq!(names(&get("size=2&unpaged=true").await), "Lib1 Lib1+2 Lib2");

    add(&server, "Something else", true, series[..1].to_vec()).await;
    server.rebuild_index().await;
    assert_eq!(names(&get("search=else").await), "Something else");
    assert_eq!(names(&get("search=nothing").await), "");
    assert_eq!(get("search=%20").await["totalElements"], 4);
}

#[tokio::test]
async fn series_of_a_collection_are_filtered() {
    let (server, [_, _, both], series) = setup().await;
    let mut c = server.state.db.begin().await.unwrap();
    let mut metadata = komga_db::dao::series_metadata::find_by_id(&mut c, &series[2])
        .await
        .unwrap();
    metadata.publisher = "Publisher".into();
    metadata.language = "en".into();
    metadata.genres = ["genre".to_owned()].into();
    metadata.tags = ["tag".to_owned()].into();
    metadata.age_rating = Some(12);
    metadata.status = komga_core::model::SeriesStatus::Hiatus;
    komga_db::dao::series_metadata::update(&mut c, &metadata).await.unwrap();
    c.commit().await.unwrap();
    let count = async |query: &str| {
        let path = format!("{ROUTE}/{both}/series?{query}");
        let answer = server.get_as(&user(&[]), &path).await;
        assert_eq!(answer.status, 200, "{query}: {}", answer.body);
        answer.json()["totalElements"].as_i64().unwrap()
    };
    for (query, expected) in [
        ("", 10),
        ("library_id=2", 5),
        ("library_id=1,2", 10),
        ("status=HIATUS", 1),
        ("status=HIATUS,ONGOING", 10),
        ("publisher=publisher", 1),
        ("language=en", 1),
        ("genre=genre&tag=tag", 1),
        ("genre=other", 0),
        ("age_rating=12", 1),
        ("age_rating=none", 9),
        ("age_rating=none&age_rating=12", 10),
        ("release_year=2020", 0),
        ("release_year=2147483647&release_year=-2147483648", 0),
        ("deleted=false", 10),
        ("deleted=true", 0),
        ("author=someone,writer", 0),
    ] {
        assert_eq!(count(query).await, expected, "{query}");
    }
    for query in ["status=x", "read_status=x", "deleted=x", "complete=x", "unpaged=x"] {
        let path = format!("{ROUTE}/{both}/series?{query}");
        assert_eq!(server.get_as(&user(&[]), &path).await.status, 400, "{query}");
    }
}

/// A user, series with an age rating and labels, and which of these are in the collections. Those that the user can see
/// come first.
type Case<'a> = (KomgaUser, &'a [(Option<i32>, &'a [&'a str])], [&'a [usize]; 3], usize);

#[tokio::test]
async fn users_only_see_the_allowed_content() {
    use AllowExclude::*;
    let kids: &[&str] = &["kids"];
    let (cute, adult, teen): (&[&str], &[&str], &[&str]) = (&["cute", "other"], &["adult"], &["teen"]);
    let cases: [Case; 6] = [
        (
            restricted(Some((10, AllowOnly)), &[], &[]),
            &[(Some(10), &[]), (None, &[])],
            [&[0], &[0, 1], &[1]],
            1,
        ),
        (
            restricted(Some((16, Exclude)), &[], &[]),
            &[(Some(10), &[]), (None, &[]), (Some(16), &[]), (Some(18), &[])],
            [&[0, 1], &[0, 2, 3, 1], &[2, 3]],
            2,
        ),
        (
            restricted(None, &["kids", "cute"], &[]),
            &[(None, kids), (None, cute), (None, adult), (None, &[])],
            [&[0, 1], &[3, 0, 1, 2], &[2, 3]],
            2,
        ),
        (
            restricted(None, &[], &["kids", "cute"]),
            &[(None, adult), (None, &[]), (None, kids), (None, cute)],
            [&[0, 1], &[0, 3, 2, 1], &[2, 3]],
            2,
        ),
        (
            restricted(Some((10, AllowOnly)), &["kids"], &["adult", "teen"]),
            &[(None, kids), (Some(5), cute), (None, adult), (None, &[])],
            [&[0, 1], &[3, 0, 1, 2], &[2, 3]],
            2,
        ),
        (
            restricted(Some((16, Exclude)), &["teen"], &[]),
            &[(None, teen), (Some(16), teen)],
            [&[0], &[1, 0], &[1]],
            1,
        ),
    ];
    for (i, (user, contents, collections, visible)) in cases.into_iter().enumerate() {
        let server = Server::new(&[]).await;
        server.add_library("1", "library", "file:/library").await;
        let mut series = vec![];
        for (i, (age_rating, labels)) in contents.iter().enumerate() {
            let (added, _) = server.add_series("1", &format!("series_{i}"), &["1"]).await;
            server.restrict_series(&added, *age_rating, labels).await;
            series.push(added.id);
        }
        let mut paths = vec![];
        for (name, content) in ["Allowed", "Filtered", "Denied"].iter().zip(collections) {
            let ids = content.iter().map(|i| series[*i].clone()).collect();
            paths.push(format!("{ROUTE}/{}", add(&server, name, true, ids).await));
        }
        let page = server.get_as(&user, ROUTE).await.json();
        assert_eq!(filtered(&page), named(&[("Allowed", false), ("Filtered", true)]), "{i}");
        assert_eq!(page["totalElements"], 2);
        for (path, is_filtered) in paths.iter().zip([false, true]) {
            let collection = server.get_as(&user, path).await.json();
            assert_eq!(collection["seriesIds"].as_array().unwrap().len(), visible, "{i}");
            assert_eq!(collection["filtered"], is_filtered, "{i}");
            let page = server.get_as(&user, &format!("{path}/series")).await.json();
            assert_eq!(ids(&page).len(), visible, "{i}");
        }
        assert_eq!(server.get_as(&user, &paths[2]).await.status, 404, "{i}");
    }
}

#[tokio::test]
async fn only_administrators_change_collections() {
    let server = Server::new(&[]).await;
    let body = r#"{"name":"collection","ordered":false,"seriesIds":["3"]}"#;
    for (method, path) in [
        (Method::POST, ""),
        (Method::PATCH, "/5"),
        (Method::DELETE, "/5"),
        (Method::PUT, "/5/thumbnails/1/selected"),
        (Method::DELETE, "/5/thumbnails/1"),
    ] {
        let path = format!("{ROUTE}{path}");
        assert_eq!(
            server.send_as(&user(&[]), method, &path, body).await.status,
            403,
            "{path}"
        );
    }
    let answer = server
        .upload_as(&user(&[]), &format!("{ROUTE}/5/thumbnails"), b"")
        .await;
    assert_eq!(answer.status, 403);
}

#[tokio::test]
async fn collections_are_created_updated_and_deleted() {
    let (server, [lib1, lib2, both], series) = setup().await;
    let id = &series[0];
    let post = async |body: Value| server.send_as(&admin(), Method::POST, ROUTE, &body.to_string()).await;
    let created = post(json!({"name": "collection", "ordered": false, "seriesIds": [id]})).await;
    assert_eq!(created.status, 200);
    let created = created.json();
    assert_eq!(created["seriesIds"], json!([id]));
    assert_eq!(
        (&created["name"], &created["ordered"]),
        (&json!("collection"), &json!(false))
    );
    let duplicate = post(json!({"name": "lib1", "ordered": false, "seriesIds": [id]})).await;
    assert_eq!(duplicate.status, 400);
    assert_eq!(duplicate.json()["message"], "Collection name already exists");
    let duplicate_ids = post(json!({"name": "other", "ordered": false, "seriesIds": [id, id]})).await;
    assert_eq!(duplicate_ids.status, 400);

    let patch = async |collection: &str, body: Value| {
        let path = format!("{ROUTE}/{collection}");
        let answer = server.send_as(&admin(), Method::PATCH, &path, &body.to_string()).await;
        (answer.status.as_u16(), server.get_as(&admin(), &path).await.json())
    };
    let (status, updated) = patch(&lib1, json!({"name": "updated", "ordered": true, "seriesIds": [id]})).await;
    assert_eq!(status, 204);
    assert_eq!(
        (&updated["name"], &updated["ordered"]),
        (&json!("updated"), &json!(true))
    );
    assert_eq!(
        (&updated["seriesIds"], &updated["filtered"]),
        (&json!([id]), &json!(false))
    );
    assert_eq!(patch(&lib1, json!({"name": "Lib2"})).await.0, 400);
    assert_eq!(patch(&lib1, json!({"seriesIds": [id, id]})).await.0, 400);

    // only the fields which are sent
    let values = |c: &Value| {
        (
            c["name"].clone(),
            c["ordered"].clone(),
            c["seriesIds"].as_array().unwrap().len(),
        )
    };
    for (collection, body, expected) in [
        (&lib1, json!({"ordered": false}), (json!("updated"), json!(false), 1)),
        (&lib2, json!({"name": "newName"}), (json!("newName"), json!(false), 5)),
        (&both, json!({"seriesIds": [id]}), (json!("Lib1+2"), json!(true), 1)),
    ] {
        let (status, updated) = patch(collection, body).await;
        assert_eq!((status, values(&updated)), (204, expected));
    }

    let path = format!("{ROUTE}/{lib1}");
    assert_eq!(server.send_as(&admin(), Method::DELETE, &path, "").await.status, 204);
    assert_eq!(server.get_as(&admin(), &path).await.status, 404);
    assert_eq!(server.send_as(&admin(), Method::DELETE, &path, "").await.status, 404);
}

#[tokio::test]
async fn posters() {
    let (server, [lib1, lib2, _], _) = setup().await;
    let posters = format!("{ROUTE}/{lib1}/thumbnails");
    assert_eq!(server.upload_as(&admin(), &posters, b"text").await.status, 415);
    let missing = format!("{ROUTE}/x/thumbnails");
    assert_eq!(server.upload_as(&admin(), &missing, &png()).await.status, 404);
    let first = server.upload_as(&admin(), &posters, &png()).await.json();
    let (id, size) = (first["id"].as_str().unwrap(), png().len());
    assert_eq!(
        first,
        json!({"id": id, "collectionId": lib1, "type": "USER_UPLOADED", "selected": true, "mediaType": "image/png",
               "fileSize": size, "width": 30, "height": 40})
    );
    let second = server
        .upload_as(&admin(), &format!("{posters}?selected=false"), &png())
        .await;
    assert_eq!(second.json()["selected"], false);
    let second = second.json()["id"].as_str().unwrap().to_owned();

    let selected = async || {
        let all = server.get_as(&user(&[]), &posters).await.json();
        let selected = all.as_array().unwrap().iter().filter(|p| p["selected"] == true);
        selected
            .map(|p| p["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(selected().await, [id]);
    let path = format!("{posters}/{second}/selected");
    assert_eq!(server.send_as(&admin(), Method::PUT, &path, "").await.status, 202);
    assert_eq!(selected().await, [second.as_str()]);

    // always announced as JPEG, whatever was uploaded
    let image = server.get_as(&user(&[]), &format!("{posters}/{id}")).await;
    assert_eq!(
        (image.status.as_u16(), image.header("content-type")),
        (200, Some("image/jpeg"))
    );
    let poster = server.get_as(&user(&[]), &format!("{ROUTE}/{lib1}/thumbnail")).await;
    let cache: Vec<_> = poster.headers.get_all("cache-control").iter().collect();
    assert_eq!(cache, ["max-age=0, must-revalidate, private", "max-age=3600, private"]);
    // it's a mosaic without a poster
    let mosaic = server.get_as(&user(&[]), &format!("{ROUTE}/{lib2}/thumbnail")).await;
    assert_eq!(
        (mosaic.status.as_u16(), mosaic.header("content-type")),
        (200, Some("image/jpeg"))
    );
    let html = [("accept", "text/html")];
    let mut refused = request(Method::GET, &format!("{ROUTE}/{lib2}/thumbnail"), &html, "");
    refused.extensions_mut().insert(KomgaPrincipal::new(user(&[])));
    assert_eq!(server.send(refused).await.status, 406);

    // a poster of another collection
    let of_other = format!("{ROUTE}/{lib2}/thumbnails/{id}");
    assert_eq!(server.get_as(&user(&[]), &of_other).await.status, 400);
    assert_eq!(
        server.send_as(&admin(), Method::DELETE, &of_other, "").await.status,
        400
    );
    let path = format!("{of_other}/selected");
    assert_eq!(server.send_as(&admin(), Method::PUT, &path, "").await.status, 400);
    for (method, path) in [
        (Method::GET, "nope"),
        (Method::DELETE, "nope"),
        (Method::PUT, "nope/selected"),
    ] {
        let path = format!("{posters}/{path}");
        assert_eq!(server.send_as(&admin(), method, &path, "").await.status, 404, "{path}");
    }
    let path = format!("{posters}/{second}");
    assert_eq!(server.send_as(&admin(), Method::DELETE, &path, "").await.status, 202);
    assert_eq!(selected().await, [id]);
}

/// Unlike Komga, which removes what this administrator can't see.
#[tokio::test]
async fn hidden_series_stay_in_collections_when_other_values_change() {
    let (server, collections, ids) = setup().await;
    let series = dao::series::find_all(&mut server.state.db.read().await.unwrap()).await;
    for hidden in series.unwrap().iter().filter(|s| s.library_id == "2") {
        server.restrict_series(hidden, Some(18), &[]).await;
    }
    let user = KomgaUser {
        roles: [UserRole::Admin].into(),
        ..restricted(Some((16, AllowExclude::Exclude)), &[], &[])
    };
    let path = format!("{ROUTE}/{}", collections[2]);
    let series_ids = async |user: &KomgaUser| server.get_as(user, &path).await.json()["seriesIds"].clone();
    assert_eq!(series_ids(&user).await, json!(ids[..5]));
    let answer = server.send_as(&user, Method::PATCH, &path, r#"{"name":"new"}"#).await;
    assert_eq!(answer.status, 204);
    assert_eq!(series_ids(&admin()).await, json!(ids));
    assert_eq!(server.get_as(&admin(), &path).await.json()["name"], "new");
}
