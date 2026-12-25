//! Ports `EpubMetadataProvider.kt`.
use super::not_blank;
use chrono::NaiveDate;
use komga_core::model::{
    Author, BookMetadataPatch, BookMetadataPatchCapability, BookWithMedia, Library, MediaType, MetadataPatchTarget,
    ReadingDirection, SeriesMetadataPatch,
};
use komga_core::text::to_float_or_null;
use komga_core::{Result, bcp47, isbn};
use komga_media::markup::{Document, Element, Syntax, clean};
use komga_media::mediacontainer::epub::get_package_file_content;
use regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;

pub const CAPABILITIES: &[BookMetadataPatchCapability] = &[
    BookMetadataPatchCapability::Title,
    BookMetadataPatchCapability::Summary,
    BookMetadataPatchCapability::ReleaseDate,
    BookMetadataPatchCapability::Authors,
    BookMetadataPatchCapability::Isbn,
];

pub fn should_library_handle_patch(library: &Library, target: MetadataPatchTarget) -> bool {
    match target {
        MetadataPatchTarget::Book => library.import_epub_book,
        MetadataPatchTarget::Series => library.import_epub_series,
        _ => false,
    }
}

pub fn get_book_metadata_from_book(book: &BookWithMedia) -> Result<Option<BookMetadataPatch>> {
    Ok(get_opf(book)?.map(|opf| book_metadata(&opf)))
}

pub fn get_series_metadata_from_book(book: &BookWithMedia) -> Result<Option<SeriesMetadataPatch>> {
    Ok(get_opf(book)?.map(|opf| series_metadata(&opf)))
}

fn get_opf(book: &BookWithMedia) -> Result<Option<Document>> {
    if book.media.media_type.as_deref() != Some(MediaType::Epub.as_str()) {
        return Ok(None);
    }
    let content = get_package_file_content(&book.book.path())?;
    Ok(content.map(|c| Document::parse(&c, Syntax::Xml)))
}

/// All elements of the metadata with this name.
fn select<'a>(opf: &'a Document, name: &'a str) -> impl Iterator<Item = Element<'a>> {
    opf.select_children("metadata", name)
}

fn select_first(opf: &Document, name: &str) -> Option<String> {
    not_blank(select(opf, name).next().map(Element::text))
}

fn select_collection(opf: &Document) -> Option<Element<'_>> {
    select(opf, "meta").find(|e| e.attr_is("property", "belongs-to-collection"))
}

fn book_metadata(opf: &Document) -> BookMetadataPatch {
    let metas = || select(opf, "meta");
    let roles: HashMap<_, _> = metas()
        .filter(|e| e.attr_is("property", "role") && e.attr_is("scheme", "marc:relators"))
        .map(|e| {
            let refines = e.attr("refines");
            (refines.strip_prefix('#').unwrap_or(refines), e.text())
        })
        .collect();
    let authors: Vec<_> = select(opf, "creator")
        .filter_map(|e| {
            let name = not_blank(Some(e.text()))?;
            let own_role = Some(e.attr("opf:role")).filter(|r| !r.trim().is_empty());
            let refined_role = || roles.get(e.attr("id")).map(String::as_str);
            Some(Author::new(&name, author_role(own_role.or_else(refined_role))))
        })
        .collect();
    let isbn = select(opf, "identifier").find_map(|e| {
        let identifier = e.text().to_lowercase();
        isbn::validate(identifier.strip_prefix("isbn:").unwrap_or(&identifier))
    });
    let series_index = select_collection(opf).and_then(|collection| {
        let refines = format!("#{}", collection.attr("id"));
        let position = metas().find(|e| e.attr_is("refines", &refines) && e.attr_is("property", "group-position"));
        position.map(Element::text)
    });
    BookMetadataPatch {
        title: select_first(opf, "title"),
        summary: not_blank(select_first(opf, "description").map(|d| clean(&d))),
        number_sort: series_index.as_deref().and_then(to_float_or_null),
        number: not_blank(series_index),
        release_date: select_first(opf, "date").and_then(|d| parse_date(&d)),
        authors: (!authors.is_empty()).then_some(authors),
        isbn,
        ..Default::default()
    }
}

/// From the codes of the Library of Congress.
fn author_role(relator: Option<&str>) -> &'static str {
    match relator {
        Some("clr") => "colorist",
        Some("cov") => "cover",
        Some("edt") => "editor",
        Some("art" | "ill") => "penciller",
        Some("trl") => "translator",
        _ => "writer",
    }
}

fn series_metadata(opf: &Document) -> SeriesMetadataPatch {
    let title = not_blank(select_collection(opf).map(Element::text));
    let genres: Vec<_> = select(opf, "subject")
        .filter_map(|e| not_blank(Some(e.text())))
        .collect();
    let spine = opf.elements().find(|e| e.is_local("spine"));
    let language = select_first(opf, "language").filter(|l| bcp47::is_valid(l));
    SeriesMetadataPatch {
        title_sort: title.clone(),
        title,
        reading_direction: match spine.map(|e| e.attr("page-progression-direction")) {
            Some("rtl") => Some(ReadingDirection::RightToLeft),
            Some("ltr") => Some(ReadingDirection::LeftToRight),
            _ => None,
        },
        publisher: select_first(opf, "publisher"),
        language: language.map(|l| bcp47::normalize(&l)),
        genres: (!genres.is_empty()).then(|| genres.into_iter().collect()),
        ..Default::default()
    }
}

static DATE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    let offset = "(?:Z|[+-](?:[01][0-9]|2[0-3]):[0-5][0-9](?::[0-5][0-9])?)";
    let time = r"(?:[01][0-9]|2[0-3]):[0-5][0-9](?::[0-5][0-9](?:\.[0-9]{0,9})?)?";
    Regex::new(&format!(
        r"(?i)^(-?[0-9]{{4}}|[+-][0-9]{{5,10}})-([0-9]{{2}})-([0-9]{{2}})(?:{offset}|T{time}(?:{offset}(?:\[[a-z0-9~/._+:-]+\])?)?)?$"
    ))
    .ok()
});

/// Dates in the ISO format, where the time is ignored.
fn parse_date(date: &str) -> Option<NaiveDate> {
    let captures = DATE.as_ref()?.captures(date)?;
    if &captures[1] == "-0000" {
        return None;
    }
    NaiveDate::from_ymd_opt(
        captures[1].parse().ok()?,
        captures[2].parse().ok()?,
        captures[3].parse().ok()?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use komga_core::model::{Book, Media, MediaStatus};
    use komga_core::url::path_to_url;
    use std::path::Path;

    fn opf(name: &str) -> Document {
        let path = format!("{}/../../tests/fixtures/epub/{name}", env!("CARGO_MANIFEST_DIR"));
        Document::parse(&std::fs::read_to_string(path).unwrap(), Syntax::Xml)
    }

    fn date(year: i32, month: u32, day: u32) -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(year, month, day)
    }

    fn authors(patch: &BookMetadataPatch) -> Vec<(&str, &str)> {
        let authors = patch.authors.iter().flatten();
        authors.map(|a| (a.name.as_str(), a.role.as_str())).collect()
    }

    #[test]
    fn given_epub_3_opf_when_getting_book_metadata_then_metadata_patch_is_valid() {
        for file in ["Panik im Paradies.opf", "Panik im Paradies - namespace.opf"] {
            let patch = book_metadata(&opf(file));
            assert_eq!(patch.title.as_deref(), Some("Panik im Paradies"));
            assert!(
                patch
                    .summary
                    .as_ref()
                    .unwrap()
                    .starts_with("Bereits im ersten Band \"Panik")
            );
            assert_eq!(patch.release_date, date(1999, 7, 31));
            assert_eq!(authors(&patch), [("Ulf Blanck", "writer"), ("The Editor", "editor")]);
            assert_eq!(patch.isbn.as_deref(), Some("9783440077894"));
            assert_eq!((patch.number.as_deref(), patch.number_sort), (Some("1.5"), Some(1.5)));
        }
    }

    #[test]
    fn given_another_epub_3_opf_when_getting_book_metadata_then_metadata_patch_is_valid() {
        let patch = book_metadata(&opf("Die Drei 3.opf"));
        assert_eq!(
            patch.title.as_deref(),
            Some("Die Drei Fragezeichen-Kids, Bd.3, Invasion Der Fliegen")
        );
        assert!(patch.summary.is_some());
        assert_eq!(patch.release_date, date(1999, 7, 31));
        assert_eq!(
            authors(&patch),
            [("Ulf Blanck", "writer"), ("Stefanie Wegner", "writer")]
        );
        assert_eq!(patch.isbn.as_deref(), Some("9783440077931"));
        assert_eq!((patch.number.as_deref(), patch.number_sort), (Some("3"), Some(3.0)));
    }

    #[test]
    fn given_epub_2_opf_when_getting_book_metadata_then_metadata_patch_is_valid() {
        let patch = book_metadata(&opf("1979.opf"));
        assert_eq!(patch.title.as_deref(), Some("1979"));
        assert_eq!(patch.release_date, date(101, 1, 1));
        assert_eq!(
            authors(&patch),
            [("Kracht, Christian", "writer"), ("The Editor", "editor")]
        );
        assert_eq!((patch.isbn, patch.number, patch.number_sort), (None, None, None));
    }

    #[test]
    fn given_real_epub_3_when_getting_book_metadata_then_metadata_patch_is_valid() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"));
        let path = path.join("../../tests/fixtures/epub/The Incomplete Theft - Ralph Burke.epub");
        let mut book = BookWithMedia {
            book: Book::new("Epub", path_to_url(&path, false), Default::default()),
            media: Media {
                status: MediaStatus::Ready,
                media_type: Some("application/epub+zip".to_owned()),
                ..Default::default()
            },
        };
        let patch = get_book_metadata_from_book(&book).unwrap().unwrap();
        assert_eq!(patch.title.as_deref(), Some("The Incomplete Theft"));
        assert_eq!(patch.release_date, date(2021, 6, 20));
        assert_eq!(authors(&patch), [("Ralph Burke", "writer")]);
        assert_eq!(
            (patch.summary, patch.isbn, patch.number, patch.number_sort),
            (None, None, None, None)
        );
        book.media.media_type = Some("application/zip".to_owned());
        assert_eq!(get_book_metadata_from_book(&book).unwrap(), None);
        assert_eq!(get_series_metadata_from_book(&book).unwrap(), None);
    }

    #[test]
    fn given_opf_when_getting_series_metadata_then_metadata_patch_is_valid() {
        let genres = |names: &[&str]| Some(names.iter().map(|n| (*n).to_owned()).collect());
        let title = Some("Die drei ??? Kids".to_owned());
        let expected = SeriesMetadataPatch {
            title: title.clone(),
            title_sort: title.clone(),
            reading_direction: Some(ReadingDirection::RightToLeft),
            publisher: Some("Kosmos".to_owned()),
            language: Some("de".to_owned()),
            genres: genres(&["Kinder- und Jugendbücher"]),
            ..Default::default()
        };
        assert_eq!(series_metadata(&opf("Panik im Paradies.opf")), expected);
        assert_eq!(series_metadata(&opf("Panik im Paradies - namespace.opf")), expected);
        let expected = SeriesMetadataPatch {
            title: title.clone(),
            title_sort: title,
            publisher: Some("Franckh-Kosmos Verlag".to_owned()),
            language: Some("de".to_owned()),
            genres: genres(&[
                "Kinder- und Jugendbücher",
                "Juvenile Fiction",
                "Mysteries & Detective Stories",
            ]),
            ..Default::default()
        };
        assert_eq!(series_metadata(&opf("Die Drei 3.opf")), expected);
        let expected = SeriesMetadataPatch {
            language: Some("de".to_owned()),
            ..Default::default()
        };
        assert_eq!(series_metadata(&opf("1979.opf")), expected);
    }

    /// Results taken from the original.
    #[test]
    fn edge_cases() {
        let metadata = |xml: &str| {
            book_metadata(&Document::parse(
                &format!("<p><metadata>{xml}</metadata></p>"),
                Syntax::Xml,
            ))
        };
        let html = "<dc:description>&lt;p&gt;a &amp;amp; b&lt;/p&gt;c&amp;nbsp;d&lt;br&gt;e</dc:description>";
        assert_eq!(metadata(html).summary.as_deref(), Some("a &amp; bc&nbsp;de"));
        // only the first one counts, even when it is empty
        assert_eq!(metadata("<title/><title>x</title>").title, None);
        let roles = "<creator id='1'>A</creator><creator id='2'>B</creator><creator opf:role='xyz' id='1'>C</creator>\
            <meta refines='#1' property='role' scheme='marc:relators'>edt</meta>\
            <meta refines='#2' property='role'>edt</meta>";
        assert_eq!(
            authors(&metadata(roles)),
            [("A", "editor"), ("B", "writer"), ("C", "writer")]
        );
        assert_eq!(metadata("<identifier>urn:isbn:9783440077894</identifier>").isbn, None);
        let isbn = metadata("<identifier>x</identifier><identifier>ISBN:978-3-440-07789-4</identifier>").isbn;
        assert_eq!(isbn.as_deref(), Some("9783440077894"));
    }

    /// Results taken from Java.
    #[test]
    fn dates() {
        for valid in [
            "2020-01-02",
            "2020-01-02Z",
            "2020-01-02+01:00",
            "2020-01-02T10:11",
            "2020-01-02t10:11:12z",
            "2020-01-02T10:11:12.",
            "2020-01-02T10:11:12.123456789-08:00",
            "2020-01-02T10:11:12+01:00[Europe/Paris]",
        ] {
            assert_eq!(parse_date(valid), date(2020, 1, 2), "{valid}");
        }
        assert_eq!(parse_date("+12020-01-02"), date(12020, 1, 2));
        assert_eq!(parse_date("-0101-01-01"), date(-101, 1, 1));
        for invalid in [
            "",
            "2020",
            "2020-01",
            "2020-1-2",
            "2021-02-29",
            "2020-01-02+0100",
            "2020-01-02T10",
            "2020-01-02T24:00:00",
            "2020-01-02T10:11:60Z",
            "2020-01-02 10:11:12",
            "2020-01-02T10:11:12[Europe/Paris]",
            "12020-01-01",
            "+2020-01-01",
            "-0000-01-01",
            " 2020-01-02",
        ] {
            assert_eq!(parse_date(invalid), None, "{invalid}");
        }
    }
}
