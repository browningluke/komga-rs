//! Ports `SettingsControllerTest.kt`.
use super::*;
use komga_core::model::ThumbnailSize;
use komga_service::settings::Settings;
use serde_json::json;

const PATH: &str = "/api/v1/settings";

fn admin() -> KomgaUser {
    KomgaUser {
        roles: [UserRole::Admin].into(),
        ..KomgaUser::new("admin@example.org", "")
    }
}

/// With values which are not the default ones.
async fn server() -> Server {
    let server = Server::new(&[]).await;
    let update = server.state.settings.update(|s| {
        s.delete_empty_collections = true;
        s.delete_empty_read_lists = false;
        s.remember_me_duration_days = 5;
        s.thumbnail_size = ThumbnailSize::Large;
        s.task_pool_size = 4;
        s.server_port = Some(1234);
        s.server_context_path = Some("/example".into());
        s.kobo_port = Some(80);
    });
    update.await.unwrap();
    server
}

#[tokio::test]
async fn only_admins_see_all_settings() {
    let server = server().await;
    assert_eq!(server.get(PATH, &[]).await.status, 401);
    let user = KomgaUser::new("user@example.org", "");
    let answer = server.send_as(&user, Method::GET, PATH, "").await;
    assert_eq!(answer.body, r#"{"maxUploadFileSizeBytes":1048576}"#);
    let answer = server.send_as(&user, Method::PATCH, PATH, "{}").await;
    assert_eq!(answer.status, 403);

    let answer = server.send_as(&admin(), Method::GET, PATH, "").await;
    let expected = json!({
        "deleteEmptyCollections": true,
        "deleteEmptyReadLists": false,
        "rememberMeDurationDays": 5,
        "thumbnailSize": "LARGE",
        "taskPoolSize": 4,
        "serverPort": {"configurationSource": 25600, "databaseSource": 1234, "effectiveValue": 25600},
        "serverContextPath": {"configurationSource": null, "databaseSource": "/example", "effectiveValue": ""},
        "koboProxy": false,
        "koboPort": 80,
        "kepubifyPath": {"configurationSource": null, "databaseSource": null, "effectiveValue": null},
        "maxUploadFileSizeBytes": 1048576,
        "nextUiAsDefault": false,
    });
    // the order matters too
    assert_eq!(answer.body, expected.to_string());
}

#[tokio::test]
async fn given_admin_user_when_updating_settings_then_settings_are_updated() {
    let server = server().await;
    let before = server.state.settings.get();
    let body = r#"{"deleteEmptyCollections": false, "rememberMeDurationDays": 15, "renewRememberMeKey": true,
        "thumbnailSize": "MEDIUM", "taskPoolSize": 8, "serverPort": 5678,
        "serverContextPath": "/komga-hyphen/subpath123"}"#;
    let answer = server.send_as(&admin(), Method::PATCH, PATH, body).await;
    assert_eq!((answer.status.as_u16(), answer.body.as_str()), (204, ""));
    let after = server.state.settings.get();
    assert_ne!(after.remember_me_key, before.remember_me_key);
    let expected = Settings {
        delete_empty_collections: false,
        remember_me_key: after.remember_me_key.clone(),
        remember_me_duration_days: 15,
        thumbnail_size: ThumbnailSize::Medium,
        task_pool_size: 8,
        server_port: Some(5678),
        server_context_path: Some("/komga-hyphen/subpath123".into()),
        ..(*before).clone()
    };
    assert!(*after == expected);
}

#[tokio::test]
async fn given_admin_user_when_deleting_settings_then_deletable_settings_are_deleted() {
    let server = server().await;
    let before = server.state.settings.get();
    let body = r#"{"deleteEmptyCollections": null, "rememberMeDurationDays": null, "renewRememberMeKey": null,
        "thumbnailSize": null, "taskPoolSize": null, "serverPort": null, "serverContextPath": null}"#;
    let answer = server.send_as(&admin(), Method::PATCH, PATH, body).await;
    assert_eq!(answer.status, 204);
    let expected = Settings {
        server_port: None,
        server_context_path: None,
        ..(*before).clone()
    };
    assert!(*server.state.settings.get() == expected);
}

#[tokio::test]
async fn given_admin_user_when_updating_with_invalid_settings_then_returns_bad_request() {
    let server = server().await;
    let before = server.state.settings.get();
    for body in [
        r#"{"rememberMeDurationDays": 0}"#,
        r#"{"thumbnailSize": "HUGE"}"#,
        r#"{"taskPoolSize": 0}"#,
        r#"{"serverPort": 0}"#,
        r#"{"serverPort": -5}"#,
        r#"{"serverPort": 65536}"#,
        r#"{"koboPort": 65536}"#,
        r#"{"serverContextPath": "noSlashBegin"}"#,
        r#"{"serverContextPath": "/slashEnd/"}"#,
        r#"{"serverContextPath": "/invalid=character"}"#,
        r#"{"serverContextPath": "/invalid/end-"}"#,
        r#"{"serverContextPath": "/invalid/end_"}"#,
        r#"{"serverContextPath": "/日本語"}"#,
    ] {
        let answer = server.send_as(&admin(), Method::PATCH, PATH, body).await;
        assert_eq!(answer.status, 400, "{body}");
    }
    assert!(*server.state.settings.get() == *before);
}

/// Ports the behaviour of `WebServerConfiguration.kt`.
#[tokio::test]
async fn settings_of_the_database_replace_the_configuration() {
    let directory = tempfile::tempdir().unwrap();
    let config_dir = directory.path().to_str().unwrap();
    let load = async || {
        let settings = [("komga.config-dir", config_dir), ("server.port", "8000")];
        let settings = settings.map(|(k, v)| (k.to_string(), v.to_string()));
        let config = Config::load_from(&[], settings, directory.path()).unwrap();
        AppState::with_web_interfaces(config, directory.path().into())
            .await
            .unwrap()
    };
    let effective = |state: &AppState| (state.config.server.port, state.config.server.context_path.clone());
    let state = load().await;
    assert_eq!(effective(&state), (8000, None));
    let change = |port, path: &str| {
        let path = path.to_string();
        move |s: &mut Settings| {
            s.server_port = Some(port);
            s.server_context_path = Some(path);
        }
    };
    state.settings.update(change(9000, "/komga")).await.unwrap();
    // only after a restart
    assert_eq!(effective(&state), (8000, None));
    let state = load().await;
    assert_eq!(effective(&state), (9000, Some("/komga".into())));
    assert_eq!(state.configured_port, 8000);

    state.settings.update(change(1, "/invalid/")).await.unwrap();
    assert_eq!(effective(&load().await), (8000, None));
}
