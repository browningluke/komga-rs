//! `HistoricalEventController.kt` and `SyncPointController.kt`, which have no tests in Kotlin.
use super::*;
use komga_core::model::{Book, HistoricalEvent};
use komga_db::dao::{historical_event, sync_point};
use sea_query::Condition;

#[tokio::test]
async fn history_is_only_for_admins() {
    let server = Server::new(&[]).await;
    let path = "/api/v1/history";
    assert_eq!(server.get(path, &[]).await.status, 401);
    assert_eq!(server.send_as(&user(&[]), Method::GET, path, "").await.status, 403);

    let book = Book::new("x", "file:/x.cbz", "2020-01-31T10:00:00".parse().unwrap());
    let mut c = server.state.db.begin().await.unwrap();
    for (day, reason) in [(1, "old"), (3, "new"), (2, "middle")] {
        let event = HistoricalEvent {
            timestamp: format!("2020-01-0{day}T10:00:00.5").parse().unwrap(),
            ..HistoricalEvent::book_file_deleted(&book, reason)
        };
        historical_event::insert(&mut c, &event).await.unwrap();
    }
    c.commit().await.unwrap();
    let admin = user(&[UserRole::Admin]);
    let reasons = async |query: &str| {
        let answer = server
            .send_as(&admin, Method::GET, &format!("{path}?{query}"), "")
            .await;
        let json = answer.json();
        let events = json["content"].as_array().unwrap().clone();
        let reasons = events
            .iter()
            .map(|e| e["properties"]["reason"].as_str().unwrap().to_string());
        reasons.collect::<Vec<_>>().join(" ")
    };
    assert_eq!(reasons("").await, "new middle old");
    assert_eq!(reasons("sort=timestamp,asc&size=2").await, "old middle");
    let answer = server.send_as(&admin, Method::GET, &format!("{path}?size=1"), "").await;
    let event = &answer.json()["content"][0];
    assert_eq!(event["timestamp"], "2020-01-03T10:00:00.5");
    let names: Vec<_> = event.as_object().unwrap().keys().cloned().collect();
    assert_eq!(names, ["id", "type", "timestamp", "bookId", "seriesId", "properties"]);
}

#[tokio::test]
async fn sync_points_are_deleted_for_all_keys_or_some() {
    let server = Server::new(&[]).await;
    let path = "/api/v1/syncpoints/me";
    let answer = server.send(request(Method::DELETE, path, &[], "")).await;
    assert_eq!(answer.status, 401);

    let user = server.add_user("user@example.org", &[]).await;
    let other = server.add_user("other@example.org", &[]).await;
    let mut keys = vec![];
    for comment in ["a", "b", "c"] {
        let key = server
            .state
            .user_lifecycle
            .create_api_key(&user, comment)
            .await
            .unwrap();
        keys.push(key.unwrap().id);
    }
    let mut ids = vec![];
    let mut c = server.state.db.begin().await.unwrap();
    let owners = [
        (&user, Some(&keys[0])),
        (&user, Some(&keys[1])),
        (&user, Some(&keys[2])),
        (&other, None),
    ];
    for (owner, key) in owners {
        let created = sync_point::create(&mut c, key.map(String::as_str), &owner.id, Condition::all()).await;
        ids.push(created.unwrap().id);
    }
    c.commit().await.unwrap();
    let remaining = async || {
        let mut c = server.state.db.read().await.unwrap();
        let mut remaining = vec![];
        for (index, id) in ids.iter().enumerate() {
            if sync_point::find_by_id_or_null(&mut c, id).await.unwrap().is_some() {
                remaining.push(index);
            }
        }
        remaining
    };
    assert_eq!(remaining().await, [0, 1, 2, 3]);
    let some = format!("{path}?key_id={}&key_id={}", keys[0], keys[1]);
    assert_eq!(server.send_as(&user, Method::DELETE, &some, "").await.status, 204);
    assert_eq!(remaining().await, [2, 3]);
    assert_eq!(server.send_as(&user, Method::DELETE, path, "").await.status, 204);
    assert_eq!(remaining().await, [3]);
}
