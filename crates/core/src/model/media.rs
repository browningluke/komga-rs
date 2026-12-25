use super::{R2Locator, now};
use crate::named_enum;
use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};

named_enum!(MediaStatus {
    Unknown = "UNKNOWN",
    Error = "ERROR",
    Ready = "READY",
    Unsupported = "UNSUPPORTED",
    Outdated = "OUTDATED",
});

named_enum!(MediaProfile { Divina = "DIVINA", Pdf = "PDF", Epub = "EPUB" });

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaType {
    Zip,
    RarGeneric,
    Rar4,
    Rar5,
    Epub,
    Pdf,
}

impl MediaType {
    pub const ALL: [MediaType; 6] = [
        MediaType::Zip,
        MediaType::RarGeneric,
        MediaType::Rar4,
        MediaType::Rar5,
        MediaType::Epub,
        MediaType::Pdf,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            MediaType::Zip => "application/zip",
            MediaType::RarGeneric => "application/x-rar-compressed",
            MediaType::Rar4 => "application/x-rar-compressed; version=4",
            MediaType::Rar5 => "application/x-rar-compressed; version=5",
            MediaType::Epub => "application/epub+zip",
            MediaType::Pdf => "application/pdf",
        }
    }

    pub fn profile(self) -> MediaProfile {
        match self {
            MediaType::Epub => MediaProfile::Epub,
            MediaType::Pdf => MediaProfile::Pdf,
            _ => MediaProfile::Divina,
        }
    }

    pub fn file_extension(self) -> &'static str {
        match self {
            MediaType::Zip => "cbz",
            MediaType::RarGeneric | MediaType::Rar4 | MediaType::Rar5 => "cbr",
            MediaType::Epub => "epub",
            MediaType::Pdf => "pdf",
        }
    }

    pub fn export_type(self) -> &'static str {
        match self {
            MediaType::Zip => "application/vnd.comicbook+zip",
            MediaType::RarGeneric | MediaType::Rar4 | MediaType::Rar5 => "application/vnd.comicbook-rar",
            _ => self.as_str(),
        }
    }

    pub fn from_media_type(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.as_str() == s)
    }

    pub fn matching_profile(profile: MediaProfile) -> impl Iterator<Item = MediaType> {
        Self::ALL.into_iter().filter(move |t| t.profile() == profile)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dimension {
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BookPage {
    pub file_name: String,
    pub media_type: String,
    pub dimension: Option<Dimension>,
    #[serde(default)]
    pub file_hash: String,
    pub file_size: Option<i64>,
}

/// Keeps the hashes of pages which did not change.
pub fn restore_hash_from(pages: Vec<BookPage>, from: &[BookPage]) -> Vec<BookPage> {
    pages
        .into_iter()
        .map(|mut page| {
            let same = |o: &&BookPage| {
                o.file_size == page.file_size
                    && o.media_type == page.media_type
                    && o.file_name == page.file_name
                    && !o.file_hash.trim().is_empty()
            };
            if let Some(o) = from.iter().find(same) {
                page.file_hash = o.file_hash.clone();
            }
            page
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BookPageNumbered {
    #[serde(flatten)]
    pub page: BookPage,
    pub page_number: i32,
}

named_enum!(MediaFileSubType { EpubPage = "EPUB_PAGE", EpubAsset = "EPUB_ASSET" });

#[derive(Clone, Debug, PartialEq)]
pub struct MediaFile {
    pub file_name: String,
    pub media_type: Option<String>,
    pub sub_type: Option<MediaFileSubType>,
    pub file_size: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EpubTocEntry {
    pub title: String,
    pub href: Option<String>,
    #[serde(default)]
    pub children: Vec<EpubTocEntry>,
}

/// Stored as compressed JSON.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MediaExtensionEpub {
    pub toc: Vec<EpubTocEntry>,
    pub landmarks: Vec<EpubTocEntry>,
    pub page_list: Vec<EpubTocEntry>,
    pub is_fixed_layout: bool,
    pub positions: Vec<R2Locator>,
}

/// Name stored in the database for [`MediaExtensionEpub`].
pub const MEDIA_EXTENSION_EPUB_CLASS: &str = "org.gotson.komga.domain.model.MediaExtensionEpub";

#[derive(Clone, Debug, PartialEq)]
pub enum MediaExtension {
    Epub(Box<MediaExtensionEpub>),
    /// An extension exists, but was not loaded.
    Proxy(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Media {
    pub book_id: String,
    pub status: MediaStatus,
    pub media_type: Option<String>,
    pub pages: Vec<BookPage>,
    pub page_count: i32,
    pub files: Vec<MediaFile>,
    pub comment: Option<String>,
    pub extension: Option<MediaExtension>,
    pub epub_divina_compatible: bool,
    pub epub_is_kepub: bool,
    pub created_date: NaiveDateTime,
    pub last_modified_date: NaiveDateTime,
}

impl Default for Media {
    fn default() -> Self {
        let now = now();
        Media {
            book_id: String::new(),
            status: MediaStatus::Unknown,
            media_type: None,
            pages: vec![],
            page_count: 0,
            files: vec![],
            comment: None,
            extension: None,
            epub_divina_compatible: false,
            epub_is_kepub: false,
            created_date: now,
            last_modified_date: now,
        }
    }
}

impl Media {
    pub fn profile(&self) -> Option<MediaProfile> {
        MediaType::from_media_type(self.media_type.as_deref()?).map(MediaType::profile)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaContainerEntry {
    pub name: String,
    pub media_type: Option<String>,
    pub comment: Option<String>,
    pub dimension: Option<Dimension>,
    pub file_size: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct TypedBytes {
    pub bytes: Vec<u8>,
    pub media_type: String,
}

named_enum!(PageHashAction { DeleteAuto = "DELETE_AUTO", DeleteManual = "DELETE_MANUAL", Ignore = "IGNORE" });

/// Negative sizes must be replaced by `None`.
#[derive(Clone, Debug, PartialEq)]
pub struct PageHashKnown {
    pub hash: String,
    pub size: Option<i64>,
    pub action: PageHashAction,
    pub delete_count: i32,
    pub match_count: i32,
    pub created_date: NaiveDateTime,
    pub last_modified_date: NaiveDateTime,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageHashUnknown {
    pub hash: String,
    pub size: Option<i64>,
    pub match_count: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageHashMatch {
    pub book_id: String,
    pub url: String,
    pub page_number: i32,
    pub file_name: String,
    pub file_size: i64,
    pub media_type: String,
}
