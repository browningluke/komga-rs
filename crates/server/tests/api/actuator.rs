//! Ports `ActuatorTest.kt`, and tests the endpoints of Spring Boot which Komga and its web interfaces use.
use super::fixtures::*;
use super::*;
use komga_core::model::*;
use komga_db::dao;
use komga_service::metrics_publisher_controller::push_all_metrics;
use serde_json::json;
use std::time::Duration;

const V3: &str = "application/vnd.spring-boot.actuator.v3+json";

const ENDPOINTS: &[&str] = &[
    "/actuator",
    "/actuator/beans",
    "/actuator/env/x",
    "/actuator/info",
    "/actuator/metrics",
    "/actuator/metrics/komga.libraries",
    "/actuator/logfile",
];

#[tokio::test]
async fn endpoints_are_only_for_administrators() {
    let server = Server::new(&[]).await;
    for path in ENDPOINTS {
        assert_eq!(server.get(path, &[]).await.status, 401, "{path}");
        assert_eq!(server.get_as(&user(&[]), path).await.status, 403, "{path}");
    }
    let shutdown = "/actuator/shutdown";
    assert_eq!(server.send(request(Method::POST, shutdown, &[], "")).await.status, 401);
    let answer = server.send_as(&user(&[]), Method::POST, shutdown, "").await;
    assert_eq!(answer.status, 403);
    assert_eq!(server.get_as(&admin(), "/actuator").await.status, 200);
    // needs a JVM
    assert_eq!(server.get_as(&admin(), "/actuator/beans").await.status, 404);
    assert_eq!(server.get_as(&admin(), "/actuator/env/x").await.status, 404);
}

#[tokio::test]
async fn health_has_details_for_administrators() {
    let server = Server::new(&[]).await;
    let path = "/actuator/health";
    for answer in [server.get(path, &[]).await, server.get_as(&user(&[]), path).await] {
        assert_eq!(
            (answer.status.as_u16(), answer.body.as_str()),
            (200, r#"{"status":"UP"}"#)
        );
        assert_eq!(answer.header("content-type"), Some(V3));
    }
    assert_eq!(server.get(&format!("{path}/db"), &[]).await.status, 404);
    assert_eq!(server.get_as(&user(&[]), &format!("{path}/db")).await.status, 404);

    let health = server.get_as(&admin(), path).await.json();
    let names: Vec<_> = health["components"].as_object().unwrap().keys().collect();
    assert_eq!(names, ["db", "diskSpace", "ping", "ssl"]);
    let database = json!({"status": "UP", "details": {"database": "SQLite", "validationQuery": "isValid()"}});
    assert_eq!(health["components"]["db"]["components"]["sqliteDataSourceRW"], database);
    let one = server.get_as(&admin(), &format!("{path}/db/tasksDataSourceRO")).await;
    assert_eq!(one.json(), database);
    for unknown in ["nope", "db/nope", "ping/nope"] {
        let answer = server.get_as(&admin(), &format!("{path}/{unknown}")).await;
        assert_eq!((answer.status.as_u16(), answer.body.as_str()), (404, ""), "{unknown}");
    }
}

#[tokio::test]
async fn health_is_down_without_the_database() {
    let server = Server::new(&[("management.endpoint.health.show-details", "always")]).await;
    server.state.services.databases.tasks.close().await;
    let answer = server.get("/actuator/health", &[]).await;
    assert_eq!(answer.status, 503);
    let health = answer.json();
    assert_eq!(health["status"], "DOWN");
    let db = &health["components"]["db"];
    assert_eq!(
        (&db["status"], &health["components"]["ping"]["status"]),
        (&json!("DOWN"), &json!("UP"))
    );
    assert!(db["components"]["tasksDataSourceRW"]["details"]["error"].is_string());
    assert_eq!(db["components"]["sqliteDataSourceRW"]["status"], "UP");
    assert_eq!(server.get("/actuator/health/db", &[]).await.status, 503);
    assert_eq!(server.get("/actuator/health/ping", &[]).await.status, 200);
}

#[tokio::test]
async fn health_is_up_while_something_writes() {
    let server = Server::new(&[]).await;
    let databases = &server.state.services.databases;
    let _writes = (
        databases.main.begin().await.unwrap(),
        databases.tasks.begin().await.unwrap(),
    );
    let start = std::time::Instant::now();
    assert_eq!(server.get("/actuator/health", &[]).await.status, 200);
    assert!(start.elapsed().as_secs() < 3, "{:?}", start.elapsed());
}

#[tokio::test]
async fn info_has_what_the_web_interfaces_show() {
    let server = Server::new(&[]).await;
    let info = server.get_as(&admin(), "/actuator/info").await.json();
    assert_eq!(info["build"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(info["git"]["branch"].is_string() && info["git"]["commit"]["id"].is_string());
    assert_eq!(info["os"]["name"], "Linux");
}

#[tokio::test]
async fn links_are_for_the_exposed_endpoints() {
    let links = async |settings: &[(&str, &str)], path: &str| {
        let server = Server::new(settings).await;
        let json = server.get_as(&admin(), path).await.json();
        let links = json["_links"].as_object().unwrap().clone();
        links
            .into_iter()
            .map(|(k, v)| (k, v["href"].as_str().unwrap().to_owned()))
            .collect::<Vec<_>>()
    };
    let all = links(&[], "/actuator").await;
    let names: Vec<_> = all.iter().map(|(name, _)| name.as_str()).collect();
    let expected = "self health health-path info shutdown logfile metrics-requiredMetricName metrics";
    assert_eq!(names.join(" "), expected);
    assert_eq!(all[2].1, "http://komga/actuator/health/{*path}");

    let settings = [
        ("management.endpoints.web.exposure.include", "health,shutdown,info"),
        ("management.endpoint.shutdown.access", "read-only"),
        ("management.endpoints.web.base-path", "/manage"),
        ("server.servlet.context-path", "/komga"),
    ];
    let some = links(&settings, "/komga/manage").await;
    let hrefs: Vec<_> = some.iter().map(|(_, href)| href.as_str()).collect();
    let base = "http://komga/komga/manage";
    let expected = ["", "/health", "/health/{*path}", "/info"].map(|p| format!("{base}{p}"));
    assert_eq!(hrefs, expected);
    let server = Server::new(&settings).await;
    let answer = server
        .send_as(&admin(), Method::POST, "/komga/manage/shutdown", "")
        .await;
    assert_ne!(answer.status, 200);
    assert!(!server.state.shutdown.is_cancelled());
    assert_eq!(server.get("/komga/manage/info", &[]).await.status, 401);
}

#[tokio::test]
async fn nothing_is_public_without_a_base_path() {
    let server = Server::new(&[("management.endpoints.web.base-path", "/")]).await;
    for path in ["/info", "/metrics", "/logfile"] {
        let answer = server.get(path, &[]).await;
        assert!(
            answer
                .header("content-type")
                .is_none_or(|t| t != V3 && !t.starts_with("text/plain"))
        );
    }
    server.send(request(Method::POST, "/shutdown", &[], "")).await;
    assert!(!server.state.shutdown.is_cancelled());
}

#[tokio::test]
async fn metrics_count_entities_by_library() {
    let server = Server::new(&[]).await;
    let metric = async |name: &str| server.get_as(&admin(), &format!("/actuator/metrics/{name}")).await;
    push_all_metrics(&server.state.services).await.unwrap();
    let answer = metric("komga.books").await;
    assert_eq!((answer.status.as_u16(), answer.body.as_str()), (404, ""));

    server.add_library("1", "library1", "file:/library1").await;
    server.add_library("2", "library2", "file:/library2").await;
    server.add_series("1", "a", &["1", "2"]).await;
    server.add_series("2", "b", &["1"]).await;
    push_all_metrics(&server.state.services).await.unwrap();
    let answer = metric("komga.books").await;
    assert_eq!(
        answer.body,
        r#"{"name":"komga.books","description":"The number of books","baseUnit":"count","measurements":[{"statistic":"VALUE","value":3.0}],"availableTags":[{"tag":"library","values":["1","2"]}]}"#
    );
    assert_eq!(answer.header("content-type"), Some(V3));
    let one = metric("komga.books?tag=library:1").await.json();
    assert_eq!(
        (&one["measurements"][0]["value"], &one["availableTags"]),
        (&json!(2.0), &json!([]))
    );
    assert_eq!(metric("komga.libraries").await.json()["measurements"][0]["value"], 2.0);
    assert_eq!(metric("komga.books?tag=library:nope").await.status, 404);
    assert_eq!(metric("komga.libraries?tag=library:1").await.status, 404);
    assert_eq!(metric("nope").await.status, 404);
    let answer = metric("komga.books?tag=library").await;
    assert_eq!(answer.status, 400);
    assert_eq!(
        answer.json()["message"],
        "Each tag parameter must be in the form 'key:value'"
    );

    let names = server.get_as(&admin(), "/actuator/metrics").await.json();
    let names: Vec<_> = names["names"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap())
        .collect();
    let expected = "komga.books komga.books.filesize komga.collections komga.libraries komga.readlists komga.series \
                    komga.tasks.execution komga.tasks.failure";
    assert_eq!(names.join(" "), expected);
}

#[tokio::test]
async fn metrics_follow_tasks_and_events() {
    let server = Server::new(&[]).await;
    let s = &server.state.services;
    let value = async |path: &str| {
        let json = server.get_as(&admin(), &format!("/actuator/metrics/{path}")).await;
        (json.status == 200).then(|| json.json()["measurements"].clone())
    };
    let zero = json!([{"statistic": "COUNT", "value": 0.0}, {"statistic": "TOTAL_TIME", "value": 0.0}, {"statistic": "MAX", "value": 0.0}]);
    assert_eq!(value("komga.tasks.execution").await, Some(zero));
    s.start().await.unwrap();
    // the search index is made by a task, and the library is added after the first count
    let library = Library::new("library", "file:/nonexistent");
    let mut c = server.state.db.begin().await.unwrap();
    dao::library::insert(&mut c, &library).await.unwrap();
    c.commit().await.unwrap();
    s.events
        .publish(komga_core::event::DomainEvent::LibraryAdded(library.clone()));
    s.task_emitter.scan_library(&library.id, false, 4).await.unwrap();

    for _ in 0..200 {
        let failed = value("komga.tasks.failure?tag=type:ScanLibrary").await;
        let built = value("komga.tasks.execution?tag=type:RebuildIndex").await;
        let libraries = value("komga.libraries").await.unwrap()[0]["value"] == 1.0;
        let scanned = value("komga.tasks.execution?tag=type:ScanLibrary").await;
        if let (true, Some(built)) = (libraries && (failed.is_some() || scanned.is_some()), built) {
            assert_eq!(built[0], json!({"statistic": "COUNT", "value": 1.0}));
            assert!(built[1]["value"].as_f64() > Some(0.0));
            s.shutdown().await;
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the metrics didn't change");
}

#[tokio::test]
async fn the_log_file_can_be_read() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("komga.log");
    let settings = [("logging.file.name", path.to_str().unwrap())];
    let server = Server::new(&settings).await;
    let url = "/actuator/logfile";
    assert_eq!(server.get_as(&admin(), url).await.status, 404);
    std::fs::write(&path, "first line\nsecond line\n").unwrap();
    let answer = server.get_as(&admin(), url).await;
    assert_eq!(
        (answer.status.as_u16(), answer.body.as_str()),
        (200, "first line\nsecond line\n")
    );
    assert_eq!(answer.header("content-type"), Some("text/plain;charset=UTF-8"));
    let mut request = request(Method::GET, url, &[("range", "bytes=0-4")], "");
    request.extensions_mut().insert(KomgaPrincipal::new(admin()));
    let answer = server.send(request).await;
    assert_eq!((answer.status.as_u16(), answer.body.as_str()), (206, "first"));
}

#[tokio::test]
async fn shutdown_stops_the_server() {
    let server = Server::new(&[]).await;
    let path = "/actuator/shutdown";
    assert_eq!(server.get_as(&admin(), path).await.status, 405);
    let answer = server.send_as(&admin(), Method::POST, path, "").await;
    assert_eq!(answer.json()["message"], "Shutting down, bye...");
    let stopped = server.state.shutdown.cancelled();
    tokio::time::timeout(Duration::from_secs(10), stopped).await.unwrap();
}
