//! Ports `BookAnalyzerTest.kt`.
use komga_core::Error;
use komga_core::model::{
    Book, BookPage, BookWithMedia, Dimension, Media, MediaExtension, MediaExtensionEpub, MediaFileSubType, MediaStatus,
    ThumbnailSize, ThumbnailType,
};
use komga_core::url::path_to_url;
use komga_media::zip_file::{MAX_FILE_SIZE, ZipWriter};
use komga_service::book_analyzer::*;
use std::fs::File;
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

const OPTIONS: AnalyzeOptions = AnalyzeOptions {
    analyze_dimensions: false,
    epub_divina_letter_count_threshold: 15,
    kepubify: None,
};

fn book(path: &Path) -> Book {
    Book::new("book", path_to_url(path, false), Default::default())
}

fn analyze_file(path: &Path) -> Media {
    let book = book(path);
    let media = analyze(&book, OPTIONS).media;
    assert_eq!(media.book_id, book.id);
    media
}

fn analyzed(path: &Path) -> BookWithMedia {
    BookWithMedia {
        book: book(path),
        media: analyze_file(path),
    }
}

fn status(media: &Media) -> (MediaStatus, Option<&str>, Option<&str>) {
    (media.status, media.media_type.as_deref(), media.comment.as_deref())
}

fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let mut zip = ZipWriter::new(File::create(path).unwrap());
    for (name, content) in entries {
        zip.add(name, *content).unwrap();
    }
    zip.finish().unwrap();
}

#[test]
fn archives() {
    const RAR_4: &str = "application/x-rar-compressed; version=4";
    const RAR_5: &str = "application/x-rar-compressed; version=5";
    const SEVEN_ZIP: &str = "application/x-7z-compressed";
    for (file, media_type, expected, comment) in [
        ("rar4.rar", RAR_4, MediaStatus::Ready, None),
        ("rar4-solid.rar", RAR_4, MediaStatus::Ready, None),
        ("rar5.rar", RAR_5, MediaStatus::Ready, None),
        ("rar5-solid.rar", RAR_5, MediaStatus::Ready, None),
        ("rar4-encrypted.rar", RAR_4, MediaStatus::Unsupported, Some("ERR_1002")),
        ("rar5-encrypted.rar", RAR_5, MediaStatus::Unsupported, Some("ERR_1002")),
        ("7zip.7z", SEVEN_ZIP, MediaStatus::Unsupported, Some("ERR_1001")),
        (
            "7zip-encrypted.7z",
            SEVEN_ZIP,
            MediaStatus::Unsupported,
            Some("ERR_1001"),
        ),
        ("zip.zip", "application/zip", MediaStatus::Ready, None),
        ("zip-bzip2.zip", "application/zip", MediaStatus::Ready, None),
        ("zip-copy.zip", "application/zip", MediaStatus::Ready, None),
        ("zip-deflate64.zip", "application/zip", MediaStatus::Ready, None),
        ("zip-lzma.zip", "application/zip", MediaStatus::Ready, None),
        ("zip-ppmd.zip", "application/zip", MediaStatus::Ready, None),
        (
            "zip-encrypted.zip",
            "application/zip",
            MediaStatus::Error,
            Some("ERR_1006"),
        ),
        ("epub3.epub", "application/epub+zip", MediaStatus::Ready, None),
        (
            "zip-as-epub.epub",
            "application/zip",
            MediaStatus::Error,
            Some("ERR_1032"),
        ),
    ] {
        let media = analyze_file(&fixture("archives").join(file));
        assert_eq!(status(&media), (expected, Some(media_type), comment), "{file}");
        assert_eq!(media.pages.is_empty(), expected != MediaStatus::Ready, "{file}");
    }
}

#[test]
fn files_which_cannot_be_read() {
    let dir = tempfile::tempdir().unwrap();
    let missing = analyze_file(&dir.path().join("missing.cbz"));
    assert_eq!(status(&missing), (MediaStatus::Error, None, Some("ERR_1018")));
    let path = dir.path().join("a.cbz");
    std::fs::write(&path, "text").unwrap();
    let text = analyze_file(&path);
    assert_eq!(
        status(&text),
        (MediaStatus::Unsupported, Some("text/plain"), Some("ERR_1001"))
    );
    std::fs::write(&path, "PK\x03\x04 broken").unwrap();
    assert_eq!(
        status(&analyze_file(&path)),
        (MediaStatus::Error, Some("application/zip"), Some("ERR_1008"))
    );
    std::fs::write(&path, "%PDF-1.7 broken").unwrap();
    assert_eq!(
        status(&analyze_file(&path)),
        (MediaStatus::Error, None, Some("ERR_1005"))
    );
    std::fs::create_dir(dir.path().join("dir.cbz")).unwrap();
    assert_eq!(
        status(&analyze_file(&dir.path().join("dir.cbz"))),
        (MediaStatus::Error, None, Some("ERR_1005"))
    );
}

#[test]
fn pdf() {
    let path = fixture("pdf/komga.pdf");
    let options = AnalyzeOptions {
        analyze_dimensions: true,
        ..OPTIONS
    };
    let media = analyze(&book(&path), options).media;
    assert_eq!(status(&media), (MediaStatus::Ready, Some("application/pdf"), None));
    assert_eq!(media.page_count, 1);
    let page = |media_type: &str, size| BookPage {
        file_name: "1".to_owned(),
        media_type: media_type.to_owned(),
        dimension: Some(Dimension {
            width: size,
            height: size,
        }),
        file_hash: String::new(),
        file_size: None,
    };
    assert_eq!(media.pages, [page("", 512)]);
    assert_eq!(get_pdf_pages_dynamic(&media).unwrap(), [page("image/jpeg", 3200)]);

    let book = analyzed(&path);
    assert!(get_page_content(&book, 1).unwrap().starts_with(&[0xff, 0xd8]));
    let raw = get_page_content_raw(&book, 1).unwrap();
    assert_eq!(raw.media_type, "application/pdf");
    assert!(raw.bytes.starts_with(b"%PDF"));
    assert!(matches!(
        get_page_content_raw(&book, 2),
        Err(Error::IndexOutOfBounds(_))
    ));
    assert!(matches!(
        get_file_content(&book, "1", MAX_FILE_SIZE),
        Err(Error::MediaUnsupported { .. })
    ));
    assert_eq!(
        generate_thumbnail(&book, ThumbnailSize::Default)
            .unwrap()
            .dimension
            .width,
        300
    );
}

#[test]
fn contents_of_archives() {
    let mut book = analyzed(&fixture("archives/zip.zip"));
    let page = get_page_content(&book, 1).unwrap();
    assert_eq!(
        get_file_content(&book, &book.media.pages[0].file_name, MAX_FILE_SIZE).unwrap(),
        page
    );
    assert_eq!(get_poster(&book).unwrap().unwrap().bytes, page);
    for number in [0, 2, -1] {
        assert!(matches!(
            get_page_content(&book, number),
            Err(Error::IndexOutOfBounds(_))
        ));
    }
    assert!(matches!(
        get_file_content(&book, "missing", MAX_FILE_SIZE),
        Err(Error::EntryNotFound(_))
    ));
    assert!(matches!(
        get_page_content_raw(&book, 1),
        Err(Error::MediaUnsupported { .. })
    ));
    assert!(get_pdf_pages_dynamic(&book.media).is_err());

    let thumbnail = generate_thumbnail(&book, ThumbnailSize::Default).unwrap();
    assert_eq!(
        (thumbnail.kind, thumbnail.owner_id),
        (ThumbnailType::Generated, book.book.id.clone())
    );
    assert_eq!(thumbnail.media_type, "image/jpeg");
    assert_eq!(thumbnail.file_size, thumbnail.thumbnail.unwrap().len() as i64);
    assert!(thumbnail.dimension.width.max(thumbnail.dimension.height) <= 300);

    book.media.status = MediaStatus::Outdated;
    assert!(matches!(get_page_content(&book, 1), Err(Error::MediaNotReady)));
    assert!(matches!(
        get_file_content(&book, "a", MAX_FILE_SIZE),
        Err(Error::MediaNotReady)
    ));
    assert!(matches!(
        generate_thumbnail(&book, ThumbnailSize::Default),
        Err(Error::MediaNotReady)
    ));
}

#[test]
fn entries_which_are_not_pages() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.cbz");
    let image = std::fs::read(fixture("barcode/komga.png")).unwrap();
    write_zip(
        &path,
        &[
            ("2.png", &image),
            ("ComicInfo.xml", b"<?xml version=\"1.0\"?><ComicInfo/>"),
            ("10.png", &image),
        ],
    );
    let media = analyze_file(&path);
    let pages: Vec<_> = media.pages.iter().map(|p| p.file_name.as_str()).collect();
    assert_eq!((pages, media.page_count), (vec!["2.png", "10.png"], 2));
    assert_eq!(media.files.len(), 1);
    assert_eq!(media.files[0].media_type.as_deref(), Some("application/xml"));

    write_zip(&path, &[("a.txt", b"text")]);
    assert_eq!(
        status(&analyze_file(&path)),
        (MediaStatus::Error, Some("application/zip"), Some("ERR_1006"))
    );
}

#[test]
fn regular_epub_has_no_comment() {
    let path = fixture("epub/The Incomplete Theft - Ralph Burke.epub");
    let media = analyze_file(&path);
    assert_eq!(status(&media), (MediaStatus::Ready, Some("application/epub+zip"), None));
    let extension = extension(&media);
    assert!(!extension.toc.is_empty() && !extension.positions.is_empty());
    assert!(!extension.is_fixed_layout && !media.epub_divina_compatible && !media.epub_is_kepub);
    assert!(media.page_count > 0 && media.pages.is_empty());
    let book = analyzed(&path);
    assert!(matches!(
        get_page_content(&book, 1),
        Err(Error::MediaUnsupported { .. })
    ));
    assert!(get_file_content(&book, &media.files[0].file_name, MAX_FILE_SIZE).is_ok());
}

fn extension(media: &Media) -> &MediaExtensionEpub {
    match &media.extension {
        Some(MediaExtension::Epub(extension)) => extension,
        other => panic!("{other:?}"),
    }
}

/// A book with one page of `text`, and additional items in the manifest.
fn epub(path: &Path, text: &str, items: &str, guide: &str, files: &[(&str, &[u8])]) {
    let opf = format!(
        r#"<package><metadata/><manifest><item id="p" href="p.xhtml" media-type="application/xhtml+xml"/>{items}</manifest>
        <spine><itemref idref="p"/></spine><guide>{guide}</guide></package>"#
    );
    let page = format!("<html><body>{text}</body></html>");
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("mimetype", b"application/epub+zip"),
        (
            "META-INF/container.xml",
            br#"<container><rootfile full-path="a.opf"/></container>"#,
        ),
        ("a.opf", opf.as_bytes()),
        ("p.xhtml", page.as_bytes()),
    ];
    entries.extend(files);
    write_zip(path, &entries);
}

#[test]
fn parts_of_epub_which_cannot_be_extracted_are_in_the_comment() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.epub");
    let nav = r#"<item id="nav" href="nav.xhtml" properties="nav" media-type="application/xhtml+xml"/>"#;
    let section = |kind: &str| {
        format!(r#"<html><body><nav epub:type="{kind}"><ol><li><a href="%zz">a</a></li></ol></nav></body></html>"#)
    };
    let text = "a text which is longer than the threshold";

    epub(&path, text, nav, "", &[("nav.xhtml", section("toc").as_bytes())]);
    let media = analyze_file(&path);
    assert_eq!(
        status(&media),
        (MediaStatus::Ready, Some("application/epub+zip"), Some("ERR_1035"))
    );
    assert!(extension(&media).toc.is_empty());

    epub(&path, text, "", r#"<reference href="%zz"/>"#, &[]);
    let media = analyze_file(&path);
    assert_eq!(status(&media).2, Some("ERR_1036"));
    assert!(extension(&media).landmarks.is_empty());

    epub(&path, text, nav, "", &[("nav.xhtml", section("page-list").as_bytes())]);
    let media = analyze_file(&path);
    assert_eq!(status(&media).2, Some("ERR_1037"));
    assert!(extension(&media).page_list.is_empty());

    // the image is declared, but missing
    epub(
        &path,
        r#"<img src="i.png"/>"#,
        r#"<item id="i" href="i.png" media-type="image/png"/>"#,
        "",
        &[],
    );
    let media = analyze_file(&path);
    assert_eq!(status(&media).2, Some("ERR_1038 ERR_1033 [i.png]"));
    assert!(media.pages.is_empty());
    let files: Vec<_> = media.files.iter().map(|f| (f.file_name.as_str(), f.sub_type)).collect();
    assert_eq!(files, [("p.xhtml", Some(MediaFileSubType::EpubPage))]);
}

#[test]
fn epub_with_unreadable_page_has_no_positions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.epub");
    let opf = br#"<package><metadata/><manifest><item id="1" href="1.xhtml" media-type="application/xhtml+xml"/>
        <item id="2" href="2.xhtml" media-type="application/xhtml+xml"/></manifest>
        <spine><itemref idref="1"/><itemref idref="2"/></spine></package>"#;
    let page = br#"<html><body><span class="koboSpan" id="kobo.1.1">a text which is longer than the threshold</span></body></html>"#;
    let entries: &[(&str, &[u8])] = &[
        ("mimetype", b"application/epub+zip"),
        (
            "META-INF/container.xml",
            br#"<container><rootfile full-path="a.opf"/></container>"#,
        ),
        ("a.opf", opf),
        ("1.xhtml", page),
        ("2.xhtml", b"<html></html>"),
    ];
    write_zip(&path, entries);
    let mut content = std::fs::read(&path).unwrap();
    // the last page gets a compression method which doesn't exist
    let last_header = content.windows(4).rposition(|w| w == b"PK\x01\x02").unwrap();
    content[last_header + 10] = 77;
    std::fs::write(&path, content).unwrap();
    let media = analyze_file(&path);
    assert_eq!(status(&media).2, Some("ERR_1039"));
    assert!(media.epub_is_kepub);
    assert!(extension(&media).positions.is_empty());
}

#[test]
fn epub_made_of_images() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.epub");
    let image = std::fs::read(fixture("barcode/komga.png")).unwrap();
    let item = r#"<item id="i" href="i.png" media-type="image/png"/>"#;
    epub(&path, r#"<img src="i.png"/>"#, item, "", &[("i.png", &image)]);
    let book = analyzed(&path);
    assert!(book.media.epub_divina_compatible && extension(&book.media).is_fixed_layout);
    assert_eq!(book.media.page_count, 1);
    assert_eq!(get_page_content(&book, 1).unwrap(), image);
    // there is no cover in the manifest
    assert_eq!(get_poster(&book).unwrap().unwrap().bytes, image);

    epub(&path, "a text which is longer than the threshold", "", "", &[]);
    let error = generate_thumbnail(&analyzed(&path), ThumbnailSize::Default);
    assert!(matches!(error, Err(Error::NoThumbnailFound)));
}

/// A book with `count` pages. All contents are different.
fn book_with_pages(path: &Path, count: usize) -> BookWithMedia {
    let image = std::fs::read(fixture("barcode/komga.png")).unwrap();
    let pages: Vec<_> = (0..count)
        .map(|i| (format!("{i:02}.png"), [&image[..], &[i as u8]].concat()))
        .collect();
    let entries: Vec<_> = pages
        .iter()
        .map(|(name, content)| (name.as_str(), &content[..]))
        .collect();
    write_zip(path, &entries);
    analyzed(path)
}

#[test]
fn only_first_and_last_pages_are_hashed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.cbz");
    let is_hashed = |media: &Media| media.pages.iter().map(|p| !p.file_hash.is_empty()).collect::<Vec<_>>();

    let media = hash_pages(&book_with_pages(&path, 1), 3).unwrap();
    assert_eq!(is_hashed(&media), [true]);

    let mut book = book_with_pages(&path, 10);
    let media = hash_pages(&book, 3).unwrap();
    assert_eq!(
        is_hashed(&media),
        [true, true, true, false, false, false, false, true, true, true]
    );
    assert_ne!(media.pages[0].file_hash, media.pages[1].file_hash);

    // hashes are kept, and pages are not read again
    for page in &mut book.media.pages {
        page.file_hash = "hashed".to_owned();
    }
    std::fs::remove_file(&path).unwrap();
    assert_eq!(hash_pages(&book, 3).unwrap(), book.media);
    book.media.pages[0].file_hash.clear();
    assert!(hash_pages(&book, 3).is_err());
}

#[test]
fn given_2_exact_pages_when_hashing_then_hashes_are_the_same() {
    for directory in std::fs::read_dir(fixture("hashpage")).unwrap() {
        let directory = directory.unwrap().path();
        let page = BookPage {
            file_name: String::new(),
            media_type: format!("image/{}", directory.extension().unwrap().to_str().unwrap()),
            dimension: None,
            file_hash: String::new(),
            file_size: None,
        };
        let files = std::fs::read_dir(&directory).unwrap();
        let hashes: Vec<_> = files
            .map(|f| hash_page(&page, &std::fs::read(f.unwrap().path()).unwrap()).unwrap())
            .collect();
        assert_eq!(hashes.len(), 2);
        assert_eq!(hashes[0], hashes[1], "{}", directory.display());
    }
}
