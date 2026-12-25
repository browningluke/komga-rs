//! Static files. Ports `addResourceHandlers` of `WebMvcConfiguration.kt`.
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::filters::vary;
use crate::web::request::RequestInfo;
use crate::web::response::{Resource, check_not_modified, http_date, media_type_of_file, resource};
use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use percent_encoding::percent_decode_str;
use std::path::{Component, Path};
use tokio::fs::File;

/// Files at the root, which can change with a new version.
const FILES: &[&str] = &[
    "/index.html",
    "/index-next.html",
    "/favicon.ico",
    "/favicon-16x16.png",
    "/favicon-32x32.png",
    "/apple-touch-icon.png",
    "/android-chrome-192x192.png",
    "/android-chrome-512x512.png",
    "/maskable_icon.png",
    "/maskable_icon_x192.png",
    "/maskable_icon_x512.png",
    "/manifest.json",
    "/layers.css",
];

/// Directories of files which have a hash in their name.
const DIRECTORIES: &[&str] = &["/css", "/fonts", "/img", "/js", "/assets"];

/// The files of Swagger UI are in this directory, next to the ones of the web interfaces.
const SWAGGER_UI: &str = "/swagger-ui";

pub fn router() -> Router<AppState> {
    let mut router = Router::new();
    for file in FILES {
        router = router.route(file, any(serve));
    }
    for directory in DIRECTORIES.iter().chain([&SWAGGER_UI, &"/webjars"]) {
        router = router
            .route(directory, any(serve))
            .route(&format!("{directory}/"), any(serve))
            .route(&format!("{directory}/{{*path}}"), any(serve));
    }
    router
}

async fn serve(State(state): State<AppState>, info: RequestInfo, method: Method, headers: HeaderMap) -> Response {
    let mut response = match open(&state, &info).await {
        Ok((file, metadata)) => respond(&info, &method, &headers, file, metadata).await,
        Err(error) => error.into_response(),
    };
    vary(response.headers_mut());
    response
}

async fn respond(
    info: &RequestInfo,
    method: &Method,
    headers: &HeaderMap,
    file: File,
    metadata: std::fs::Metadata,
) -> Response {
    match *method {
        Method::GET | Method::HEAD => {}
        Method::OPTIONS => return [(header::ALLOW, "GET,HEAD,OPTIONS")].into_response(),
        _ => {
            let message = format!("Method '{method}' is not supported.");
            return ApiError::new(StatusCode::METHOD_NOT_ALLOWED, message)
                .with_header(header::ALLOW, "GET, HEAD")
                .into_response();
        }
    }
    let mut response_headers = HeaderMap::new();
    let cache_control = match &info.path {
        path if FILES.contains(&path.as_str()) => Some("no-store"),
        path if path.starts_with(SWAGGER_UI) => None,
        _ => Some("max-age=31536000, public"),
    };
    if let Some(value) = cache_control {
        response_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(value));
    }
    if let Ok(modified) = metadata.modified() {
        response_headers.insert(header::LAST_MODIFIED, http_date(modified.into()));
        if check_not_modified(method, headers, modified.into()) {
            return (StatusCode::NOT_MODIFIED, response_headers).into_response();
        }
    }
    if let Some(media_type) = media_type_of_file(&info.path) {
        response_headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(media_type));
    }
    let response = resource(headers, response_headers, Resource::File(file, metadata.len())).await;
    if response.status() != StatusCode::RANGE_NOT_SATISFIABLE {
        return response;
    }
    // unlike controllers, the handler of static files sends an error
    let mut headers = response.into_parts().0.headers;
    headers.remove(header::CONTENT_TYPE);
    headers.remove(header::CONTENT_LENGTH);
    let error = ApiError::new(StatusCode::RANGE_NOT_SATISFIABLE, "No message available");
    (headers, error).into_response()
}

async fn open(state: &AppState, info: &RequestInfo) -> Result<(File, std::fs::Metadata), ApiError> {
    let path = percent_decode_str(info.path.trim_start_matches('/')).decode_utf8_lossy();
    let relative = Path::new(path.as_ref());
    // the filters already refuse these paths
    let is_safe = relative.components().all(|c| matches!(c, Component::Normal(_)));
    if is_safe && !path.starts_with("webjars") {
        let file = File::open(state.web_interfaces.directory.join(relative)).await;
        if let Ok(file) = file
            && let Ok(metadata) = file.metadata().await
            && metadata.is_file()
        {
            return Ok((file, metadata));
        }
    }
    // the message has the path inside of the directory
    let name = match path.split_once('/') {
        _ if path.starts_with("swagger-ui") => path.trim_end_matches('/'),
        Some((_, name)) => name,
        None if FILES.contains(&info.path.as_str()) => &path,
        None => "",
    };
    let message = format!("No static resource {name}.");
    Err(ApiError::new(StatusCode::NOT_FOUND, message))
}
