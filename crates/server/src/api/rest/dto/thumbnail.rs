//! Ports `ThumbnailBookDto.kt`, `ThumbnailSeriesDto.kt`, `ThumbnailSeriesCollectionDto.kt`, and
//! `ThumbnailReadListDto.kt`, which only differ by the name of a property.
use komga_core::model::{Thumbnail, ThumbnailType};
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
