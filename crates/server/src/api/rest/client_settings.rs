//! Ports `ClientSettingsController.kt`.
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::json::{JsonBody, JsonMap};
use crate::web::negotiation::{JSON, produces};
use crate::web::security::KomgaPrincipal;
use crate::web::validation::Violations;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, patch};
use axum::{Json, Router};
use komga_core::model::UserRole;
use komga_db::dao::client_settings::{self as dao, ClientSettingDto};
use regex::Regex;
use serde::Deserialize;
use std::sync::LazyLock;

const KEY_REGEX: &str = r"^[a-z](?:[a-z0-9_-]*[a-z0-9])*(?:\.[a-z0-9](?:[a-z0-9_-]*[a-z0-9])*)*$";

pub fn router() -> Router<AppState> {
    let global = patch(save_global_setting).delete(delete_global_settings);
    let user = patch(save_user_setting).delete(delete_user_settings);
    let routes = Router::new()
        .route("/api/v1/client-settings/global/list", get(get_global_settings))
        .route("/api/v1/client-settings/user/list", get(get_user_settings))
        .route("/api/v1/client-settings/global", global)
        .route("/api/v1/client-settings/user", user);
    produces(JSON, routes)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClientSettingGlobalUpdateDto {
    value: String,
    allow_unauthorized: bool,
}

#[derive(Debug, Deserialize)]
struct ClientSettingUserUpdateDto {
    value: String,
}

/// A null value is a violation, and not a parse error.
type Settings<T> = JsonBody<JsonMap<Option<T>>>;

/// Public: without a user, only some of the settings are returned.
async fn get_global_settings(
    State(state): State<AppState>,
    principal: Option<KomgaPrincipal>,
) -> Result<Json<JsonMap<ClientSettingDto>>, ApiError> {
    let mut c = state.db.read().await?;
    Ok(Json(dao::find_all_global(&mut c, principal.is_none()).await?))
}

async fn get_user_settings(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
) -> Result<Json<JsonMap<ClientSettingDto>>, ApiError> {
    let mut c = state.db.read().await?;
    Ok(Json(dao::find_all_user(&mut c, &principal.user.id).await?))
}

async fn save_global_setting(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    JsonBody(new_settings): Settings<ClientSettingGlobalUpdateDto>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    validate("saveGlobalSetting", &new_settings, |s| &s.value)?;
    let mut c = state.db.begin().await?;
    for (key, setting) in new_settings {
        if let Some(setting) = setting {
            dao::save_global(&mut c, &key, &setting.value, setting.allow_unauthorized).await?;
        }
    }
    c.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn save_user_setting(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    JsonBody(new_settings): Settings<ClientSettingUserUpdateDto>,
) -> Result<StatusCode, ApiError> {
    validate("saveUserSetting", &new_settings, |s| &s.value)?;
    let mut c = state.db.begin().await?;
    for (key, setting) in new_settings {
        if let Some(setting) = setting {
            dao::save_for_user(&mut c, &principal.user.id, &key, &setting.value).await?;
        }
    }
    c.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_global_settings(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    JsonBody(keys): JsonBody<Vec<Option<String>>>,
) -> Result<StatusCode, ApiError> {
    principal.require(UserRole::Admin)?;
    let keys = validate_keys("deleteGlobalSettings", keys)?;
    dao::delete_global_by_keys(&mut state.db.write().await?, &keys).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_user_settings(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    JsonBody(keys): JsonBody<Vec<Option<String>>>,
) -> Result<StatusCode, ApiError> {
    let keys = validate_keys("deleteUserSettings", keys)?;
    let mut c = state.db.write().await?;
    dao::delete_by_user_id_and_keys(&mut c, &principal.user.id, &keys).await?;
    Ok(StatusCode::NO_CONTENT)
}

fn check_key(violations: &mut Violations, field: &str, key: &str) {
    static PATTERN: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(KEY_REGEX).ok());
    match &*PATTERN {
        Some(pattern) => violations.pattern(field, Some(key), pattern, KEY_REGEX),
        None => violations.add(field, "can't be checked"),
    }
}

fn validate<T>(method: &str, settings: &JsonMap<Option<T>>, value: impl Fn(&T) -> &String) -> Result<(), ApiError> {
    let mut violations = Violations::default();
    for (key, setting) in settings {
        check_key(
            &mut violations,
            &format!("{method}.newSettings<K>[{key}].<map key>"),
            key,
        );
        let field = format!("{method}.newSettings[{key}]");
        match setting {
            Some(setting) => violations.not_blank(&format!("{field}.value"), value(setting)),
            None => violations.add(format!("{field}.<map value>"), "must not be null"),
        }
    }
    violations.into_result()
}

/// Nulls are ignored.
fn validate_keys(method: &str, keys: Vec<Option<String>>) -> Result<Vec<String>, ApiError> {
    let keys: Vec<String> = keys.into_iter().flatten().collect();
    let mut violations = Violations::default();
    for key in &keys {
        check_key(
            &mut violations,
            &format!("{method}.keysToDelete[].<iterable element>"),
            key,
        );
    }
    violations.into_result()?;
    Ok(keys)
}
