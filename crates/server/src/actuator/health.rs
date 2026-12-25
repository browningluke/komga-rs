//! The endpoint `health`. Anyone can ask for the status, but the details depend on `management.endpoint.health.show-details`.
use super::{V2, json_response, nothing};
use crate::state::AppState;
use crate::web::negotiation::negotiate;
use crate::web::security::KomgaPrincipal;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use komga_core::model::UserRole;
use komga_db::{Db, Dialect};
use rustix::fs::statvfs;
use serde_json::{Map, Value, json};
use std::time::Duration;

/// Below this, the disk is full.
const DISK_THRESHOLD: u64 = 10 << 20;

/// Those who check the health often wait for a few seconds only.
const DATABASE_TIMEOUT: Duration = Duration::from_secs(2);

/// What a part of the server says about itself.
struct Health {
    is_up: bool,
    /// None, or an object.
    details: Option<Value>,
    components: Vec<(&'static str, Health)>,
}

impl Health {
    fn of(is_up: bool, details: Value) -> Self {
        Health {
            is_up,
            details: Some(details),
            components: vec![],
        }
    }

    /// Down when one of the components is.
    fn all(components: Vec<(&'static str, Health)>) -> Self {
        Health {
            is_up: components.iter().all(|(_, c)| c.is_up),
            details: None,
            components,
        }
    }

    fn to_json(&self, is_v2: bool) -> Value {
        let mut json = json!({"status": if self.is_up { "UP" } else { "DOWN" }});
        if let Some(details) = &self.details {
            json["details"] = details.clone();
        }
        if !self.components.is_empty() {
            let components = self.components.iter();
            let components: Map<_, _> = components
                .map(|(name, c)| (name.to_string(), c.to_json(is_v2)))
                .collect();
            json[if is_v2 { "details" } else { "components" }] = components.into();
        }
        json
    }
}

async fn db(state: &AppState) -> Health {
    let databases = &state.services.databases;
    // in the order of the original, which also uses these names with PostgreSQL
    let (sessions, main_ro, main_rw, tasks_ro, tasks_rw) = tokio::join!(
        connection(&databases.sessions, true),
        connection(&databases.main, false),
        connection(&databases.main, true),
        connection(&databases.tasks, false),
        connection(&databases.tasks, true),
    );
    Health::all(vec![
        ("sessionsDataSource", sessions),
        ("sqliteDataSourceRO", main_ro),
        ("sqliteDataSourceRW", main_rw),
        ("tasksDataSourceRO", tasks_ro),
        ("tasksDataSourceRW", tasks_rw),
    ])
}

async fn connection(db: &Db, for_writes: bool) -> Health {
    match db.check(for_writes, DATABASE_TIMEOUT).await {
        Ok(()) => {
            let database = match db.dialect() {
                Dialect::Sqlite => "SQLite",
                Dialect::Postgres => "PostgreSQL",
            };
            Health::of(true, json!({"database": database, "validationQuery": "isValid()"}))
        }
        Err(e) => {
            tracing::warn!("Database health check failed: {e}");
            Health::of(false, json!({"error": e.to_string()}))
        }
    }
}

/// The disk of the working directory, like the original.
async fn disk_space() -> Health {
    let path = format!("{}/.", std::env::current_dir().unwrap_or_default().display());
    let checked = path.clone();
    let stats = tokio::task::spawn_blocking(move || statvfs(checked.as_str()).ok()).await;
    let stats = stats.ok().flatten();
    let bytes = |blocks: u64| stats.as_ref().map_or(0, |s| blocks.saturating_mul(s.f_frsize));
    let total = bytes(stats.as_ref().map_or(0, |s| s.f_blocks));
    let free = bytes(stats.as_ref().map_or(0, |s| s.f_bavail));
    Health::of(
        free >= DISK_THRESHOLD,
        json!({
            "total": total,
            "free": free,
            "threshold": DISK_THRESHOLD,
            "path": path,
            "exists": stats.is_some(),
        }),
    )
}

async fn check(state: &AppState) -> Health {
    let (db, disk_space) = tokio::join!(db(state), disk_space());
    let ping = Health {
        is_up: true,
        details: None,
        components: vec![],
    };
    Health::all(vec![
        ("db", db),
        ("diskSpace", disk_space),
        ("ping", ping),
        // only for the bundles of Spring, which are not supported
        ("ssl", Health::of(true, json!({"validChains": [], "invalidChains": []}))),
    ])
}

fn can_see_details(state: &AppState, principal: Option<&KomgaPrincipal>) -> bool {
    match state.config.management.health_show_details.as_str() {
        "always" => true,
        "when-authorized" => principal.is_some_and(|p| p.has_role(UserRole::Admin)),
        _ => false,
    }
}

fn respond(headers: &HeaderMap, health: &Health, with_details: bool) -> Response {
    let mut json = health.to_json(negotiate(headers, super::TYPES) == Some(V2));
    if !with_details {
        json = json!({"status": json["status"]});
    }
    let mut response = json_response(headers, &json);
    if !health.is_up {
        *response.status_mut() = StatusCode::SERVICE_UNAVAILABLE;
    }
    response
}

pub async fn health(State(state): State<AppState>, principal: Option<KomgaPrincipal>, headers: HeaderMap) -> Response {
    let with_details = can_see_details(&state, principal.as_ref());
    respond(&headers, &check(&state).await, with_details)
}

/// One of the components, like `/health/db/sqliteDataSourceRO`.
pub async fn component(
    State(state): State<AppState>,
    principal: Option<KomgaPrincipal>,
    Path(path): Path<String>,
    headers: HeaderMap,
) -> Response {
    if !can_see_details(&state, principal.as_ref()) {
        return nothing();
    }
    let mut health = check(&state).await;
    for name in path.split('/') {
        let found = health.components.into_iter().find(|(n, _)| *n == name);
        let Some((_, component)) = found else {
            return nothing();
        };
        health = component;
    }
    respond(&headers, &health, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_component_which_is_down_is_enough() {
        let health = |is_up| Health::of(is_up, json!({"a": 1}));
        let db = Health::all(vec![("ro", health(true)), ("rw", health(false))]);
        let all = Health::all(vec![("db", db), ("ping", health(true))]);
        let expected = json!({"status": "DOWN", "components": {
            "db": {"status": "DOWN", "components": {
                "ro": {"status": "UP", "details": {"a": 1}},
                "rw": {"status": "DOWN", "details": {"a": 1}},
            }},
            "ping": {"status": "UP", "details": {"a": 1}},
        }});
        assert_eq!(all.to_json(false), expected);
        assert_eq!(all.to_json(true)["details"]["db"]["details"]["ro"]["status"], "UP");
        for with_details in [true, false] {
            assert_eq!(respond(&HeaderMap::new(), &all, with_details).status(), 503);
        }
    }

    #[tokio::test]
    async fn the_disk_has_space() {
        let health = disk_space().await;
        let details = health.details.unwrap();
        assert!(details["total"].as_u64() >= details["free"].as_u64() && details["exists"] == true);
        assert!(details["path"].as_str().unwrap().ends_with("/."));
    }
}
