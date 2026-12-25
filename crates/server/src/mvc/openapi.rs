//! The description of the API, and Swagger UI to read it. Ports what springdoc does with `OpenApiConfiguration.kt`.
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::request::RequestInfo;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

/// The same file as in the documentation of the original, which is made from its controllers.
const OPENAPI: &str = include_str!("../../assets/openapi.json");

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/v3/api-docs", get(api_docs))
        .route("/v3/api-docs.yaml", get(api_docs_yaml))
        .route("/v3/api-docs/swagger-config", get(swagger_config))
        .route("/swagger-ui.html", get(redirect_to_ui))
        .route("/swagger-ui/swagger-initializer.js", get(swagger_initializer))
}

/// Read again for each request, because it is large and rarely used.
fn document(info: &RequestInfo) -> Result<Value, ApiError> {
    let mut document: Value = serde_json::from_str(OPENAPI).map_err(ApiError::internal)?;
    document["servers"] = json!([{"url": info.base_url(), "description": "Generated server url"}]);
    Ok(document)
}

async fn api_docs(info: RequestInfo) -> Result<Json<Value>, ApiError> {
    document(&info).map(Json)
}

async fn api_docs_yaml(info: RequestInfo) -> Result<Response, ApiError> {
    let yaml = serde_yaml_ng::to_string(&document(&info)?).map_err(ApiError::internal)?;
    Ok(([(header::CONTENT_TYPE, "application/vnd.oai.openapi")], yaml).into_response())
}

async fn swagger_config(info: RequestInfo) -> Json<Value> {
    let context_path = &info.context_path;
    Json(json!({
        "configUrl": format!("{context_path}/v3/api-docs/swagger-config"),
        "oauth2RedirectUrl": format!("{}/swagger-ui/oauth2-redirect.html", info.base_url()),
        "url": format!("{context_path}/v3/api-docs"),
        "validatorUrl": "",
    }))
}

async fn redirect_to_ui(info: RequestInfo) -> Response {
    let location = format!("{}/swagger-ui/index.html", info.context_path);
    (axum::http::StatusCode::FOUND, [(header::LOCATION, location)]).into_response()
}

async fn swagger_initializer(info: RequestInfo) -> Response {
    let options = json!({
        "url": "",
        "dom_id": "#swagger-ui",
        "deepLinking": true,
        "layout": "StandaloneLayout",
        "configUrl": format!("{}/v3/api-docs/swagger-config", info.context_path),
        "validatorUrl": "",
    });
    let script = format!(
        "window.onload = () => {{\n  window.ui = SwaggerUIBundle({{\n    ...{options},\n    \
         presets: [SwaggerUIBundle.presets.apis, SwaggerUIStandalonePreset],\n    \
         plugins: [SwaggerUIBundle.plugins.DownloadUrl],\n  }})\n}}\n"
    );
    let headers = [
        (header::CONTENT_TYPE, "text/javascript"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    (headers, script).into_response()
}
