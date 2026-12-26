//! Ports `UserController.kt`, and its DTOs.
use super::dto::UserDto;
use crate::state::AppState;
use crate::web::authentication::CurrentSession;
use crate::web::error::ApiError;
use crate::web::json::{PageJson, Patch, ValidJson, date_time, zoned_date_time};
use crate::web::negotiation::{JSON, produces};
use crate::web::params::Params;
use crate::web::security::{KomgaPrincipal, forbidden};
use crate::web::validation::{Validate, Violations};
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, patch};
use axum::{Extension, Json, Router};
use chrono::{DateTime, NaiveDateTime, Utc};
use indexmap::IndexSet;
use komga_core::model::{
    AgeRestriction, AllowExclude, ApiKey, AuthenticationActivity, ContentRestrictions, KomgaUser, UserRole,
};
use komga_core::page::{Page, Pageable, SortOrder};
use komga_db::dao::{authentication_activity, komga_user, library};
use serde::{Deserialize, Serialize};

pub fn router() -> Router<AppState> {
    let routes = Router::new()
        .route("/api/v2/users", get(get_users).post(add_user))
        .route("/api/v2/users/me", get(get_current_user))
        .route("/api/v2/users/me/password", patch(update_password_for_current_user))
        .route(
            "/api/v2/users/me/authentication-activity",
            get(get_authentication_activity_for_current_user),
        )
        .route(
            "/api/v2/users/me/api-keys",
            get(get_api_keys_for_current_user).post(create_api_key_for_current_user),
        )
        .route("/api/v2/users/me/api-keys/{keyId}", delete(delete_api_key_by_key_id))
        .route(
            "/api/v2/users/authentication-activity",
            get(get_authentication_activity),
        )
        .route("/api/v2/users/{id}", delete(delete_user_by_id).patch(update_user_by_id))
        .route("/api/v2/users/{id}/password", patch(update_password_by_user_id))
        .route(
            "/api/v2/users/{id}/authentication-activity/latest",
            get(get_latest_authentication_activity_by_user_id),
        );
    produces(JSON, routes)
}

fn is_demo(state: &AppState) -> bool {
    state.config.profiles.iter().any(|p| p == "demo")
}

/// Some things are only for admins on the public demo.
fn check_demo(state: &AppState, principal: &KomgaPrincipal) -> Result<(), ApiError> {
    match is_demo(state) && !principal.user.is_admin() {
        true => Err(StatusCode::FORBIDDEN.into()),
        false => Ok(()),
    }
}

/// `hasRole('ADMIN') and #principal.user.id != #id`: nobody can remove their own rights by mistake.
fn require_admin_of_other(principal: &KomgaPrincipal, id: &str) -> Result<(), ApiError> {
    match principal.user.id == id {
        true => Err(forbidden()),
        false => principal.require(UserRole::Admin),
    }
}

fn require_admin_or_self(principal: &KomgaPrincipal, id: &str) -> Result<(), ApiError> {
    match principal.user.id == id {
        true => Ok(()),
        false => principal.require(UserRole::Admin),
    }
}

async fn find_user(state: &AppState, id: &str) -> Result<KomgaUser, ApiError> {
    let user = komga_user::find_by_id_or_null(&mut state.db.read().await?, id).await?;
    user.ok_or_else(|| StatusCode::NOT_FOUND.into())
}

/// `remember-me` is used by the authentication, but an invalid value is an error here.
async fn get_current_user(principal: KomgaPrincipal, params: Params) -> Result<Json<UserDto>, ApiError> {
    params.opt_bool("remember-me")?;
    Ok(Json(UserDto::from(&*principal.user)))
}

#[derive(Deserialize)]
struct PasswordUpdateDto {
    password: String,
}

impl Validate for PasswordUpdateDto {
    fn validate(&self, violations: &mut Violations) {
        violations.not_blank("password", &self.password);
    }
}

/// Users stay logged in when they change their own password, but unlike in the original, only on this device: someone
/// else could know the old one.
async fn update_own_password(
    state: &AppState,
    user: &KomgaUser,
    password: &str,
    session: Option<Extension<CurrentSession>>,
) -> Result<(), ApiError> {
    state.user_lifecycle.update_password(user, password, false).await?;
    let id = session.as_ref().map(|s| s.0.0.as_str());
    let count = state.sessions.delete_others_by_user_id(&user.id, id).await?;
    tracing::info!("Deleted {count} other sessions of user: {}", user.email);
    Ok(())
}

async fn update_password_for_current_user(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    session: Option<Extension<CurrentSession>>,
    ValidJson(new_password): ValidJson<PasswordUpdateDto>,
) -> Result<StatusCode, ApiError> {
    if is_demo(&state) {
        return Err(StatusCode::FORBIDDEN.into());
    }
    // the one of the request can be outdated
    let user = find_user(&state, &principal.user.id).await?;
    update_own_password(&state, &user, &new_password.password, session).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn get_users(State(state): State<AppState>, principal: KomgaPrincipal) -> Result<Json<Vec<UserDto>>, ApiError> {
    principal.require(UserRole::Admin)?;
    let users = komga_user::find_all(&mut state.db.read().await?).await?;
    Ok(Json(users.iter().map(UserDto::from).collect()))
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
enum AllowExcludeDto {
    #[serde(rename = "ALLOW_ONLY")]
    AllowOnly,
    #[serde(rename = "EXCLUDE")]
    Exclude,
    #[serde(rename = "NONE")]
    None,
}

#[derive(Clone, Copy, Debug, Deserialize)]
struct AgeRestrictionUpdateDto {
    age: i32,
    restriction: AllowExcludeDto,
}

impl AgeRestrictionUpdateDto {
    fn validate(age_restriction: Option<&Self>, violations: &mut Violations) {
        violations.positive_or_zero("ageRestriction.age", age_restriction.map(|a| a.age.into()));
    }

    fn to_domain(self) -> Option<AgeRestriction> {
        let restriction = match self.restriction {
            AllowExcludeDto::AllowOnly => AllowExclude::AllowOnly,
            AllowExcludeDto::Exclude => AllowExclude::Exclude,
            AllowExcludeDto::None => return None,
        };
        Some(AgeRestriction {
            age: self.age,
            restriction,
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SharedLibrariesUpdateDto {
    all: bool,
    library_ids: Vec<String>,
}

impl SharedLibrariesUpdateDto {
    /// Whether all libraries are shared, and the ids of the ones which exist.
    async fn resolve(&self, state: &AppState) -> Result<(bool, IndexSet<String>), ApiError> {
        if self.all {
            return Ok((true, IndexSet::new()));
        }
        let libraries = library::find_all_by_ids(&mut state.db.read().await?, &self.library_ids).await?;
        Ok((false, libraries.into_iter().map(|l| l.id).collect()))
    }
}

/// Ports `UserRoles.valuesOf`: unknown names are ignored.
fn roles_of(names: &[String]) -> IndexSet<UserRole> {
    names.iter().filter_map(|name| name.parse().ok()).collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UserCreationDto {
    email: String,
    password: String,
    #[serde(default)]
    roles: Vec<String>,
    age_restriction: Option<AgeRestrictionUpdateDto>,
    labels_allow: Option<Vec<String>>,
    labels_exclude: Option<Vec<String>>,
    shared_libraries: Option<SharedLibrariesUpdateDto>,
}

impl Validate for UserCreationDto {
    fn validate(&self, violations: &mut Violations) {
        violations.email("email", &self.email);
        violations.not_blank("password", &self.password);
        AgeRestrictionUpdateDto::validate(self.age_restriction.as_ref(), violations);
    }
}

async fn add_user(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    ValidJson(new_user): ValidJson<UserCreationDto>,
) -> Result<(StatusCode, Json<UserDto>), ApiError> {
    principal.require(UserRole::Admin)?;
    let (shared_all_libraries, shared_libraries_ids) = match &new_user.shared_libraries {
        Some(shared) => shared.resolve(&state).await?,
        // existing clients don't send it
        None => (true, IndexSet::new()),
    };
    let user = KomgaUser {
        roles: roles_of(&new_user.roles),
        shared_all_libraries,
        shared_libraries_ids,
        restrictions: ContentRestrictions::new(
            new_user.age_restriction.and_then(AgeRestrictionUpdateDto::to_domain),
            new_user.labels_allow.unwrap_or_default(),
            new_user.labels_exclude.unwrap_or_default(),
        ),
        ..KomgaUser::new(new_user.email, new_user.password)
    };
    let user = state.user_lifecycle.create_user(user).await?;
    Ok((StatusCode::CREATED, Json(UserDto::from(&user))))
}

async fn delete_user_by_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
) -> Result<StatusCode, ApiError> {
    require_admin_of_other(&principal, &id)?;
    let user = find_user(&state, &id).await?;
    state.user_lifecycle.delete_user(&user).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct UserUpdateDto {
    age_restriction: Patch<AgeRestrictionUpdateDto>,
    labels_allow: Patch<Vec<String>>,
    labels_exclude: Patch<Vec<String>>,
    roles: Patch<Vec<String>>,
    shared_libraries: Patch<SharedLibrariesUpdateDto>,
}

impl Validate for UserUpdateDto {
    fn validate(&self, violations: &mut Violations) {
        AgeRestrictionUpdateDto::validate(self.age_restriction.as_ref(), violations);
    }
}

async fn update_user_by_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
    ValidJson(patch): ValidJson<UserUpdateDto>,
) -> Result<StatusCode, ApiError> {
    require_admin_of_other(&principal, &id)?;
    let mut user = find_user(&state, &id).await?;
    // same status as the original
    let must_not_be_null = |name: &str| ApiError::internal(format!("{name} must not be null"));
    match &patch.roles {
        Patch::Absent => {}
        Patch::Null => return Err(must_not_be_null("roles")),
        Patch::Value(roles) => user.roles = roles_of(roles),
    }
    match &patch.shared_libraries {
        Patch::Absent => {}
        Patch::Null => return Err(must_not_be_null("sharedLibraries")),
        Patch::Value(shared) => {
            (user.shared_all_libraries, user.shared_libraries_ids) = shared.resolve(&state).await?;
        }
    }
    let labels = |patch: Patch<Vec<String>>, current: IndexSet<String>| match patch {
        Patch::Absent => current.into_iter().collect(),
        Patch::Null => vec![],
        Patch::Value(labels) => labels,
    };
    user.restrictions = ContentRestrictions::new(
        match patch.age_restriction {
            Patch::Absent => user.restrictions.age_restriction,
            Patch::Null => None,
            Patch::Value(restriction) => restriction.to_domain(),
        },
        labels(patch.labels_allow, user.restrictions.labels_allow),
        labels(patch.labels_exclude, user.restrictions.labels_exclude),
    );
    state.user_lifecycle.update_user(user).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn update_password_by_user_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    session: Option<Extension<CurrentSession>>,
    Path(id): Path<String>,
    ValidJson(new_password): ValidJson<PasswordUpdateDto>,
) -> Result<StatusCode, ApiError> {
    require_admin_or_self(&principal, &id)?;
    if is_demo(&state) {
        return Err(StatusCode::FORBIDDEN.into());
    }
    let user = find_user(&state, &id).await?;
    if user.id == principal.user.id {
        update_own_password(&state, &user, &new_password.password, session).await?;
    } else {
        let update = state
            .user_lifecycle
            .update_password(&user, &new_password.password, true);
        update.await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthenticationActivityDto {
    user_id: Option<String>,
    email: Option<String>,
    api_key_id: Option<String>,
    api_key_comment: Option<String>,
    ip: Option<String>,
    user_agent: Option<String>,
    success: bool,
    error: Option<String>,
    #[serde(serialize_with = "date_time::serialize")]
    date_time: NaiveDateTime,
    source: Option<String>,
}

impl From<AuthenticationActivity> for AuthenticationActivityDto {
    fn from(a: AuthenticationActivity) -> Self {
        AuthenticationActivityDto {
            user_id: a.user_id,
            email: a.email,
            api_key_id: a.api_key_id,
            api_key_comment: a.api_key_comment,
            ip: a.ip,
            user_agent: a.user_agent,
            success: a.success,
            error: a.error,
            date_time: a.date_time,
            source: a.source,
        }
    }
}

type ActivityPage = Json<PageJson<AuthenticationActivityDto>>;

/// The most recent ones first by default.
fn activity_pageable(params: &Params) -> Result<Pageable, ApiError> {
    let mut pageable = params.pageable();
    if params.bool("unpaged", false)? {
        pageable.page = None;
    }
    if pageable.sort.is_empty() {
        pageable.sort.push(SortOrder {
            property: "dateTime".into(),
            ascending: false,
        });
    }
    Ok(pageable)
}

fn activity_page(page: Page<AuthenticationActivity>) -> ActivityPage {
    Json(PageJson(page.map(AuthenticationActivityDto::from)))
}

async fn get_authentication_activity_for_current_user(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> Result<ActivityPage, ApiError> {
    let pageable = activity_pageable(&params)?;
    check_demo(&state, &principal)?;
    let mut c = state.db.read().await?;
    let page = authentication_activity::find_all_by_user(&mut c, &principal.user, &pageable).await?;
    Ok(activity_page(page))
}

async fn get_authentication_activity(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> Result<ActivityPage, ApiError> {
    let pageable = activity_pageable(&params)?;
    principal.require(UserRole::Admin)?;
    let mut c = state.db.read().await?;
    Ok(activity_page(
        authentication_activity::find_all(&mut c, &pageable).await?,
    ))
}

async fn get_latest_authentication_activity_by_user_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(id): Path<String>,
    params: Params,
) -> Result<Json<AuthenticationActivityDto>, ApiError> {
    require_admin_or_self(&principal, &id)?;
    let user = find_user(&state, &id).await?;
    let api_key_id = params.text("apikey_id");
    let mut c = state.db.read().await?;
    let activity = authentication_activity::find_most_recent_by_user(&mut c, &user, api_key_id.as_deref()).await?;
    let activity = activity.ok_or_else(|| ApiError::from(StatusCode::NOT_FOUND))?;
    Ok(Json(activity.into()))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ApiKeyDto {
    id: String,
    user_id: String,
    key: String,
    comment: String,
    #[serde(serialize_with = "zoned_date_time::serialize")]
    created_date: DateTime<Utc>,
    #[serde(serialize_with = "zoned_date_time::serialize")]
    last_modified_date: DateTime<Utc>,
}

impl From<ApiKey> for ApiKeyDto {
    fn from(k: ApiKey) -> Self {
        ApiKeyDto {
            id: k.id,
            user_id: k.user_id,
            key: k.key,
            comment: k.comment,
            created_date: k.created_date.and_utc(),
            // like the original
            last_modified_date: k.created_date.and_utc(),
        }
    }
}

async fn get_api_keys_for_current_user(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
) -> Result<Json<Vec<ApiKeyDto>>, ApiError> {
    check_demo(&state, &principal)?;
    let mut c = state.db.read().await?;
    let keys = komga_user::find_api_key_by_user_id(&mut c, &principal.user.id).await?;
    let redacted = keys.into_iter().map(|key| ApiKeyDto {
        key: "*".repeat(6),
        ..key.into()
    });
    Ok(Json(redacted.collect()))
}

#[derive(Deserialize)]
struct ApiKeyRequestDto {
    comment: String,
}

impl Validate for ApiKeyRequestDto {
    fn validate(&self, violations: &mut Violations) {
        violations.not_blank("comment", &self.comment);
    }
}

/// The only time when the key is shown.
async fn create_api_key_for_current_user(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    ValidJson(request): ValidJson<ApiKeyRequestDto>,
) -> Result<Json<ApiKeyDto>, ApiError> {
    check_demo(&state, &principal)?;
    let created = state.user_lifecycle.create_api_key(&principal.user, &request.comment);
    match created.await? {
        Some(key) => Ok(Json(key.into())),
        None => {
            let message = "Failed to generate API key";
            Err(ApiError::new(StatusCode::SERVICE_UNAVAILABLE, message))
        }
    }
}

async fn delete_api_key_by_key_id(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(key_id): Path<String>,
) -> Result<StatusCode, ApiError> {
    let mut c = state.db.begin().await?;
    if !komga_user::exists_api_key_by_id_and_user_id(&mut c, &key_id, &principal.user.id).await? {
        return Err(StatusCode::NOT_FOUND.into());
    }
    komga_user::delete_api_key_by_id_and_user_id(&mut c, &key_id, &principal.user.id).await?;
    c.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
