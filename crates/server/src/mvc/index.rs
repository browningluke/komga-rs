//! Ports `IndexController.kt`, with the changes made to the pages by `komga/build.gradle.kts`.
use crate::state::AppState;
use crate::web::error::{ApiError, escape_html};
use crate::web::request::RequestInfo;
use axum::Router;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use regex::Regex;
use std::fs;
use std::path::PathBuf;
use std::sync::LazyLock;

/// The files of both web interfaces: the output of `docker/webui.Dockerfile`.
pub struct WebInterfaces {
    pub directory: PathBuf,
    classic: Option<String>,
    next: Option<String>,
}

impl WebInterfaces {
    pub fn load(directory: PathBuf) -> Self {
        let read = |name: &str| {
            let path = directory.join(name);
            let warn = |e: &std::io::Error| tracing::warn!("Web interface not found at {}: {e}", path.display());
            fs::read_to_string(&path).inspect_err(warn).ok()
        };
        WebInterfaces {
            classic: read("index.html"),
            next: read("index-next.html"),
            directory,
        }
    }
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/", get(index))
        .route("/classic", get(classic))
        .route("/classic/", get(classic))
        .route("/classic/{*path}", get(classic))
        .route("/next", get(next))
        .route("/next/", get(next))
        .route("/next/{*path}", get(next))
}

pub async fn index(State(state): State<AppState>, info: RequestInfo) -> Response {
    match state.web_settings().next_ui_as_default {
        true => next(State(state), info).await,
        false => classic(State(state), info).await,
    }
}

async fn classic(State(state): State<AppState>, info: RequestInfo) -> Response {
    page(state.web_interfaces.classic.as_deref(), &state, &info)
}

async fn next(State(state): State<AppState>, info: RequestInfo) -> Response {
    page(state.web_interfaces.next.as_deref(), &state, &info)
}

fn page(template: Option<&str>, state: &AppState, info: &RequestInfo) -> Response {
    let Some(template) = template else {
        return ApiError::new(StatusCode::NOT_FOUND, "The web interface is not installed").into_response();
    };
    let base_path = state.config.server.context_path.as_deref().unwrap_or_default();
    let headers = [
        (header::CONTENT_TYPE, "text/html;charset=UTF-8"),
        (header::CONTENT_LANGUAGE, "en-US"),
    ];
    (headers, render(template, &info.context_path, base_path)).into_response()
}

/// `context_path` is for the files, and can be changed by a reverse proxy. The scripts use `base_path`.
fn render(template: &str, context_path: &str, base_path: &str) -> String {
    // the same expression as in build.gradle.kts
    static LINKS: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r#"((?:src|content|href)=")([\w]*/.*?)(")"#).ok());
    let context_path = escape_html(context_path);
    let linked = match &*LINKS {
        Some(links) => links.replace_all(template, |c: &regex::Captures| {
            format!("{}{context_path}/{}{}", &c[1], c[2].trim_start_matches('/'), &c[3])
        }),
        None => template.into(),
    };
    linked
        .replace(" th:inline=\"javascript\"", "")
        .replace("/*[(${\"'\" + baseUrl + \"'\"})]*/ '/'", &format!("'{base_path}/'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEMPLATE: &str = r#"<meta name="viewport" content="width=device-width"><link href="/a.png"><script src="js/a.js">
<a href="./x"><a href="https://x/y"><script th:inline="javascript">
window.resourceBaseUrl = /*[(${"'" + baseUrl + "'"})]*/ '/'"#;

    #[test]
    fn links_have_the_context_path() {
        let expected = r#"<meta name="viewport" content="width=device-width"><link href="/komga/a.png"><script src="/komga/js/a.js">
<a href="./x"><a href="https://x/y"><script>
window.resourceBaseUrl = '/komga/'"#;
        assert_eq!(render(TEMPLATE, "/komga", "/komga"), expected);
        assert_eq!(render(TEMPLATE, "", ""), expected.replace("/komga", ""));
    }

    #[test]
    fn prefixes_of_proxies_are_escaped() {
        let page = render(TEMPLATE, "/\"><script>", "");
        assert!(page.contains(r#"<link href="/&quot;&gt;&lt;script&gt;/a.png">"#));
        assert!(page.ends_with("window.resourceBaseUrl = '/'"));
    }
}
