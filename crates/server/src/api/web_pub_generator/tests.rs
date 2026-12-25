//! The expected JSON comes from the original server.
use super::*;
use axum::http::HeaderMap;
use komga_core::dto::{BookMetadataDto, MediaDto};
use komga_core::model::{Author, Dimension, MediaFile, MediaStatus};

fn info(context_path: &str) -> Values {
    let headers: HeaderMap = [(axum::http::header::HOST, "komga:25600".parse().unwrap())]
        .into_iter()
        .collect();
    Values::new(&headers, false, context_path, "/x", "10.0.0.1".into())
}

fn book(media_type: &str, pages_count: i32) -> BookDto {
    let date = "2026-12-25T10:24:52.522".parse().unwrap();
    BookDto {
        id: "BOOK".into(),
        series_id: "SERIES".into(),
        series_title: "Books".into(),
        library_id: "LIBRARY".into(),
        name: "book".into(),
        url: "/books/book".into(),
        number: 1,
        created: date,
        last_modified: date,
        file_last_modified: date,
        size_bytes: 1,
        size: "1 B".into(),
        media: MediaDto {
            status: "READY".into(),
            media_type: media_type.into(),
            pages_count,
            comment: "".into(),
            epub_divina_compatible: false,
            epub_is_kepub: false,
        },
        metadata: BookMetadataDto {
            title: "komga".into(),
            title_lock: false,
            summary: "".into(),
            summary_lock: false,
            number: "1".into(),
            number_lock: false,
            number_sort: 1.0,
            number_sort_lock: false,
            release_date: None,
            release_date_lock: false,
            authors: vec![],
            authors_lock: false,
            notable_entities: vec![],
            notable_entities_lock: false,
            tags: Default::default(),
            tags_lock: false,
            isbn: "".into(),
            isbn_lock: false,
            links: vec![],
            links_lock: false,
            created: date,
            last_modified: date,
        },
        read_progress: None,
        deleted: false,
        file_hash: "".into(),
        oneshot: false,
    }
}

fn media(media_type: &str, page_types: &[&str]) -> Media {
    let pages = page_types.iter().map(|page_type| BookPage {
        file_name: "x".into(),
        media_type: page_type.to_string(),
        dimension: Some(Dimension { width: 48, height: 64 }),
        file_hash: "".into(),
        file_size: None,
    });
    Media {
        status: MediaStatus::Ready,
        media_type: Some(media_type.into()),
        pages: pages.collect(),
        page_count: page_types.len() as i32,
        ..Media::default()
    }
}

fn series_metadata() -> SeriesMetadata {
    SeriesMetadata {
        language: "en".into(),
        reading_direction: Some(ReadingDirection::Webtoon),
        ..SeriesMetadata::new("Books")
    }
}

/// Without the date, which depends on the timezone.
fn json_of(publication: &WPPublicationDto) -> Value {
    let mut json = serde_json::to_value(publication).unwrap();
    let modified = json["metadata"].as_object_mut().unwrap().shift_remove("modified");
    assert!(modified.unwrap().as_str().unwrap().contains(":24:52.522"));
    json
}

#[test]
fn opds_manifest_of_pdf() {
    let generator = WebPubGenerator::opds(&info(""));
    let pdf = media("application/pdf", &[""]);
    let manifest = generator.to_manifest_divina(&book("application/pdf", 1), &pdf, &series_metadata());
    let manifest = manifest.unwrap();
    assert_eq!(manifest.media_type, "application/divina+json");
    let auth = r#""properties":{"authenticate":{"href":"http://komga:25600/opds/v2/auth","type":"application/opds-authentication+json"}}"#;
    let expected = format!(
        r#"{{"context":"https://readium.org/webpub-manifest/context.jsonld","metadata":{{"title":"komga","conformsTo":"https://readium.org/webpub-manifest/profiles/divina","language":"en","readingProgression":"ttb","numberOfPages":1,"belongsTo":{{"series":[{{"name":"Books","position":1.0,"links":[{{"href":"http://komga:25600/opds/v2/series/SERIES","type":"application/opds+json"}}]}}]}}}},"links":[{{"rel":"self","href":"http://komga:25600/opds/v2/books/BOOK/manifest","type":"application/webpub+json",{auth}}},{{"href":"http://komga:25600/opds/v2/books/BOOK/manifest/divina","type":"application/divina+json",{auth}}},{{"rel":"http://opds-spec.org/acquisition","href":"http://komga:25600/opds/v2/books/BOOK/file","type":"application/pdf",{auth}}},{{"rel":"http://www.cantook.com/api/progression","href":"http://komga:25600/opds/v2/books/BOOK/progression","type":"application/vnd.readium.progression+json",{auth}}}],"images":[],"readingOrder":[{{"href":"http://komga:25600/opds/v2/books/BOOK/pages/1?contentNegotiation=false","type":"image/jpeg","width":3200,"height":4267}}],"resources":[{{"href":"http://komga:25600/opds/v2/books/BOOK/thumbnail","type":"image/jpeg",{auth}}}],"toc":[],"landmarks":[],"pageList":[]}}"#
    );
    assert_eq!(json_of(&manifest).to_string(), expected);
}

#[test]
fn manifest_of_pdf() {
    let generator = WebPubGenerator::new(&info(""));
    let pdf = media("application/pdf", &["", ""]);
    let manifest = generator.to_manifest_pdf(&book("application/pdf", 2), &pdf, &SeriesMetadata::new("x"));
    assert_eq!(manifest.media_type, "application/webpub+json");
    let json = json_of(&manifest);
    let expected = json!([
        {"href": "http://komga:25600/api/v1/books/BOOK/pages/1/raw", "type": "application/pdf"},
        {"href": "http://komga:25600/api/v1/books/BOOK/pages/2/raw", "type": "application/pdf"},
    ]);
    assert_eq!(json["readingOrder"], expected);
    assert_eq!(json["links"].as_array().unwrap().len(), 3);
    assert_eq!(json["metadata"]["readingProgression"], Value::Null);
    assert_eq!(json["metadata"]["language"], Value::Null);
}

#[test]
fn pages_can_have_an_alternate() {
    let generator = WebPubGenerator::new(&info("/komga"));
    let zip = media("application/zip", &["image/png", "image/webp", "text/plain"]);
    let manifest = generator.to_manifest_divina(&book("application/zip", 3), &zip, &series_metadata());
    let json = json_of(&manifest.unwrap());
    let url = "http://komga:25600/komga/api/v1/books/BOOK/pages";
    let size = |mut link: Value| {
        link["width"] = 48.into();
        link["height"] = 64.into();
        link
    };
    let alternate = size(json!({
        "href": format!("{url}/2?contentNegotiation=false&convert=jpeg"), "type": "image/jpeg",
    }));
    let mut webp = size(json!({"href": format!("{url}/2?contentNegotiation=false"), "type": "image/webp"}));
    webp["alternate"] = json!([alternate]);
    let expected = json!([
        size(json!({"href": format!("{url}/1?contentNegotiation=false"), "type": "image/png"})),
        webp,
        size(json!({"href": format!("{url}/3?contentNegotiation=false"), "type": "text/plain"})),
    ]);
    assert_eq!(json["readingOrder"], expected);
    // the manifest of a comic is already the one of this profile
    let links = json["links"].as_array().unwrap();
    assert_eq!(links.len(), 2);
    assert_eq!(links[0]["type"], "application/divina+json");
    assert_eq!(links[1]["type"], "application/vnd.comicbook+zip");
}

fn epub() -> (BookDto, Media, MediaExtensionEpub) {
    let mut book = book("application/epub+zip", 14);
    book.metadata = BookMetadataDto {
        title: "The Book".into(),
        summary: "About".into(),
        number_sort: 2.5,
        release_date: "2001-02-03".parse().ok(),
        isbn: "9783161484100".into(),
        tags: ["a".to_string(), "b".to_string()].into(),
        authors: [
            ("W", "writer"),
            ("A", "author"),
            ("P2", "penciller"),
            ("P1", "penciler"),
            ("I", "inker"),
        ]
        .map(|(name, role)| Author::new(name, role))
        .to_vec(),
        ..book.metadata
    };
    let file = |name: &str, media_type: &str, sub_type| MediaFile {
        file_name: name.into(),
        media_type: Some(media_type.into()),
        sub_type: Some(sub_type),
        file_size: None,
    };
    let mut media = media("application/epub+zip", &[]);
    media.files = vec![
        file("a/@1 é%.html", "application/xhtml+xml", MediaFileSubType::EpubPage),
        file("page_styles.css", "text/css", MediaFileSubType::EpubAsset),
    ];
    let entry = |title: &str, href: Option<&str>, children| EpubTocEntry {
        title: title.into(),
        href: href.map(str::to_string),
        children,
    };
    let child = entry("Child", Some("/b c.html#d e"), vec![]);
    let extension = MediaExtensionEpub {
        toc: vec![entry("Part", None, vec![child])],
        landmarks: vec![entry("Cover", Some("titlepage.xhtml"), vec![])],
        ..MediaExtensionEpub::default()
    };
    (book, media, extension)
}

#[test]
fn manifest_of_epub() {
    let (book, media, extension) = epub();
    let generator = WebPubGenerator::new(&info("/komga"));
    let manifest = generator.epub_publication(&book, &media, &series_metadata(), Some(&extension));
    assert_eq!(manifest.media_type, "application/webpub+json");
    let expected = r#"{"context":"https://readium.org/webpub-manifest/context.jsonld","metadata":{"title":"The Book","identifier":"urn:isbn:9783161484100","conformsTo":"https://readium.org/webpub-manifest/profiles/epub","published":"2001-02-03","language":"en","author":["A"],"penciler":["P1","P2"],"inker":["I"],"contributor":["W"],"subject":["a","b"],"readingProgression":"ttb","description":"About","numberOfPages":14,"belongsTo":{"series":[{"name":"Books","position":2.5}]},"rendition":{"layout":"reflowable"}},"links":[{"rel":"self","href":"http://komga:25600/komga/api/v1/books/BOOK/manifest","type":"application/webpub+json"},{"rel":"http://opds-spec.org/acquisition","href":"http://komga:25600/komga/api/v1/books/BOOK/file","type":"application/epub+zip"}],"images":[],"readingOrder":[{"href":"http://komga:25600/komga/api/v1/books/BOOK/resource/a/@1%20%C3%A9%25.html","type":"application/xhtml+xml"}],"resources":[{"href":"http://komga:25600/komga/api/v1/books/BOOK/thumbnail","type":"image/jpeg"},{"href":"http://komga:25600/komga/api/v1/books/BOOK/resource/page_styles.css","type":"text/css"}],"toc":[{"title":"Part","children":[{"title":"Child","href":"http://komga:25600/komga/api/v1/books/BOOK/resource/b%20c.html#d e"}]}],"landmarks":[{"title":"Cover","href":"http://komga:25600/komga/api/v1/books/BOOK/resource/titlepage.xhtml"}],"pageList":[]}"#;
    assert_eq!(json_of(&manifest).to_string(), expected);

    let fixed = MediaExtensionEpub {
        is_fixed_layout: true,
        ..extension
    };
    let manifest = generator.epub_publication(&book, &media, &series_metadata(), Some(&fixed));
    assert_eq!(manifest.metadata.rendition["layout"], "fixed");
    let manifest = generator.epub_publication(&book, &media, &series_metadata(), None);
    assert!(manifest.metadata.rendition.is_empty() && manifest.toc.is_empty());
}

#[test]
fn epub_can_be_read_as_images() {
    let (mut book, ..) = epub();
    book.media.epub_divina_compatible = true;
    let publication = WebPubGenerator::opds(&info("")).to_opds_publication_dto(&book);
    assert_eq!(publication.media_type, "application/opds-publication+json");
    let urls: Vec<_> = publication.links.iter().map(|l| l.href.as_deref().unwrap()).collect();
    let expected = ["manifest", "manifest/divina", "file", "progression"];
    assert!(
        urls.iter()
            .zip(expected)
            .all(|(url, name)| url.ends_with(&format!("/opds/v2/books/BOOK/{name}")))
    );
    assert_eq!(urls.len(), expected.len());
    assert_eq!(publication.images.len(), 1);
    assert!(publication.resources.is_empty() && publication.metadata.conforms_to.is_none());
}
