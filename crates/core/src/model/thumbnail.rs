use super::{Dimension, now};
use crate::{named_enum, tsid, url};
use chrono::NaiveDateTime;

named_enum!(ThumbnailType { Generated = "GENERATED", Sidecar = "SIDECAR", UserUploaded = "USER_UPLOADED" });
named_enum!(MarkSelectedPreference { No = "NO", Yes = "YES", IfNoneOrGenerated = "IF_NONE_OR_GENERATED" });
named_enum!(ThumbnailSize { Default = "DEFAULT", Medium = "MEDIUM", Large = "LARGE", Xlarge = "XLARGE" });

impl ThumbnailSize {
    pub fn max_edge(self) -> u32 {
        match self {
            ThumbnailSize::Default => 300,
            ThumbnailSize::Medium => 600,
            ThumbnailSize::Large => 900,
            ThumbnailSize::Xlarge => 1200,
        }
    }
}

/// Poster of a book, series, collection, or read list. Upstream has one class for each.
#[derive(Clone, Debug, PartialEq)]
pub struct Thumbnail {
    pub id: String,
    /// Id of the book, series, collection, or read list.
    pub owner_id: String,
    pub thumbnail: Option<Vec<u8>>,
    /// Only for sidecars.
    pub url: Option<String>,
    pub selected: bool,
    pub kind: ThumbnailType,
    pub media_type: String,
    pub file_size: i64,
    pub dimension: Dimension,
    pub created_date: NaiveDateTime,
    pub last_modified_date: NaiveDateTime,
}

impl Thumbnail {
    pub fn new(owner_id: impl Into<String>, kind: ThumbnailType, media_type: &str, dimension: Dimension) -> Self {
        let now = now();
        Thumbnail {
            id: tsid::new_id(),
            owner_id: owner_id.into(),
            thumbnail: None,
            url: None,
            selected: false,
            kind,
            media_type: media_type.to_string(),
            file_size: 0,
            dimension,
            created_date: now,
            last_modified_date: now,
        }
    }

    pub fn exists(&self) -> bool {
        match &self.url {
            Some(u) => url::url_to_path(u).is_some_and(|p| p.exists()),
            None => self.thumbnail.is_some(),
        }
    }
}
