//! Ports `WebPubGenerator.kt`, and the parts of `OpdsGenerator.kt` which change the links.
use super::dto::*;
use crate::web::request::Values;
use komga_core::dto::{AuthorDto, BookDto};
use komga_core::model::{
    BookPage, EpubTocEntry, Media, MediaExtension, MediaExtensionEpub, MediaFileSubType, MediaProfile, MediaType,
    ReadingDirection, SeriesMetadata,
};
use komga_db::Conn;
use komga_db::dao::media;
use komga_media::image::ImageType;
use komga_media::image::converter::can_convert_media_type;
use komga_service::book_analyzer::get_pdf_pages_dynamic;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::{Map, Value, json};
use std::borrow::Cow;

const RECOMMENDED_IMAGE_MEDIA_TYPES: &[&str] = &["image/jpeg", "image/png", "image/gif"];

/// The roles which have their own property.
const WP_KNOWN_ROLES: &[&str] = &[
    "author",
    "translator",
    "editor",
    "artist",
    "illustrator",
    "letterer",
    "penciler",
    "penciller",
    "colorist",
    "inker",
];

/// Makes the manifests of books. All links are absolute, and depend on the request.
pub struct WebPubGenerator {
    /// `https://example.org/komga/api/v1`
    base_url: String,
    is_opds: bool,
}

impl WebPubGenerator {
    /// For the REST API.
    pub fn new(info: &Values) -> Self {
        WebPubGenerator {
            base_url: format!("{}/api/v1", info.base_url()),
            is_opds: false,
        }
    }

    /// The `OpdsGenerator`: links are the ones of OPDS v2, and say how to log in.
    pub fn opds(info: &Values) -> Self {
        WebPubGenerator {
            base_url: format!("{}/opds/v2", info.base_url()),
            is_opds: true,
        }
    }

    /// The path is not encoded yet.
    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, encode_path(&format!("/{path}")))
    }

    /// Only for OPDS.
    pub fn to_opds_publication_dto(&self, book: &BookDto) -> WPPublicationDto {
        WPPublicationDto {
            images: self.thumbnail_links(&book.id),
            ..self.to_base_publication_dto(book)
        }
    }

    fn to_base_publication_dto(&self, book: &BookDto) -> WPPublicationDto {
        WPPublicationDto {
            media_type: match self.is_opds {
                true => MEDIATYPE_OPDS_PUBLICATION_JSON_VALUE,
                false => MEDIATYPE_WEBPUB_JSON_VALUE,
            },
            context: Some("https://readium.org/webpub-manifest/context.jsonld"),
            metadata: with_authors(self.to_wp_metadata_dto(book), &book.metadata.authors),
            links: self.to_wp_link_dtos(book),
            ..WPPublicationDto::default()
        }
    }

    fn thumbnail_links(&self, book_id: &str) -> Vec<WPLinkDto> {
        vec![WPLinkDto {
            href: Some(self.url(&format!("books/{book_id}/thumbnail"))),
            media_type: Some(ImageType::Jpeg.media_type().into()),
            properties: self.extra_link_properties(),
            ..WPLinkDto::default()
        }]
    }

    pub fn to_manifest_divina(
        &self,
        book: &BookDto,
        media: &Media,
        series_metadata: &SeriesMetadata,
    ) -> komga_core::Result<WPPublicationDto> {
        let base = self.to_base_publication_dto(book);
        let pages = match media.profile() {
            Some(MediaProfile::Pdf) => Cow::Owned(get_pdf_pages_dynamic(media)?),
            _ => Cow::Borrowed(&media.pages),
        };
        let link = |page: &BookPage, media_type: &str, href: String| WPLinkDto {
            href: Some(href),
            media_type: Some(media_type.to_string()),
            width: page.dimension.map(|d| d.width),
            height: page.dimension.map(|d| d.height),
            ..WPLinkDto::default()
        };
        let to_link = |(index, page): (usize, &BookPage)| {
            let url = self.url(&format!("books/{}/pages/{}", book.id, index + 1));
            let url = format!("{url}?contentNegotiation=false");
            let is_recommended = RECOMMENDED_IMAGE_MEDIA_TYPES.contains(&page.media_type.as_str());
            let alternate = match !is_recommended && can_convert_media_type(&page.media_type) {
                true => vec![link(page, "image/jpeg", format!("{url}&convert=jpeg"))],
                false => vec![],
            };
            WPLinkDto {
                alternate,
                ..link(page, &page.media_type, url)
            }
        };
        Ok(WPPublicationDto {
            media_type: MEDIATYPE_DIVINA_JSON_VALUE,
            metadata: WPMetadataDto {
                conforms_to: Some(PROFILE_DIVINA),
                ..with_series_metadata(base.metadata, series_metadata)
            },
            reading_order: pages.iter().enumerate().map(to_link).collect(),
            resources: self.thumbnail_links(&book.id),
            ..base
        })
    }

    pub fn to_manifest_pdf(&self, book: &BookDto, media: &Media, series_metadata: &SeriesMetadata) -> WPPublicationDto {
        let base = self.to_base_publication_dto(book);
        let pages = (1..=media.page_count).map(|number| WPLinkDto {
            href: Some(self.url(&format!("books/{}/pages/{number}/raw", book.id))),
            media_type: Some(MediaType::Pdf.as_str().into()),
            ..WPLinkDto::default()
        });
        WPPublicationDto {
            media_type: MEDIATYPE_WEBPUB_JSON_VALUE,
            metadata: WPMetadataDto {
                conforms_to: Some(PROFILE_PDF),
                ..with_series_metadata(base.metadata, series_metadata)
            },
            reading_order: pages.collect(),
            resources: self.thumbnail_links(&book.id),
            ..base
        }
    }

    /// The extension is read from the database if it's not loaded.
    pub async fn to_manifest_epub(
        &self,
        c: &mut Conn,
        book: &BookDto,
        media: &Media,
        series_metadata: &SeriesMetadata,
    ) -> komga_db::Result<WPPublicationDto> {
        let loaded;
        let extension = match &media.extension {
            Some(MediaExtension::Epub(extension)) => Some(&**extension),
            Some(MediaExtension::Proxy(_)) => {
                loaded = media::find_extension_by_id_or_null(c, &media.book_id).await?;
                loaded.as_ref()
            }
            None => None,
        };
        Ok(self.epub_publication(book, media, series_metadata, extension))
    }

    fn epub_publication(
        &self,
        book: &BookDto,
        media: &Media,
        series_metadata: &SeriesMetadata,
        extension: Option<&MediaExtensionEpub>,
    ) -> WPPublicationDto {
        let base = self.to_base_publication_dto(book);
        let resources = format!("books/{}/resource/", book.id);
        let files = |sub_type: MediaFileSubType| {
            let files = media.files.iter().filter(move |f| f.sub_type == Some(sub_type));
            files.map(|file| WPLinkDto {
                href: Some(self.url(&format!("{resources}{}", file.file_name))),
                media_type: file.media_type.clone(),
                ..WPLinkDto::default()
            })
        };
        let toc = |entries: fn(&MediaExtensionEpub) -> &Vec<EpubTocEntry>| {
            let entries = extension.map(entries).into_iter().flatten();
            entries.map(|e| self.toc_entry_to_link(e, &resources)).collect()
        };
        let layout = extension.map(|e| if e.is_fixed_layout { "fixed" } else { "reflowable" });
        let rendition = layout.map(|layout| ("layout".to_string(), Value::from(layout)));
        WPPublicationDto {
            media_type: MEDIATYPE_WEBPUB_JSON_VALUE,
            metadata: WPMetadataDto {
                conforms_to: Some(PROFILE_EPUB),
                rendition: rendition.into_iter().collect(),
                ..with_series_metadata(base.metadata, series_metadata)
            },
            reading_order: files(MediaFileSubType::EpubPage).collect(),
            resources: self
                .thumbnail_links(&book.id)
                .into_iter()
                .chain(files(MediaFileSubType::EpubAsset))
                .collect(),
            toc: toc(|e| &e.toc),
            landmarks: toc(|e| &e.landmarks),
            page_list: toc(|e| &e.page_list),
            ..base
        }
    }

    fn toc_entry_to_link(&self, entry: &EpubTocEntry, resources: &str) -> WPLinkDto {
        let href = entry.href.as_deref().map(|href| {
            // the fragment is not encoded
            let (path, fragment) = href.rsplit_once('#').unwrap_or((href, ""));
            let path = if path.trim().is_empty() { "" } else { path };
            let url = self.url(&format!("{resources}{path}"));
            match fragment.is_empty() {
                true => url,
                false => format!("{url}#{fragment}"),
            }
        });
        let children = entry.children.iter().map(|e| self.toc_entry_to_link(e, resources));
        WPLinkDto {
            title: Some(entry.title.clone()),
            href,
            children: children.collect(),
            ..WPLinkDto::default()
        }
    }

    fn to_wp_metadata_dto(&self, book: &BookDto) -> WPMetadataDto {
        let isbn = &book.metadata.isbn;
        let series = WPContributorDto {
            name: book.series_title.clone(),
            position: Some(book.metadata.number_sort),
            links: self.book_series_link(book),
        };
        WPMetadataDto {
            title: book.metadata.title.clone(),
            description: Some(book.metadata.summary.clone()),
            number_of_pages: Some(book.media.pages_count),
            modified: Some(book.last_modified.and_utc()),
            published: book.metadata.release_date,
            subject: book.metadata.tags.iter().cloned().collect(),
            identifier: (!isbn.trim().is_empty()).then(|| format!("urn:isbn:{isbn}")),
            belongs_to: Some(WPBelongsToDto {
                series: vec![series],
                collection: vec![],
            }),
            ..WPMetadataDto::default()
        }
    }

    fn book_series_link(&self, book: &BookDto) -> Vec<WPLinkDto> {
        if !self.is_opds {
            return vec![];
        }
        vec![WPLinkDto {
            href: Some(self.url(&format!("series/{}", book.series_id))),
            media_type: Some(MEDIATYPE_OPDS_JSON_VALUE.into()),
            ..WPLinkDto::default()
        }]
    }

    pub fn extra_link_properties(&self) -> Map<String, Value> {
        if !self.is_opds {
            return Map::new();
        }
        let authenticate = json!({"href": self.url("auth"), "type": MEDIATYPE_OPDS_AUTHENTICATION_JSON_VALUE});
        [("authenticate".to_string(), authenticate)].into_iter().collect()
    }

    fn to_wp_link_dtos(&self, book: &BookDto) -> Vec<WPLinkDto> {
        let media_type = MediaType::from_media_type(&book.media.media_type);
        let profile = media_type.map(MediaType::profile);
        let link = |rel: Option<&'static str>, path: &str, media_type: &str| WPLinkDto {
            rel,
            href: Some(self.url(&format!("books/{}/{path}", book.id))),
            media_type: Some(media_type.to_string()),
            properties: self.extra_link_properties(),
            ..WPLinkDto::default()
        };
        // most appropriate manifest
        let mut links = vec![link(
            Some(opds_link_rel::SELF),
            "manifest",
            match profile {
                Some(MediaProfile::Divina) => MEDIATYPE_DIVINA_JSON_VALUE,
                _ => MEDIATYPE_WEBPUB_JSON_VALUE,
            },
        )];
        let is_also_divina = match profile {
            Some(MediaProfile::Pdf) => true,
            Some(MediaProfile::Epub) => book.media.epub_divina_compatible,
            _ => false,
        };
        if is_also_divina {
            links.push(link(None, "manifest/divina", MEDIATYPE_DIVINA_JSON_VALUE));
        }
        let export_type = match media_type {
            Some(media_type) => media_type.export_type(),
            None => &book.media.media_type,
        };
        links.push(link(Some(opds_link_rel::ACQUISITION), "file", export_type));
        if self.is_opds {
            let progression = MEDIATYPE_PROGRESSION_JSON_VALUE;
            links.push(link(Some(REL_PROGRESSION_API), "progression", progression));
        }
        links
    }
}

/// Characters which are kept in a path.
const PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'!')
    .remove(b'$')
    .remove(b'&')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')')
    .remove(b'*')
    .remove(b'+')
    .remove(b',')
    .remove(b';')
    .remove(b'=')
    .remove(b':')
    .remove(b'@')
    .remove(b'/');

/// Same as `path()` and `encode()` of `UriComponentsBuilder`.
pub fn encode_path(path: &str) -> String {
    let mut path = path.to_string();
    while path.contains("//") {
        path = path.replace("//", "/");
    }
    utf8_percent_encode(&path, PATH).to_string()
}

/// Same as `UriUtils.encodeQueryParam`, for a name or a value.
pub fn encode_query_param(text: &str) -> String {
    const QUERY_PARAM: &AsciiSet = &PATH.add(b'=').add(b'&').remove(b'?');
    utf8_percent_encode(text, QUERY_PARAM).to_string()
}

fn with_series_metadata(metadata: WPMetadataDto, series_metadata: &SeriesMetadata) -> WPMetadataDto {
    WPMetadataDto {
        language: Some(series_metadata.language.clone()),
        reading_progression: series_metadata.reading_direction.map(|direction| match direction {
            ReadingDirection::LeftToRight => WPReadingProgressionDto::Ltr,
            ReadingDirection::RightToLeft => WPReadingProgressionDto::Rtl,
            ReadingDirection::Vertical | ReadingDirection::Webtoon => WPReadingProgressionDto::Ttb,
        }),
        ..metadata
    }
}

fn with_authors(metadata: WPMetadataDto, authors: &[AuthorDto]) -> WPMetadataDto {
    let names = |role: &str| -> Vec<String> {
        let matching = authors.iter().filter(|a| a.role == role);
        matching.map(|a| a.name.clone()).collect()
    };
    let others = authors.iter().filter(|a| !WP_KNOWN_ROLES.contains(&a.role.as_str()));
    WPMetadataDto {
        author: names("author"),
        translator: names("translator"),
        editor: names("editor"),
        artist: names("artist"),
        illustrator: names("illustrator"),
        letterer: names("letterer"),
        penciler: [names("penciler"), names("penciller")].concat(),
        colorist: names("colorist"),
        inker: names("inker"),
        contributor: others.map(|a| a.name.clone()).collect(),
        ..metadata
    }
}

#[cfg(test)]
mod tests;
