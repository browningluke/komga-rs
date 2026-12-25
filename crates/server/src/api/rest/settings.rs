//! Ports `SettingsController.kt`, `SettingsDto.kt`, and `SettingsUpdateDto.kt`.
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::json::{Patch, ValidJson};
use crate::web::negotiation::{JSON, produces};
use crate::web::security::KomgaPrincipal;
use crate::web::validation::{Validate, Violations};
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use komga_core::model::{ThumbnailSize, UserRole};
use komga_service::settings::random_remember_me_key;
use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

pub fn router() -> Router<AppState> {
    let route = get(get_server_settings).patch(update_server_settings);
    produces(JSON, Router::new().route("/api/v1/settings", route))
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingsDto {
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    private: Option<PrivateSettingsDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_upload_file_size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_ui_as_default: Option<bool>,
}

/// Only for admins.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PrivateSettingsDto {
    delete_empty_collections: bool,
    delete_empty_read_lists: bool,
    remember_me_duration_days: i32,
    thumbnail_size: ThumbnailSize,
    task_pool_size: i32,
    server_port: SettingMultiSource<i32>,
    server_context_path: SettingMultiSource<String>,
    kobo_proxy: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    kobo_port: Option<i32>,
    kepubify_path: SettingMultiSource<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SettingMultiSource<T> {
    configuration_source: Option<T>,
    database_source: Option<T>,
    effective_value: Option<T>,
}

async fn get_server_settings(State(state): State<AppState>, principal: KomgaPrincipal) -> Json<SettingsDto> {
    let max_upload_file_size_bytes = state.config.multipart.max_file_size;
    if !principal.user.is_admin() {
        return Json(SettingsDto {
            max_upload_file_size_bytes,
            ..SettingsDto::default()
        });
    }
    let settings = state.settings.get();
    let server = &state.config.server;
    let kepub_converter = &state.services.kepub_converter;
    let private = PrivateSettingsDto {
        delete_empty_collections: settings.delete_empty_collections,
        delete_empty_read_lists: settings.delete_empty_read_lists,
        remember_me_duration_days: settings.remember_me_duration_days,
        thumbnail_size: settings.thumbnail_size,
        task_pool_size: settings.task_pool_size,
        server_port: SettingMultiSource {
            configuration_source: Some(state.configured_port.into()),
            database_source: settings.server_port,
            effective_value: Some(server.port.into()),
        },
        server_context_path: SettingMultiSource {
            configuration_source: state.configured_context_path.clone(),
            database_source: settings.server_context_path.clone(),
            effective_value: Some(server.context_path.clone().unwrap_or_default()),
        },
        kobo_proxy: settings.kobo_proxy,
        kobo_port: settings.kobo_port,
        kepubify_path: SettingMultiSource {
            configuration_source: kepub_converter.kepubify_configuration_path().map(String::from),
            database_source: settings.kepubify_path.clone(),
            effective_value: kepub_converter
                .kepubify_path()
                .map(|path| path.to_string_lossy().into_owned()),
        },
    };
    Json(SettingsDto {
        private: Some(private),
        max_upload_file_size_bytes,
        next_ui_as_default: Some(settings.next_ui_as_default),
    })
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SettingsUpdateDto {
    delete_empty_collections: Option<bool>,
    delete_empty_read_lists: Option<bool>,
    remember_me_duration_days: Option<i64>,
    renew_remember_me_key: Option<bool>,
    thumbnail_size: Option<ThumbnailSize>,
    task_pool_size: Option<i32>,
    server_port: Patch<i32>,
    server_context_path: Patch<String>,
    kobo_proxy: Option<bool>,
    kobo_port: Patch<i32>,
    kepubify_path: Patch<String>,
    next_ui_as_default: Option<bool>,
}

impl Validate for SettingsUpdateDto {
    fn validate(&self, violations: &mut Violations) {
        const SHOWN: &str = r"^/[\w-/]*[a-zA-Z0-9]$";
        // `\w` is only ASCII in Java
        static CONTEXT_PATH: LazyLock<Option<Regex>> =
            LazyLock::new(|| Regex::new(r"^/[a-zA-Z0-9_\-/]*[a-zA-Z0-9]$").ok());
        violations.positive("rememberMeDurationDays", self.remember_me_duration_days);
        violations.positive("taskPoolSize", self.task_pool_size.map(i64::from));
        for (name, port) in [("serverPort", &self.server_port), ("koboPort", &self.kobo_port)] {
            let port = port.as_ref().copied().map(i64::from);
            violations.positive(name, port);
            violations.max(name, port, 65535);
        }
        if let Some(pattern) = &*CONTEXT_PATH {
            let path = self.server_context_path.as_ref().map(String::as_str);
            violations.pattern("serverContextPath", path, pattern, SHOWN);
        }
    }
}

async fn update_server_settings(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    ValidJson(new): ValidJson<SettingsUpdateDto>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let update = state.settings.update(|settings| {
        fn set<T>(current: &mut T, new: Option<T>) {
            if let Some(new) = new {
                *current = new;
            }
        }
        set(&mut settings.delete_empty_collections, new.delete_empty_collections);
        set(&mut settings.delete_empty_read_lists, new.delete_empty_read_lists);
        let days = new.remember_me_duration_days.map(|d| d.min(i32::MAX.into()) as i32);
        set(&mut settings.remember_me_duration_days, days);
        if new.renew_remember_me_key == Some(true) {
            settings.remember_me_key = random_remember_me_key();
        }
        set(&mut settings.thumbnail_size, new.thumbnail_size);
        set(&mut settings.task_pool_size, new.task_pool_size);
        settings.server_port = new.server_port.or(settings.server_port);
        settings.server_context_path = new.server_context_path.or(settings.server_context_path.take());
        set(&mut settings.kobo_proxy, new.kobo_proxy);
        settings.kobo_port = new.kobo_port.or(settings.kobo_port);
        settings.kepubify_path = new.kepubify_path.or(settings.kepubify_path.take());
        set(&mut settings.next_ui_as_default, new.next_ui_as_default);
    });
    update.await.map_err(komga_core::Error::from)?;
    Ok(StatusCode::NO_CONTENT)
}
