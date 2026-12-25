use super::*;
use dto::{AgeRating, YesNo};

fn s(text: &str) -> Option<String> {
    Some(text.to_owned())
}

fn arc(name: &str, number: Option<i32>) -> ReadListEntry {
    ReadListEntry {
        name: name.to_owned(),
        number,
    }
}

fn story_arcs(arcs: &str, numbers: Option<&str>) -> Vec<ReadListEntry> {
    let comic_info = ComicInfo {
        story_arc: s(arcs),
        story_arc_number: numbers.map(str::to_owned),
        ..Default::default()
    };
    book_metadata(comic_info).unwrap().read_lists
}

#[test]
fn given_comic_info_when_getting_book_metadata_then_metadata_patch_is_valid() {
    let patch = book_metadata(ComicInfo {
        title: s("title"),
        summary: s("summary"),
        number: s("010"),
        year: Some(2020),
        month: Some(2),
        alternate_series: s("story arc"),
        alternate_number: s("5"),
        story_arc: s("one, two, three"),
        web: s("   https://a.example.org/comic/1    https://b.example.org/comic/2   not:valid "),
        tags: s("dark, Occult"),
        gtin: s("9783440077894"),
        locations: s("Tokyo, Paris, London"),
        teams: s("Les bleus, les rouges"),
        characters: s("Pierre, Paul"),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(patch.title, s("title"));
    assert_eq!(patch.summary, s("summary"));
    assert_eq!((patch.number, patch.number_sort), (s("010"), Some(10.0)));
    assert_eq!(patch.release_date, NaiveDate::from_ymd_opt(2020, 2, 1));
    assert_eq!(patch.isbn, s("9783440077894"));
    assert_eq!(
        patch.read_lists,
        [
            arc("story arc", Some(5)),
            arc("one", None),
            arc("two", None),
            arc("three", None)
        ]
    );
    let link = |host: &str, path: &str| WebLink {
        label: host.to_owned(),
        url: format!("https://{host}{path}"),
    };
    assert_eq!(
        patch.links,
        Some(vec![
            link("a.example.org", "/comic/1"),
            link("b.example.org", "/comic/2")
        ])
    );
    assert_eq!(patch.tags, Some(["dark".to_owned(), "occult".to_owned()].into()));
    let entities: Vec<_> = patch
        .notable_entities
        .iter()
        .flatten()
        .map(|e| (e.kind.as_str(), e.name.as_str()))
        .collect();
    assert_eq!(
        entities,
        [
            ("location", "Tokyo"),
            ("location", "Paris"),
            ("location", "London"),
            ("team", "Les bleus"),
            ("team", "les rouges"),
            ("character", "Pierre"),
            ("character", "Paul"),
        ]
    );
}

#[test]
fn given_comic_info_with_story_arc_number_then_only_valid_pairs_are_kept() {
    assert_eq!(story_arcs("one", Some("6")), [arc("one", Some(6))]);
    assert_eq!(
        story_arcs("one, two", Some("6, 7, 8")),
        [arc("one", Some(6)), arc("two", Some(7))]
    );
    assert_eq!(
        story_arcs("one, two, three", Some("6, 7")),
        [arc("one", Some(6)), arc("two", Some(7))]
    );
    assert_eq!(
        story_arcs("one, two, three", Some("6, x, 8")),
        [arc("one", Some(6)), arc("three", Some(8))]
    );
    assert_eq!(
        story_arcs("one, , three", Some("6, 7, 8")),
        [arc("one", Some(6)), arc("three", Some(8))]
    );
    assert_eq!(story_arcs("one", Some("")), []);
}

#[test]
fn given_comic_info_with_blank_values_when_getting_book_metadata_then_blank_values_are_omitted() {
    let blank = ComicInfo {
        title: s(""),
        summary: s(""),
        number: s(""),
        alternate_series: s(""),
        alternate_number: s(""),
        story_arc: s(""),
        penciller: s(""),
        gtin: s(""),
        web: s(""),
        tags: s(" ,"),
        ..Default::default()
    };
    assert_eq!(book_metadata(blank).unwrap(), BookMetadataPatch::default());
}

#[test]
fn given_comic_info_with_dates_when_getting_book_metadata_then_release_date_is_set() {
    let release_date = |year, month, day| {
        let comic_info = ComicInfo {
            year,
            month,
            day,
            ..Default::default()
        };
        book_metadata(comic_info).map(|p| p.release_date)
    };
    assert_eq!(release_date(None, Some(2), None).unwrap(), None);
    assert_eq!(
        release_date(Some(2020), None, None).unwrap(),
        NaiveDate::from_ymd_opt(2020, 1, 1)
    );
    assert!(release_date(Some(2020), Some(13), None).is_err());
    assert!(release_date(Some(2021), Some(2), Some(29)).is_err());
    assert!(release_date(Some(-1), Some(-1), Some(-1)).is_err());
}

#[test]
fn given_comic_info_with_authors_when_getting_book_metadata_then_authors_are_set() {
    let patch = book_metadata(ComicInfo {
        writer: s("writer, writer2"),
        penciller: s("penciller"),
        inker: s("inker"),
        colorist: s("colorist"),
        editor: s("editor"),
        translator: s("translator"),
        letterer: s("letterer"),
        cover_artist: s("coverArtist"),
        ..Default::default()
    })
    .unwrap();
    let authors: Vec<_> = patch
        .authors
        .iter()
        .flatten()
        .map(|a| (a.name.as_str(), a.role.as_str()))
        .collect();
    assert_eq!(
        authors,
        [
            ("writer", "writer"),
            ("writer2", "writer"),
            ("penciller", "penciller"),
            ("inker", "inker"),
            ("colorist", "colorist"),
            ("letterer", "letterer"),
            ("coverArtist", "cover"),
            ("editor", "editor"),
            ("translator", "translator"),
        ]
    );
}

#[test]
fn given_comic_info_when_getting_series_metadata_then_metadata_patch_is_valid() {
    let comic_info = ComicInfo {
        series: s("séries"),
        volume: Some(2020),
        series_group: s("multiple,collections"),
        publisher: s("publisher"),
        age_rating: Some(AgeRating::Ma15),
        manga: Some(Manga::YesAndRightToLeft),
        language_iso: s("en"),
        count: Some(10),
        genre: s("Action, Adventure"),
        ..Default::default()
    };
    let names = |a: &str, b: &str| [a.to_owned(), b.to_owned()].into();
    let mut expected = SeriesMetadataPatch {
        title: s("séries (2020)"),
        title_sort: s("séries (2020)"),
        status: None,
        summary: None,
        reading_direction: Some(ReadingDirection::RightToLeft),
        publisher: s("publisher"),
        age_rating: Some(15),
        language: s("en"),
        genres: Some(names("Action", "Adventure")),
        total_book_count: Some(10),
        collections: names("multiple", "collections"),
    };
    assert_eq!(series_metadata(comic_info.clone(), true), expected);
    expected.title = s("séries");
    expected.title_sort = s("séries");
    assert_eq!(series_metadata(comic_info, false), expected);
}

#[test]
fn given_comic_info_with_language_when_getting_series_metadata_then_it_is_normalized() {
    for (language, expected) in [
        ("fra", Some("fr")),
        ("fra-be", Some("fr-BE")),
        ("JA", Some("ja")),
        ("en-us", Some("en-US")),
        ("japanese", None),
        ("", None),
    ] {
        let comic_info = ComicInfo {
            language_iso: s(language),
            ..Default::default()
        };
        assert_eq!(
            series_metadata(comic_info, true).language.as_deref(),
            expected,
            "{language}"
        );
    }
}

#[test]
fn given_comic_info_with_blank_values_when_getting_series_metadata_then_blank_values_are_omitted() {
    let comic_info = ComicInfo {
        series: s(""),
        genre: s(""),
        language_iso: s(""),
        publisher: s(""),
        series_group: s(""),
        ..Default::default()
    };
    assert_eq!(series_metadata(comic_info, true), SeriesMetadataPatch::default());
}

#[test]
fn given_series_and_volume_when_computing_series_name_then_it_is_correct() {
    for (series, volume, expected) in [
        (Some(""), None, None),
        (None, Some(2), None),
        (Some("Series"), None, Some("Series")),
        (Some("Series"), Some(1), Some("Series")),
        (Some("Series"), Some(10), Some("Series (10)")),
    ] {
        assert_eq!(
            compute_series_from_series_and_volume(series, volume).as_deref(),
            expected
        );
    }
}

fn parse(body: &str) -> Result<ComicInfo, String> {
    ComicInfo::parse(format!("<?xml version=\"1.0\"?>\n<ComicInfo>{body}</ComicInfo>").as_bytes()).map(Option::unwrap)
}

#[test]
fn given_valid_xml_file_when_deserializing_then_properties_are_available() {
    let comic_info = parse(
        "<Title>v01 - A &amp; B</Title>
        <Series>Series</Series>
        <Web>https://example.org/1</Web>
        <Summary>One line
            and another</Summary>
        <Count>10</Count>
        <Year>2018</Year>
        <Translator>The translator</Translator>
        <PageCount>237</PageCount>
        <LanguageISO>en</LanguageISO>
        <AgeRating>MA15+</AgeRating>
        <BlackAndWhite>No</BlackAndWhite>
        <Manga>No</Manga>
        <GTIN>ABC123</GTIN>
        <Pages><Page Image=\"0\" Type=\"FrontCover\" /></Pages>
        <StoryArcNumber>2</StoryArcNumber>
        <ScanInformation></ScanInformation>",
    );
    let expected = ComicInfo {
        title: s("v01 - A & B"),
        series: s("Series"),
        web: s("https://example.org/1"),
        summary: s("One line\n            and another"),
        count: Some(10),
        year: Some(2018),
        translator: s("The translator"),
        page_count: Some(237),
        language_iso: s("en"),
        age_rating: Some(AgeRating::Ma15),
        black_and_white: Some(YesNo::No),
        manga: Some(Manga::No),
        gtin: s("ABC123"),
        story_arc_number: s("2"),
        scan_information: s(""),
        ..Default::default()
    };
    assert_eq!(comic_info.unwrap(), expected);
}

#[test]
fn given_incorrect_enum_values_when_deserializing_then_it_is_ignored() {
    let xml = "<AgeRating>Non existent</AgeRating><BlackAndWhite>x</BlackAndWhite><Manga>x</Manga>";
    assert_eq!(parse(xml).unwrap(), ComicInfo::default());
}

#[test]
fn library_settings() {
    let mut library = Library::new("l", "file:/l/");
    library.import_comicinfo_readlist = false;
    library.import_comicinfo_series = false;
    assert!(should_library_handle_patch(&library, MetadataPatchTarget::Book));
    assert!(should_library_handle_patch(&library, MetadataPatchTarget::Collection));
    assert!(!should_library_handle_patch(&library, MetadataPatchTarget::ReadList));
    assert!(!should_library_handle_patch(&library, MetadataPatchTarget::Series));
}
