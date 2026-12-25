//! Ports the DTOs of `TransientBooksController.kt`.
use super::PageDto;
use crate::web::json::local_date_time;
use chrono::NaiveDateTime;
use komga_core::dto::format_size;
use komga_core::model::{MediaProfile, MediaStatus, TransientBook};
use komga_core::url::url_to_file_path;
use komga_service::book_analyzer::get_pdf_pages_dynamic;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ScanRequestDto {
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransientBookDto {
    pub id: String,
    pub name: String,
    pub url: String,
    /// In the timezone of the server.
    #[serde(serialize_with = "local_date_time::serialize")]
    pub file_last_modified: NaiveDateTime,
    pub size_bytes: i64,
    pub size: String,
    pub status: MediaStatus,
    pub media_type: String,
    pub pages: Vec<PageDto>,
    pub files: Vec<String>,
    pub comment: String,
    pub number: Option<f32>,
    pub series_id: Option<String>,
}

impl TryFrom<TransientBook> for TransientBookDto {
    type Error = komga_core::Error;

    fn try_from(b: TransientBook) -> komga_core::Result<Self> {
        let (book, media) = (b.book, b.media);
        let pages = match media.profile() {
            Some(MediaProfile::Pdf) => get_pdf_pages_dynamic(&media)?,
            _ => media.pages,
        };
        Ok(TransientBookDto {
            id: book.id,
            name: book.name,
            url: url_to_file_path(&book.url),
            file_last_modified: book.file_last_modified,
            size_bytes: book.file_size,
            size: format_size(book.file_size),
            status: media.status,
            media_type: media.media_type.unwrap_or_default(),
            pages: PageDto::from_pages(pages),
            files: media.files.into_iter().map(|f| f.file_name).collect(),
            comment: media.comment.unwrap_or_default(),
            number: b.number,
            series_id: b.series_id,
        })
    }
}
