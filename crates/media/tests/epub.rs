//! The first tests are the ones of Komga. For the others, expected values come from Komga reading the same files.
use komga_core::model::{BookPage, Dimension, EpubTocEntry, MediaFile, R2Locator};
use komga_media::markup::{Document, Syntax};
use komga_media::mediacontainer::epub::*;
use std::path::{Path, PathBuf};

fn upstream(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/epub")
        .join(name)
}

fn open(name: &str) -> EpubPackage {
    EpubPackage::open(&fixture(name)).unwrap()
}

fn entry(title: &str, href: impl Into<Option<&'static str>>, children: Vec<EpubTocEntry>) -> EpubTocEntry {
    EpubTocEntry {
        title: title.to_owned(),
        href: href.into().map(str::to_owned),
        children,
    }
}

fn leaf(title: &str, href: &'static str) -> EpubTocEntry {
    entry(title, href, vec![])
}

fn with_prefix(entries: Vec<EpubTocEntry>, prefix: &str) -> Vec<EpubTocEntry> {
    let add = |e: EpubTocEntry| EpubTocEntry {
        href: e.href.map(|h| format!("{prefix}{h}")),
        children: with_prefix(e.children, prefix),
        ..e
    };
    entries.into_iter().map(add).collect()
}

/// Checks a document at the root of the archive, and in a folder.
fn check(
    file: &str,
    expected: Vec<EpubTocEntry>,
    process: impl Fn(&ResourceContent) -> komga_core::Result<Vec<EpubTocEntry>>,
) {
    let content = std::fs::read_to_string(upstream(&format!("epub/{file}"))).unwrap();
    for prefix in ["", "PREFIX/"] {
        let resource = ResourceContent {
            path: format!("{prefix}{file}"),
            content: content.clone(),
        };
        assert_eq!(process(&resource).unwrap(), with_prefix(expected.clone(), prefix));
    }
}

#[test]
fn given_nav_document_when_parsing_nav_section_then_nav_entries_are_valid() {
    let seasons = vec![
        leaf("Spring", "chapter 001.xhtml"),
        leaf("Summer", "chapter 027.xhtml"),
        leaf("Fall", "chapter053.xhtml#what:why"),
        leaf("Winter", "chapter 079.xhtml"),
    ];
    let toc = vec![
        leaf("Cover", "cover.xhtml"),
        leaf("Title Page", "titlepage.xhtml"),
        leaf("Copyright", "copyright.xhtml"),
        leaf("Table of Contents", "toc.xhtml"),
        entry("An unlinked heading", None, vec![]),
        entry("Introduction", "introduction.xhtml", seasons),
        leaf("Acknowledgments", "acknowledgements.xhtml"),
    ];
    let landmarks = vec![
        leaf("Begin Reading", "cover.xhtml#coverimage"),
        leaf("Table of Contents", "toc.xhtml"),
    ];
    let page_list = vec![
        leaf("Cover Page", "xhtml/cover.xhtml"),
        leaf("iii", "xhtml/title.xhtml#pg_iii"),
        leaf("1", "xhtml/chapter1.xhtml#pg_1"),
        leaf("2", "xhtml/chapter1.xhtml#pg_2"),
        leaf("107", "xhtml/acknowledgments.xhtml#pg_107"),
        leaf("ii", "xhtml/adcard.xhtml#pg_ii"),
        leaf("109", "xhtml/abouttheauthor.xhtml#pg_109"),
        leaf("iv", "xhtml/copyright.xhtml#pg_iv"),
    ];
    check("nav.xhtml", toc, |d| process_nav(d, Epub3Nav::Toc));
    check("nav.xhtml", landmarks, |d| process_nav(d, Epub3Nav::Landmarks));
    check("nav.xhtml", page_list, |d| process_nav(d, Epub3Nav::PageList));
}

#[test]
fn given_ncx_document_when_parsing_nav_then_nav_entries_are_valid() {
    let levels = vec![
        leaf("Another level", "Text/Mart_9780553897852 epub_app_r1.htm#apps01.06"),
        leaf("Yet another level", "Text/Mart_9780553897852 epub_app_r1.htm#apps01.07"),
    ];
    let appendix = vec![
        leaf(
            "THE KINGS AND THEIR COURTS",
            "Text/Mart_9780553897852_epub_app_r1.htm#apps01.00",
        ),
        leaf(
            "THE KING ON THE IRON THRONE",
            "Text/Mart_9780553897852_epub_app_r1.htm#apps01.01",
        ),
        leaf(
            "THE KING IN THE NARROW SEA",
            "Text/Mart_9780553897852_epub_app_r1.htm#apps01.02",
        ),
        leaf(
            "THE KING IN HIGHGARDEN",
            "Text/Mart_9780553897852_epub_app_r1.htm#apps01.03",
        ),
        leaf(
            "THE KING IN THE NORTH",
            "Text/Mart_9780553897852_epub_app_r1.htm#apps01.04",
        ),
        entry(
            "THE QUEEN ACROSS THE WATER",
            "Text/Mart_9780553897852_epub_app_r1.htm#apps01.05",
            levels,
        ),
    ];
    let toc = vec![
        leaf("COVER", "Text/Mart_9780553897852_epub_cvi_r1.htm#b02-cvi"),
        leaf("BRAN", "Text/Mart_9780553897852_epub_c69_r1.htm"),
        entry("APPENDIX", "Text/Mart_9780553897852_epub_app_r1.htm", appendix),
        leaf("ACKNOWLEDGMENTS", "Text/Mart_9780553897852_epub_ack_r1.htm"),
        leaf(
            "Omake 1: Ichika\u{2019}s Q&A",
            "Text/First Omake - Ichika\u{2019}s Q&A.xhtml",
        ),
    ];
    let page_list = vec![
        leaf("Cover Page", "xhtml/cover.xhtml"),
        leaf("iii", "xhtml/title.xhtml#pg_iii"),
        leaf("v", "xhtml/dedication.xhtml#pg_v"),
        leaf("vii", "xhtml/formoreinformation.xhtml#pg_vii"),
        leaf("viii", "xhtml/formoreinformation.xhtml#pg_viii"),
        leaf("ix", "xhtml/formoreinformation.xhtml#pg_ix"),
        leaf("x", "xhtml/formoreinformation.xhtml#pg_x"),
        leaf("xi", "xhtml/formoreinformation.xhtml#pg_xi"),
        leaf("1", "xhtml/chapter1.xhtml#pg_1"),
        leaf("2", "xhtml/chapter1.xhtml#pg_2"),
        leaf("3", "xhtml/chapter1.xhtml#pg_3"),
    ];
    check("toc.ncx", toc, |d| process_ncx(d, Epub2Nav::Toc));
    check("toc.ncx", page_list, |d| process_ncx(d, Epub2Nav::PageList));
}

#[test]
fn given_opf_document_when_getting_landmarks_then_entries_are_valid() {
    let opf = Document::parse(
        &std::fs::read_to_string(upstream("epub/clash.opf")).unwrap(),
        Syntax::Xml,
    );
    let expected = vec![
        leaf("Table Of Contents", "Text/Mart_9780553897852_epub_toc_r1.htm"),
        leaf("Text", "Text/Mart_9780553897852_epub_prl_r1.htm"),
        leaf("Cover", "Text/Mart_9780553897852_epub_cvi_r1.htm"),
    ];
    assert_eq!(process_opf_guide(&opf, None).unwrap(), expected);
    assert_eq!(
        process_opf_guide(&opf, Some("PREFIX")).unwrap(),
        with_prefix(expected, "PREFIX/")
    );
}

#[test]
fn resources_have_pages_first_and_missing_files_have_no_size() {
    let resources = get_resources(&open("full.epub")).unwrap();
    let resources: Vec<_> = resources
        .iter()
        .map(|f| {
            (
                f.file_name.as_str(),
                f.sub_type.unwrap().as_str(),
                f.file_size.is_some(),
            )
        })
        .collect();
    let expected = [
        ("OEBPS/p1.xhtml", "EPUB_PAGE", true),
        ("OEBPS/sub/p 2.xhtml", "EPUB_PAGE", true),
        ("OEBPS/nav.xhtml", "EPUB_PAGE", true),
        ("OEBPS/images/a b.png", "EPUB_ASSET", true),
        ("OEBPS/missing.css", "EPUB_ASSET", false),
        ("OEBPS/s.css", "EPUB_ASSET", true),
    ];
    assert_eq!(resources, expected);
}

#[test]
fn navigation_of_epub_3() {
    let epub = open("full.epub");
    let toc = vec![
        leaf("One & two three", "OEBPS/p1.xhtml"),
        entry("Head", None, vec![leaf("Sub x", "OEBPS/sub/p 2.xhtml#a b")]),
        entry("Up", "up.xhtml", vec![entry("In span", None, vec![])]),
    ];
    assert_eq!(get_toc(&epub).unwrap(), toc);
    assert_eq!(get_landmarks(&epub).unwrap(), [leaf("Cover", "OEBPS/p1.xhtml")]);
    assert_eq!(get_page_list(&epub).unwrap(), [leaf("1", "OEBPS/p1.xhtml#1")]);
}

#[test]
fn navigation_of_epub_2() {
    let epub = open("cover2.epub");
    assert_eq!(
        get_toc(&epub).unwrap(),
        [entry("A b", "p1.xhtml#a", vec![leaf("C", "p 1.xhtml")])]
    );
    assert_eq!(get_page_list(&epub).unwrap(), [leaf("1", "p1.xhtml#1")]);
    assert_eq!(get_landmarks(&epub).unwrap(), []);
}

#[test]
fn covers() {
    let cover = |path: PathBuf| get_cover(&path).unwrap().map(|c| (c.media_type, c.bytes.len()));
    assert_eq!(cover(fixture("full.epub")), Some(("image/png".to_owned(), 2265)));
    assert_eq!(cover(fixture("cover2.epub")), Some(("image/jpeg".to_owned(), 12192)));
    assert_eq!(
        cover(upstream("archives/epub3.epub")),
        Some(("image/jpeg".to_owned(), 1638))
    );
    assert_eq!(cover(fixture("divina.epub")), None);
}

#[test]
fn divina_needs_one_image_per_page() {
    let pages = |name| get_divina_pages(&open(name), true, 15).unwrap();
    let page = |i| BookPage {
        file_name: format!("OEBPS/i/{i}.png"),
        media_type: "image/png".to_owned(),
        dimension: Some(Dimension {
            width: 300,
            height: 200,
        }),
        file_hash: String::new(),
        file_size: Some(2265),
    };
    assert_eq!(pages("divina.epub"), [page(0), page(1), page(2)]);
    assert_eq!(pages("divina_two.epub"), []);
    assert_eq!(pages("divina_text.epub"), []);
    assert_eq!(
        get_divina_pages(&open("divina_text.epub"), false, 100).unwrap().len(),
        3
    );
    assert_eq!(pages("full.epub"), []);
}

fn positions(epub: &EpubPackage, resources: &[MediaFile], kepubify: Option<&Path>) -> Vec<R2Locator> {
    let is_kepub = is_kepub(epub, resources);
    let book = Path::new("book.epub");
    compute_positions(epub, book, resources, is_fixed_layout(epub), is_kepub, kepubify)
        .unwrap()
        .positions
}

#[test]
fn positions_of_kepub() {
    let epub = open("kepub.kepub.epub");
    let resources = get_resources(&epub).unwrap();
    assert!(is_kepub(&epub, &resources));
    let positions = positions(&epub, &resources, None);
    assert_eq!(positions.len(), 19);
    let at = |i: usize| {
        let location = positions[i].locations.as_ref().unwrap();
        (
            location.position.unwrap(),
            location.progression.unwrap(),
            positions[i].kobo_span.as_deref().unwrap(),
        )
    };
    assert_eq!(at(0), (1, 0.0, "kobo.1.1"));
    assert_eq!(at(1), (2, 0.055555556, "kobo.6.1"));
    assert_eq!(at(8), (9, 0.44444445, "kobo.54.1"));
    assert_eq!(positions[18].href, "OEBPS/p2.xhtml");
    assert_eq!(positions[18].locations.as_ref().unwrap().total_progression, Some(1.0));
}

#[test]
fn positions_of_fixed_layout_have_one_per_page() {
    let epub = open("fixed3.epub");
    assert!(is_fixed_layout(&epub) && is_fixed_layout(&open("cover2.epub")) && !is_fixed_layout(&open("full.epub")));
    let positions = positions(&epub, &get_resources(&epub).unwrap(), None);
    assert_eq!(positions.len(), 2);
    assert!(positions.iter().all(|p| p.kobo_span.as_deref() == Some("kobo.1.1")));
}

#[test]
fn positions_without_kobo_spans() {
    let epub = open("prefixed.epub");
    let resources = get_resources(&epub).unwrap();
    // a program which fails gives the same result as none
    for kepubify in [None, Some(Path::new("false"))] {
        let positions = positions(&epub, &resources, kepubify);
        assert_eq!(positions.len(), 8);
        assert_eq!(positions[0].kobo_span.as_deref(), Some("kobo.1.1"));
        assert!(positions[1..].iter().all(|p| p.kobo_span.is_none()));
    }
}

#[test]
fn page_counts() {
    for (name, count) in [
        ("full.epub", 2),
        ("divina.epub", 3),
        ("kepub.kepub.epub", 2),
        ("badxml.epub", 1),
    ] {
        assert_eq!(compute_page_count(&open(name)), count, "{name}");
    }
}

#[test]
fn broken_books() {
    assert!(is_epub(&fixture("full.epub")));
    assert!(!is_epub(&upstream("archives/zip-as-epub.epub")));
    assert!(EpubPackage::open(&upstream("archives/zip-as-epub.epub")).is_err());
    assert!(
        get_package_file_content(&fixture("full.epub"))
            .unwrap()
            .unwrap()
            .contains("<package")
    );
    assert_eq!(get_package_file_content(&upstream("archives/zip.zip")).unwrap(), None);

    // unquoted attributes, elements which are not closed, and entities of HTML
    let epub = open("badxml.epub");
    let hrefs: Vec<_> = epub.manifest.values().map(|i| i.href.as_str()).collect();
    assert_eq!(hrefs, ["a\u{a9}.xhtml"]);

    // a plus sign means space in a link, unlike in most other software
    let resources = get_resources(&open("plus.epub")).unwrap();
    let names: Vec<_> = resources.iter().map(|f| f.file_name.as_str()).collect();
    assert_eq!(names, ["a b.xhtml", "c+d.xhtml", "./x/../d.xhtml"]);
}
