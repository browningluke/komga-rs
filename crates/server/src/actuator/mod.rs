//! The endpoints of Spring Boot Actuator which make sense without a JVM.
//!
//! An endpoint which is turned off in `management.*` has no route, like in the original.
mod health;
mod metrics;

use crate::state::AppState;
use crate::web::error::{ApiError, body_without_length};
use crate::web::negotiation::{negotiate, produces};
use crate::web::request::RequestInfo;
use crate::web::response::{Resource, resource};
use crate::web::security::KomgaPrincipal;
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get, post};
use komga_core::config::Management;
use komga_core::model::UserRole;
use serde_json::{Map, Value, json};
use std::time::Duration;
use tokio::fs::File;

const V2: &str = "application/vnd.spring-boot.actuator.v2+json";
const TYPES: &[&str] = &["application/vnd.spring-boot.actuator.v3+json", V2, "application/json"];
const TEXT: &[&str] = &["text/plain;charset=UTF-8"];

/// The version of Komga which this server is based on, as in `upstream.env`. The web interface links to this commit.
const UPSTREAM_COMMIT: (&str, &str) = ("83356fe", "2026-12-16T00:52:54Z");

/// Only in the original server.
const LEFT_OUT: &[&str] = &[
    "beans",
    "caches",
    "conditions",
    "configprops",
    "env",
    "flyway",
    "httpexchanges",
    "loggers",
    "mappings",
    "sbom",
    "scheduledtasks",
    "sessions",
    "threaddump",
];

/// Name, path below the base path, and the endpoint it belongs to.
const LINKS: &[(&str, &str, &str)] = &[
    ("health", "/health", "health"),
    ("health-path", "/health/{*path}", "health"),
    ("info", "/info", "info"),
    ("shutdown", "/shutdown", "shutdown"),
    ("logfile", "/logfile", "logfile"),
    ("metrics-requiredMetricName", "/metrics/{requiredMetricName}", "metrics"),
    ("metrics", "/metrics", "metrics"),
];

pub fn router(management: &Management) -> Router<AppState> {
    if management.base_path.is_empty() {
        // the access rules are for a path which only has these endpoints
        tracing::warn!("The actuator is not available when management.endpoints.web.base-path is '/'");
        return Router::new();
    }
    // braces have a meaning in routes
    let base = management.base_path.replace('{', "{{").replace('}', "}}");
    let path = |name: &str| format!("{base}/{name}");
    let mut routes = Router::new().route(&base, get(links));
    let mut others = Router::new();
    if management.is_exposed("health") {
        routes = routes
            .route(&path("health"), get(health::health))
            .route(&path("health/{*path}"), get(health::component));
    }
    if management.is_exposed("info") {
        routes = routes.route(&path("info"), get(info));
    }
    if management.is_exposed("metrics") {
        routes = routes
            .route(&path("metrics"), get(metrics::list_names))
            .route(&path("metrics/{name}"), get(metrics::metric));
    }
    if management.is_exposed("shutdown") {
        routes = routes.route(&path("shutdown"), post(shutdown));
    }
    if management.is_exposed("logfile") {
        others = produces(TEXT, Router::new().route(&path("logfile"), get(log_file)));
    }
    for name in LEFT_OUT {
        others = others
            .route(&path(name), any(left_out))
            .route(&path(&format!("{name}/{{*path}}")), any(left_out));
    }
    produces(TYPES, routes).merge(others)
}

fn json_response(headers: &HeaderMap, body: &Value) -> Response {
    let content_type = negotiate(headers, TYPES).unwrap_or(TYPES[0]);
    (
        [(header::CONTENT_TYPE, content_type)],
        body_without_length(body.to_string()),
    )
        .into_response()
}

/// An endpoint which has nothing to return.
fn nothing() -> Response {
    StatusCode::NOT_FOUND.into_response()
}

async fn left_out(principal: KomgaPrincipal) -> Result<Response, ApiError> {
    principal.require(UserRole::Admin)?;
    Err(ApiError::new(StatusCode::NOT_FOUND, "This endpoint is not available"))
}

async fn links(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    info: RequestInfo,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    principal.require(UserRole::Admin)?;
    let management = &state.config.management;
    let base = format!("{}{}", info.base_url(), management.base_path);
    let link = |path: &str| json!({"href": format!("{base}{path}"), "templated": path.contains('{')});
    let mut links = Map::from_iter([("self".to_owned(), link(""))]);
    let exposed = LINKS.iter().filter(|(_, _, endpoint)| management.is_exposed(endpoint));
    links.extend(exposed.map(|(name, path, _)| (name.to_string(), link(path))));
    Ok(json_response(&headers, &json!({"_links": links})))
}

/// Both web interfaces show the version, the branch, and the commit.
async fn info(principal: KomgaPrincipal, headers: HeaderMap) -> Result<Response, ApiError> {
    principal.require(UserRole::Admin)?;
    let (commit, time) = UPSTREAM_COMMIT;
    let mut os = json!({"name": "Linux"});
    if let Ok(version) = tokio::fs::read_to_string("/proc/sys/kernel/osrelease").await {
        os["version"] = version.trim().into();
    }
    // the names of Java
    os["arch"] = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        other => other,
    }
    .into();
    let body = json!({
        "git": {"branch": "komga-rs", "commit": {"id": commit, "time": time}},
        "build": {"artifact": "komga", "name": "komga", "version": env!("CARGO_PKG_VERSION"), "group": "komga"},
        "os": os,
    });
    Ok(json_response(&headers, &body))
}

/// The server stops after the answer was sent.
async fn shutdown(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    principal.require(UserRole::Admin)?;
    tracing::info!("Shutdown requested by {}", principal.user.email);
    let shutdown = state.shutdown.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(500)).await;
        shutdown.cancel();
    });
    Ok(json_response(&headers, &json!({"message": "Shutting down, bye..."})))
}

async fn log_file(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    request: HeaderMap,
) -> Result<Response, ApiError> {
    principal.require(UserRole::Admin)?;
    let Some(path) = &state.config.logging.file else {
        return Ok(nothing());
    };
    let file = match File::open(path).await {
        Ok(file) => file,
        Err(e) => {
            tracing::warn!("Could not read the log file {}: {e}", path.display());
            return Ok(nothing());
        }
    };
    let length = file.metadata().await.map_err(ApiError::internal)?.len();
    let headers = HeaderMap::from_iter([(header::CONTENT_TYPE, HeaderValue::from_static(TEXT[0]))]);
    Ok(resource(&request, headers, Resource::File(file, length)).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_the_ones_of_upstream() {
        let upstream = include_str!("../../../../upstream.env");
        let (commit, time) = UPSTREAM_COMMIT;
        assert!(upstream.contains(&format!("\nKOMGA_VERSION={}\n", env!("CARGO_PKG_VERSION"))));
        assert!(upstream.contains(&format!("\nKOMGA_COMMIT={commit}")));
        assert!(upstream.contains(&format!("\nKOMGA_COMMIT_TIME={time}\n")));
    }
}
