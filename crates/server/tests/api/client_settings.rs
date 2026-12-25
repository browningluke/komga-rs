//! Ports `ClientSettingsControllerTest.kt`.
use super::*;
use serde_json::json;

const GLOBAL: &str = "/api/v1/client-settings/global";
const USER: &str = "/api/v1/client-settings/user";

const VALID_KEYS: &[&str] = &[
    "single",
    "one.two",
    "one.with-dash",
    "one.with_underscore",
    "one.two.three-four_five",
    "start2",
    "start2.0value",
    "start2.value2",
    "start_2.value2",
    "start-2.value2",
];

const INVALID_KEYS: &[&str] = &[
    "UPPERCASE",
    "   ",
    "",
    "symbols!",
    "two..dots",
    ".start.with.dot",
    "end.with.dot.",
    "setting.-secondstartwithdash",
    "setting.secondendwithdash-",
    "setting.secondendwithunderscore_",
    "-first",
    "_first",
    "first-",
    "first_",
    ".",
    "line\n",
];

#[tokio::test]
async fn settings_are_shown_and_changed_by_the_right_users() {
    let server = Server::new(&[]).await;
    let user = server.add_user("user@example.org", &[]).await;
    let admin = server.add_user("admin@example.org", &[UserRole::Admin]).await;
    let body = r#"{"forall": {"value": "a", "allowUnauthorized": true},
                   "restricted": {"value": "b", "allowUnauthorized": false}}"#;
    let headers = [("content-type", "application/json")];
    let answer = server.send(request(Method::PATCH, GLOBAL, &headers, body)).await;
    assert_eq!(answer.status, 401);
    assert_eq!(server.send_as(&user, Method::PATCH, GLOBAL, body).await.status, 403);
    assert_eq!(server.send_as(&admin, Method::PATCH, GLOBAL, body).await.status, 204);

    // the role is checked before the content
    let invalid = r#"{"KEY": {"value": "", "allowUnauthorized": true}}"#;
    assert_eq!(server.send_as(&user, Method::PATCH, GLOBAL, invalid).await.status, 403);
    assert_eq!(
        server.send_as(&user, Method::DELETE, GLOBAL, r#"["KEY"]"#).await.status,
        403
    );

    let list = format!("{GLOBAL}/list");
    let forall = r#""forall":{"value":"a","allowUnauthorized":true}"#;
    assert_eq!(server.get(&list, &[]).await.body, format!("{{{forall}}}"));
    let all = format!(r#"{{{forall},"restricted":{{"value":"b","allowUnauthorized":false}}}}"#);
    assert_eq!(server.send_as(&user, Method::GET, &list, "").await.body, all);

    let keys = r#"["forall"]"#;
    assert_eq!(server.send_as(&user, Method::DELETE, GLOBAL, keys).await.status, 403);
    assert_eq!(server.send_as(&admin, Method::DELETE, GLOBAL, keys).await.status, 204);
    assert_eq!(server.get(&list, &[]).await.body, "{}");

    // each user has their own
    let body = r#"{"key": {"value": "c"}}"#;
    assert_eq!(server.send_as(&user, Method::PATCH, USER, body).await.status, 204);
    let list = format!("{USER}/list");
    assert_eq!(
        server.send_as(&user, Method::GET, &list, "").await.body,
        r#"{"key":{"value":"c"}}"#
    );
    assert_eq!(server.send_as(&admin, Method::GET, &list, "").await.body, "{}");
    let answer = server.send_as(&user, Method::DELETE, USER, r#"["key", "other"]"#).await;
    assert_eq!(answer.status, 204);
    assert_eq!(server.send_as(&user, Method::GET, &list, "").await.body, "{}");
}

#[tokio::test]
async fn keys_are_validated() {
    let server = Server::new(&[]).await;
    let admin = server.add_user("admin@example.org", &[UserRole::Admin]).await;
    for (keys, patched, deleted) in [(VALID_KEYS, 204, 204), (INVALID_KEYS, 400, 400)] {
        for key in keys {
            let body = json!({*key: {"value": "value", "allowUnauthorized": false}}).to_string();
            for path in [GLOBAL, USER] {
                let answer = server.send_as(&admin, Method::PATCH, path, &body).await;
                assert_eq!(answer.status, patched, "{key:?}");
                let answer = server
                    .send_as(&admin, Method::DELETE, path, &json!([key]).to_string())
                    .await;
                assert_eq!(answer.status, deleted, "{key:?}");
            }
        }
    }
}

#[tokio::test]
async fn values_are_validated() {
    let server = Server::new(&[]).await;
    let admin = server.add_user("admin@example.org", &[UserRole::Admin]).await;
    for (path, value) in [
        (USER, "null"),
        (USER, r#"{"value": null}"#),
        (USER, r#"{"value": "   "}"#),
        (USER, r#"{"value": ""}"#),
        (GLOBAL, "null"),
        (GLOBAL, r#"{"value": "1", "allowUnauthorized": null}"#),
        (GLOBAL, r#"{"value": "1"}"#),
        (GLOBAL, r#"{"value": " ", "allowUnauthorized": true}"#),
        (GLOBAL, r#"{"value": null, "allowUnauthorized": false}"#),
    ] {
        let body = format!(r#"{{"key": {value}}}"#);
        let answer = server.send_as(&admin, Method::PATCH, path, &body).await;
        assert_eq!(answer.status, 400, "{path} {value}");
    }

    // names and messages are the ones of the original
    let body = r#"{"A": {"value": " ", "allowUnauthorized": false}, "b": null}"#;
    let answer = server.send_as(&admin, Method::PATCH, GLOBAL, body).await;
    let pattern = r#"must match "^[a-z](?:[a-z0-9_-]*[a-z0-9])*(?:\.[a-z0-9](?:[a-z0-9_-]*[a-z0-9])*)*$""#;
    let expected = json!({"violations": [
        {"fieldName": "saveGlobalSetting.newSettings<K>[A].<map key>", "message": pattern},
        {"fieldName": "saveGlobalSetting.newSettings[A].value", "message": "must not be blank"},
        {"fieldName": "saveGlobalSetting.newSettings[b].<map value>", "message": "must not be null"},
    ]});
    assert_eq!(answer.json(), expected);
}
