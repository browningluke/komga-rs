//! Uploads.
use super::error::ApiError;
use super::params::Params;
use crate::state::AppState;
use axum::extract::multipart::MultipartError;
use axum::extract::{FromRequest, Request};
use axum::http::{StatusCode, header};
use bytes::Bytes;

/// An extractor for `multipart/form-data`. Files are in memory, up to the limits of `spring.servlet.multipart`.
#[derive(Debug)]
pub struct Upload {
    /// Query parameters, and the fields of the form which are not files.
    pub params: Params,
    files: Vec<(String, UploadedFile)>,
}

#[derive(Clone, Debug)]
pub struct UploadedFile {
    pub name: String,
    pub content_type: Option<String>,
    pub bytes: Bytes,
}

impl Upload {
    /// For `@RequestParam("name") file: MultipartFile`.
    pub fn file(&mut self, name: &str) -> Result<UploadedFile, ApiError> {
        let missing = || ApiError::bad_request(format!("Required part '{name}' is not present."));
        let index = self.files.iter().position(|(n, _)| n == name).ok_or_else(missing)?;
        Ok(self.files.swap_remove(index).1)
    }
}

impl FromRequest<AppState> for Upload {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &AppState) -> Result<Self, ApiError> {
        let content_type = request
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok());
        let name = content_type.and_then(|c| c.split(';').next()).unwrap_or_default();
        if !name.trim().eq_ignore_ascii_case("multipart/form-data") {
            let content_type = content_type.unwrap_or("null");
            let message = format!("Content-Type '{content_type}' is not supported.");
            return Err(ApiError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, message)
                .with_header(header::ACCEPT, "multipart/form-data")
                .before_handler());
        }
        let limits = &state.config.multipart;
        let mut remaining = limits.max_request_size.unwrap_or(u64::MAX);
        let declared = request
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok()?.parse().ok());
        if declared.is_some_and(|size: u64| size > remaining) {
            return Err(too_large());
        }
        let query = request.uri().query().unwrap_or_default();
        let mut upload = Upload {
            params: Params::parse(query, request.uri().path().starts_with("/api/")),
            files: vec![],
        };
        let mut form = axum::extract::Multipart::from_request(request, state)
            .await
            .map_err(|_| unreadable())?;
        while let Some(mut field) = form.next_field().await.map_err(from_axum)? {
            let name = field.name().unwrap_or_default().to_string();
            let file_name = field.file_name().map(String::from);
            let content_type = field.content_type().map(String::from);
            let limit = match file_name {
                Some(_) => remaining.min(limits.max_file_size.unwrap_or(u64::MAX)),
                None => remaining,
            };
            let mut bytes = vec![];
            while let Some(chunk) = field.chunk().await.map_err(from_axum)? {
                if (bytes.len() + chunk.len()) as u64 > limit {
                    return Err(too_large());
                }
                bytes.extend_from_slice(&chunk);
            }
            remaining -= bytes.len() as u64;
            match file_name {
                Some(file_name) => {
                    let bytes = bytes.into();
                    let file = UploadedFile {
                        name: file_name,
                        content_type,
                        bytes,
                    };
                    upload.files.push((name, file));
                }
                None => upload.params.push(name, String::from_utf8_lossy(&bytes).into_owned()),
            }
        }
        Ok(upload)
    }
}

fn too_large() -> ApiError {
    ApiError::problem(StatusCode::PAYLOAD_TOO_LARGE, "Maximum upload size exceeded").before_handler()
}

fn unreadable() -> ApiError {
    let message = "Failed to parse multipart servlet request";
    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, message).before_handler()
}

fn from_axum(error: MultipartError) -> ApiError {
    tracing::debug!("Could not read an upload: {error}");
    unreadable()
}
