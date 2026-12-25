//! Ports `FileSystemController.kt`.
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::json::JsonBody;
use crate::web::negotiation::{JSON, produces};
use crate::web::security::KomgaPrincipal;
use axum::routing::post;
use axum::{Json, Router};
use komga_core::model::UserRole;
use komga_core::text::fold_case;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;
use tokio::task::spawn_blocking;

pub fn router() -> Router<AppState> {
    produces(
        JSON,
        Router::new().route("/api/v1/filesystem", post(get_directory_listing)),
    )
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct DirectoryRequestDto {
    path: String,
    show_files: bool,
}

#[derive(Debug, PartialEq, Serialize)]
struct DirectoryListingDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<String>,
    directories: Vec<PathDto>,
    files: Vec<PathDto>,
}

#[derive(Debug, PartialEq, Serialize)]
struct PathDto {
    #[serde(rename = "type")]
    kind: &'static str,
    name: String,
    path: String,
}

async fn get_directory_listing(
    principal: KomgaPrincipal,
    request: Option<JsonBody<DirectoryRequestDto>>,
) -> Result<Json<DirectoryListingDto>, ApiError> {
    principal.require(UserRole::Admin)?;
    let request = request.map(|JsonBody(request)| request).unwrap_or_default();
    let listing = spawn_blocking(move || list(&request)).await;
    listing.map_err(ApiError::internal)?.map(Json)
}

/// Same as `getPath`: repeated slashes are removed, but `.` and `..` are kept.
pub fn normalize(path: &str) -> String {
    let names: Vec<&str> = path.split('/').filter(|name| !name.is_empty()).collect();
    format!("/{}", names.join("/"))
}

/// Of a normalized path.
fn parent(path: &str) -> Option<&str> {
    match path.rsplit_once('/')? {
        ("", "") => None,
        ("", _) => Some("/"),
        (parent, _) => Some(parent),
    }
}

/// Lists the parent of the path when it's not a directory, even if there is nothing.
fn list(request: &DirectoryRequestDto) -> Result<DirectoryListingDto, ApiError> {
    if request.path.is_empty() {
        let root = PathDto {
            kind: "directory",
            name: "/".into(),
            path: "/".into(),
        };
        return Ok(DirectoryListingDto {
            parent: None,
            directories: vec![root],
            files: vec![],
        });
    }
    if request.path.contains('\0') {
        return Err(ApiError::internal("Nul character not allowed"));
    }
    if !request.path.starts_with('/') {
        return Err(ApiError::bad_request("Path must be absolute"));
    }
    let path = normalize(&request.path);
    let parent = parent(&path).unwrap_or_default();
    let directory = if Path::new(&path).is_dir() { &path } else { parent };
    let entries = entries(directory, request.show_files).map_err(|e| {
        tracing::debug!("Could not list {directory}: {e}");
        ApiError::bad_request("Path does not exist")
    })?;
    let (directories, files) = entries.into_iter().partition(|entry| entry.kind == "directory");
    Ok(DirectoryListingDto {
        parent: Some(parent.to_string()),
        directories,
        files,
    })
}

fn entries(directory: &str, show_files: bool) -> std::io::Result<Vec<PathDto>> {
    let mut entries = vec![];
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // follows links
        let is_directory = entry.path().is_dir();
        if name.starts_with('.') || !(show_files || is_directory) {
            continue;
        }
        entries.push(PathDto {
            kind: if is_directory { "directory" } else { "file" },
            path: format!("{}/{name}", directory.trim_end_matches('/')),
            name,
        });
    }
    entries.sort_by_cached_key(|entry| fold_case(&entry.path));
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(path: &str, show_files: bool) -> Result<DirectoryListingDto, ApiError> {
        list(&DirectoryRequestDto {
            path: path.into(),
            show_files,
        })
    }

    fn names(entries: &[PathDto]) -> Vec<&str> {
        entries.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn directories_and_files() {
        let root = tempfile::tempdir().unwrap();
        for name in ["b", "A", "c.d", ".hidden"] {
            fs::create_dir(root.path().join(name)).unwrap();
        }
        for name in ["z.cbz", "Y.cbz", ".x"] {
            fs::write(root.path().join(name), "").unwrap();
        }
        let path = root.path().to_str().unwrap();
        let listed = listing(&format!("{path}//"), false).unwrap();
        assert_eq!(listed.parent.as_deref(), Path::new(path).parent().unwrap().to_str());
        assert_eq!(names(&listed.directories), ["A", "b", "c.d"]);
        assert_eq!(listed.directories[0].path, format!("{path}/A"));
        assert_eq!(listed.files, []);
        let listed = listing(path, true).unwrap();
        assert_eq!(names(&listed.files), ["Y.cbz", "z.cbz"]);
        // a file, or nothing: its directory is listed
        for name in ["z.cbz", "nope"] {
            let listed = listing(&format!("{path}/{name}"), false).unwrap();
            assert_eq!(listed.parent.as_deref(), Some(path));
            assert_eq!(names(&listed.directories), ["A", "b", "c.d"]);
        }
        let error = listing(&format!("{path}/nope/nope"), false).unwrap_err();
        assert_eq!((error.status().as_u16(), error.message()), (400, "Path does not exist"));
    }

    #[test]
    fn paths() {
        let roots = listing("", true).unwrap();
        assert_eq!((roots.parent, names(&roots.directories)), (None, vec!["/"]));
        assert_eq!(listing("/", false).unwrap().parent.as_deref(), Some(""));
        assert_eq!(normalize("/a//./b/../"), "/a/./b/..");
        assert_eq!(parent("/a/.."), Some("/a"));
        assert_eq!(parent("/a"), Some("/"));
        for relative in ["a", " ", "./a"] {
            assert_eq!(listing(relative, false).unwrap_err().message(), "Path must be absolute");
        }
        assert_eq!(listing("/a\0b", false).unwrap_err().status().as_u16(), 500);
    }
}
