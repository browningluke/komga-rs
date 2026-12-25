//! Ports `ThumbnailBookDto.kt`, `ThumbnailSeriesDto.kt`, `ThumbnailSeriesCollectionDto.kt`, and
//! `ThumbnailReadListDto.kt`, which only differ by the name of a property.
use crate::web::error::ApiError;
use crate::web::multipart::UploadedFile;
use axum::http::StatusCode;
use komga_core::model::{Dimension, Thumbnail, ThumbnailType};
use komga_media::image::analyzer::get_dimension;
use komga_media::mediacontainer::content_detector::{detect_media_type, is_image};
use komga_service::services::blocking;
use serde::Serialize;

macro_rules! thumbnail_dto {
    ($name:ident, $owner_id:ident) => {
        #[derive(Clone, Debug, PartialEq, Serialize)]
        #[serde(rename_all = "camelCase")]
        pub struct $name {
            pub id: String,
            pub $owner_id: String,
            #[serde(rename = "type")]
            pub kind: ThumbnailType,
            pub selected: bool,
            pub media_type: String,
            pub file_size: i64,
            pub width: i32,
            pub height: i32,
        }

        impl From<Thumbnail> for $name {
            fn from(t: Thumbnail) -> Self {
                $name {
                    id: t.id,
                    $owner_id: t.owner_id,
                    kind: t.kind,
                    selected: t.selected,
                    media_type: t.media_type,
                    file_size: t.file_size,
                    width: t.dimension.width,
                    height: t.dimension.height,
                }
            }
        }
    };
}

thumbnail_dto!(ThumbnailBookDto, book_id);
thumbnail_dto!(ThumbnailSeriesDto, series_id);
thumbnail_dto!(ThumbnailSeriesCollectionDto, collection_id);
thumbnail_dto!(ThumbnailReadListDto, read_list_id);

/// Same as the first part of the endpoints which add a poster. Only the type is checked, not that the image is valid.
pub async fn uploaded_thumbnail(owner_id: &str, file: UploadedFile) -> Result<Thumbnail, ApiError> {
    let owner_id = owner_id.to_string();
    let thumbnail = blocking(move || {
        let media_type = detect_media_type(&file.bytes);
        if !is_image(media_type) {
            return Ok(None);
        }
        let dimension = get_dimension(&file.bytes).unwrap_or(Dimension { width: 0, height: 0 });
        let mut thumbnail = Thumbnail::new(owner_id, ThumbnailType::UserUploaded, media_type, dimension);
        thumbnail.file_size = file.bytes.len() as i64;
        thumbnail.thumbnail = Some(file.bytes.into());
        Ok(Some(thumbnail))
    })
    .await?;
    thumbnail.ok_or_else(|| StatusCode::UNSUPPORTED_MEDIA_TYPE.into())
}
