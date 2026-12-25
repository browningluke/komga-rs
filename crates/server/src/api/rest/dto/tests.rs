use super::*;
use crate::web::error::ApiError;
use crate::web::json::from_slice;
use crate::web::validation::{Validate, Violations};
use komga_core::model::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn read<T: DeserializeOwned>(body: Value) -> T {
    from_slice(body.to_string().as_bytes()).unwrap_or_else(|e| panic!("{body}: {}", e.message()))
}

/// The names of the fields which are not valid, or none if the body is accepted.
fn invalid_fields<T: DeserializeOwned + Validate>(body: Value) -> Vec<String> {
    let mut violations = Violations::default();
    read::<T>(body).validate(&mut violations);
    let Err(error) = violations.into_result() else {
        return vec![];
    };
    let mut fields: Vec<_> = error.field_names().map(str::to_string).collect();
    fields.dedup();
    if fields.is_empty() {
        // the object itself
        fields.push(String::new());
    }
    fields
}

fn json_of(value: impl Serialize) -> String {
    serde_json::to_string(&value).unwrap()
}

fn status(result: Result<impl std::fmt::Debug, ApiError>) -> u16 {
    result.unwrap_err().status().as_u16()
}

fn book_metadata() -> BookMetadata {
    BookMetadata {
        summary: "summary".into(),
        release_date: "2020-01-31".parse().ok(),
        authors: vec![Author::new("a", "writer")],
        notable_entities: vec![NotableEntity::new("team", "x")],
        tags: ["tag".to_string()].into(),
        isbn: "9783161484100".into(),
        links: vec![WebLink {
            label: "l".into(),
            url: "http://a".into(),
        }],
        title_lock: true,
        ..BookMetadata::new("title", "1", 1.0)
    }
}

fn patch_book(body: Value) -> Result<BookMetadata, ApiError> {
    read::<BookMetadataUpdateDto>(body).patch(book_metadata())
}

#[test]
fn null_clears_some_properties_of_books() {
    let current = book_metadata();
    let same = |patched: BookMetadata| BookMetadata {
        created_date: current.created_date,
        last_modified_date: current.last_modified_date,
        ..patched
    };
    assert_eq!(same(patch_book(json!({})).unwrap()), current);
    let kept = json!({"title": null, "titleLock": null, "number": null, "numberSort": null});
    assert_eq!(same(patch_book(kept).unwrap()), current);
    let cleared = patch_book(json!({
        "summary": null, "releaseDate": null, "authors": null, "notableEntities": null, "tags": null, "isbn": null,
        "links": null,
    }));
    let expected = BookMetadata {
        title_lock: true,
        created_date: current.created_date,
        last_modified_date: current.last_modified_date,
        ..BookMetadata::new("title", "1", 1.0)
    };
    assert_eq!(same(cleared.unwrap()), expected);
}

#[test]
fn new_values_of_books_are_normalized() {
    let patched = patch_book(json!({
        "title": " New ", "titleLock": false, "number": "2", "numberSort": 2.5, "releaseDate": "2021-02-03",
        "authors": [{"name": " B ", "role": "Inker"}], "notableEntities": [{"kind": "Team", "name": " y "}],
        "tags": ["Zebra", "apple", "Mango", " "], "isbn": "978-3-16-148410-0",
        "links": [{"label": "x", "url": "http://b/c"}],
    }))
    .unwrap();
    assert_eq!((patched.title.as_str(), patched.title_lock), ("New", false));
    assert_eq!((patched.number.as_str(), patched.number_sort), ("2", 2.5));
    assert_eq!(patched.release_date, "2021-02-03".parse().ok());
    assert_eq!(patched.authors, [Author::new("B", "inker")]);
    assert_eq!(patched.notable_entities, [NotableEntity::new("team", "y")]);
    assert!(
        patched.tags.iter().eq(["apple", "zebra", "mango"]),
        "{:?}",
        patched.tags
    );
    assert_eq!(patched.isbn, "9783161484100");
    assert_eq!(patched.links[0].url, "http://b/c");
}

#[test]
fn links_must_be_uris() {
    // these pass the validation of URLs
    for link in [json!({"label": "x"}), json!({"label": "x", "url": "http://a/b c"})] {
        let body = json!({"links": [link]});
        assert!(invalid_fields::<BookMetadataUpdateDto>(body.clone()).is_empty());
        assert_eq!(status(patch_book(body.clone())), 500);
        let series = read::<SeriesMetadataUpdateDto>(body).patch(SeriesMetadata::new("x"));
        assert_eq!(status(series), 500);
    }
}

#[test]
fn validates_books() {
    for (body, expected) in [
        (json!({}), vec![]),
        (json!({"title": "", "number": " "}), vec!["title", "number"]),
        (json!({"isbn": "123"}), vec!["isbn"]),
        (json!({"isbn": ""}), vec![]),
        (
            json!({"authors": [{"name": "a", "role": "b"}, {"name": "a"}]}),
            vec!["authors[1].role"],
        ),
        (
            json!({"notableEntities": [{"name": ""}]}),
            vec!["notableEntities[0].kind", "notableEntities[0].name"],
        ),
        (
            json!({"links": [{"label": "", "url": "nope"}]}),
            vec!["links[0].label", "links[0].url"],
        ),
    ] {
        assert_eq!(
            invalid_fields::<BookMetadataUpdateDto>(body.clone()),
            expected,
            "{body}"
        );
    }
}

#[test]
fn updates_series() {
    let current = SeriesMetadata {
        summary: "summary".into(),
        reading_direction: Some(ReadingDirection::Vertical),
        age_rating: Some(10),
        total_book_count: Some(5),
        genres: ["g".to_string()].into(),
        sharing_labels: ["s".to_string()].into(),
        alternate_titles: vec![AlternateTitle {
            label: "l".into(),
            title: "t".into(),
        }],
        ..SeriesMetadata::new("title")
    };
    let patch = |body: Value| read::<SeriesMetadataUpdateDto>(body).patch(current.clone()).unwrap();
    assert_eq!(patch(json!({})), current);
    let kept = json!({"status": null, "title": null, "summary": null, "publisher": null, "language": null});
    assert_eq!(patch(kept), current);
    let cleared = patch(json!({
        "readingDirection": null, "ageRating": null, "totalBookCount": null, "genres": null, "tags": null,
        "sharingLabels": null, "links": null, "alternateTitles": null,
    }));
    let expected = SeriesMetadata {
        summary: "summary".into(),
        created_date: current.created_date,
        last_modified_date: current.last_modified_date,
        ..SeriesMetadata::new("title")
    };
    assert_eq!(cleared, expected);
    let changed = patch(json!({
        "status": "ENDED", "titleSort": "x", "language": "EN-us", "genres": ["Zebra", "apple"], "ageRating": 0,
        "alternateTitles": [{"label": "a", "title": "b"}], "genresLock": true,
    }));
    assert_eq!(
        (changed.status, changed.title_sort.as_str()),
        (SeriesStatus::Ended, "x")
    );
    assert_eq!((changed.language.as_str(), changed.age_rating), ("en-US", Some(0)));
    assert!(changed.genres.iter().eq(["apple", "zebra"]));
    assert!(changed.genres_lock);
    assert_eq!(changed.alternate_titles[0].title, "b");
}

#[test]
fn validates_series() {
    for (body, expected) in [
        (json!({"title": "", "titleSort": ""}), vec!["title", "titleSort"]),
        (
            json!({"ageRating": -1, "totalBookCount": 0}),
            vec!["ageRating", "totalBookCount"],
        ),
        (json!({"ageRating": 0, "totalBookCount": 1, "language": ""}), vec![]),
        (json!({"language": "nope nope"}), vec!["language"]),
        (
            json!({"alternateTitles": [{"label": "x"}]}),
            vec!["alternateTitles[0].title"],
        ),
    ] {
        assert_eq!(
            invalid_fields::<SeriesMetadataUpdateDto>(body.clone()),
            expected,
            "{body}"
        );
    }
}

#[test]
fn validates_other_requests() {
    let creation = json!({"name": " ", "ordered": true, "seriesIds": ["a", "a"]});
    assert_eq!(invalid_fields::<CollectionCreationDto>(creation), ["name", "seriesIds"]);
    let creation = json!({"name": "x", "bookIds": []});
    assert_eq!(invalid_fields::<ReadListCreationDto>(creation), ["bookIds"]);
    let update = json!({"name": "", "seriesIds": []});
    assert_eq!(invalid_fields::<CollectionUpdateDto>(update), ["name", "seriesIds"]);
    let update = json!({"name": null, "bookIds": null, "summary": ""});
    assert!(invalid_fields::<ReadListUpdateDto>(update).is_empty());
    let update = json!({"bookIds": ["a", "a"]});
    assert_eq!(invalid_fields::<ReadListUpdateDto>(update), ["bookIds"]);
    let hash = json!({"hash": "", "action": "IGNORE"});
    assert_eq!(invalid_fields::<PageHashCreationDto>(hash), ["hash"]);
    let progress = json!({"lastBookRead": -1});
    assert_eq!(
        invalid_fields::<TachiyomiReadProgressUpdateDto>(progress),
        ["lastBookRead"]
    );
    let library = json!({"name": "", "root": ""});
    assert_eq!(invalid_fields::<LibraryCreationDto>(library), ["name", "root"]);
}

/// The original doesn't say why, when the constraint is on the class.
#[test]
fn validates_progress() {
    for (body, expected) in [
        (json!({"page": 1}), vec![]),
        (json!({"completed": true}), vec![]),
        (json!({"page": 0}), vec!["page"]),
        (json!({}), vec![""]),
        (json!({"page": null, "completed": false}), vec![""]),
    ] {
        assert_eq!(
            invalid_fields::<ReadProgressUpdateDto>(body.clone()),
            expected,
            "{body}"
        );
    }
}

#[test]
fn defaults_of_requests() {
    let read_list: ReadListCreationDto = read(json!({"name": "x", "bookIds": ["a"]}));
    assert!(read_list.ordered && read_list.summary.is_empty());
    let batch: BookImportBatchDto = read(json!({"copyMode": "HARDLINK"}));
    assert_eq!((batch.books.len(), batch.copy_mode), (0, CopyMode::Hardlink));
    assert!(from_slice::<CollectionCreationDto>(br#"{"name":"x","seriesIds":["a"]}"#).is_err());
}

#[test]
fn libraries() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().to_str().unwrap();
    let created: LibraryCreationDto = read(json!({"name": "x", "root": format!("{path}//")}));
    let created = created.into_domain().unwrap();
    let url = format!("file:{path}/");
    let expected = Library {
        id: created.id.clone(),
        created_date: created.created_date,
        last_modified_date: created.last_modified_date,
        ..Library::new("x", &url)
    };
    assert_eq!(created, expected);

    let patch = |body: Value| read::<LibraryUpdateDto>(body).patch(created.clone()).unwrap();
    let changed = patch(json!({
        "name": "y", "scanInterval": "WEEKLY", "importComicInfoReadList": false, "oneshotsDirectory": "one",
        "scanDirectoryExclusions": ["Zebra", "apple"], "seriesCover": "LAST", "hashPages": null,
    }));
    assert_eq!((changed.name.as_str(), &changed.root), ("y", &url));
    assert_eq!(
        (changed.scan_interval, changed.series_cover),
        (ScanInterval::Weekly, SeriesCover::Last)
    );
    assert!(!changed.import_comicinfo_readlist && !changed.hash_pages);
    assert_eq!(changed.scan_directory_exclusions, ["apple", "Zebra"]);
    let patch = |body: Value| read::<LibraryUpdateDto>(body).patch(changed.clone()).unwrap();
    assert_eq!(patch(json!({})), changed);
    let cleared = patch(json!({"oneshotsDirectory": null, "scanDirectoryExclusions": null}));
    assert_eq!(
        (cleared.oneshots_directory, cleared.scan_directory_exclusions),
        (None, vec![])
    );
    assert_eq!(patch(json!({"oneshotsDirectory": " "})).oneshots_directory, None);

    assert_eq!(LibraryDto::new(changed.clone(), true).root, path);
    assert_eq!(LibraryDto::new(changed, false).root, "");
    assert_eq!(file_path_to_url("/nope/./x y/").unwrap(), "file:/nope/./x%20y");
    assert!(file_path_to_url("nope").unwrap().starts_with("file:/"));
    assert_eq!(status(file_path_to_url("/a\0")), 500);
}

#[test]
fn library_json() {
    let library = Library {
        id: "1".into(),
        ..Library::new("x", "file:/books/")
    };
    let expected = r#"{"id":"1","name":"x","root":"/books","importComicInfoBook":true,"importComicInfoSeries":true,"importComicInfoCollection":true,"importComicInfoReadList":true,"importComicInfoSeriesAppendVolume":true,"importEpubBook":true,"importEpubSeries":true,"importMylarSeries":true,"importLocalArtwork":true,"importBarcodeIsbn":true,"scanForceModifiedTime":false,"scanInterval":"EVERY_6H","scanOnStartup":false,"scanCbx":true,"scanPdf":true,"scanEpub":true,"scanDirectoryExclusions":[],"repairExtensions":false,"convertToCbz":false,"emptyTrashAfterScan":false,"seriesCover":"FIRST","hashFiles":true,"hashPages":false,"hashKoreader":false,"analyzeDimensions":true,"oneshotsDirectory":null,"unavailable":false}"#;
    assert_eq!(json_of(LibraryDto::new(library, true)), expected);
}

#[test]
fn responses() {
    let dimension = Dimension { width: 3, height: 4 };
    let thumbnail = Thumbnail {
        id: "1".into(),
        file_size: 5,
        ..Thumbnail::new("2", ThumbnailType::UserUploaded, "image/jpeg", dimension)
    };
    let expected = |owner: &str| {
        format!(
            r#"{{"id":"1","{owner}":"2","type":"USER_UPLOADED","selected":false,"mediaType":"image/jpeg","fileSize":5,"width":3,"height":4}}"#
        )
    };
    assert_eq!(json_of(ThumbnailBookDto::from(thumbnail.clone())), expected("bookId"));
    assert_eq!(
        json_of(ThumbnailSeriesDto::from(thumbnail.clone())),
        expected("seriesId")
    );
    assert_eq!(
        json_of(ThumbnailSeriesCollectionDto::from(thumbnail.clone())),
        expected("collectionId")
    );
    assert_eq!(json_of(ThumbnailReadListDto::from(thumbnail)), expected("readListId"));

    let date = "2026-12-25T10:24:50.120".parse().unwrap();
    let known = PageHashKnown {
        hash: "h".into(),
        size: None,
        action: PageHashAction::Ignore,
        delete_count: 1,
        match_count: 2,
        created_date: date,
        last_modified_date: date,
    };
    assert_eq!(
        json_of(PageHashKnownDto::from(known)),
        r#"{"hash":"h","size":null,"action":"IGNORE","deleteCount":1,"matchCount":2,"created":"2026-12-25T10:24:50.12","lastModified":"2026-12-25T10:24:50.12"}"#
    );

    let matched = ReadListRequestMatch {
        name: "n".into(),
        name_error_code: "ERR".into(),
        error_code: "ignored".into(),
        requests: vec![ReadListRequestBookMatches {
            request: ReadListRequestBook {
                series: ["s".to_string()].into(),
                number: "1".into(),
            },
            matches: vec![(
                ReadListRequestBookMatchSeries {
                    id: "2".into(),
                    title: "t".into(),
                    release_date: None,
                },
                vec![ReadListRequestBookMatchBook {
                    id: "3".into(),
                    number: "1".into(),
                    title: "b".into(),
                }],
            )],
        }],
    };
    assert_eq!(
        json_of(ReadListRequestMatchDto::from(matched)),
        r#"{"readListMatch":{"name":"n","errorCode":"ERR"},"requests":[{"request":{"series":["s"],"number":"1"},"matches":[{"series":{"seriesId":"2","title":"t","releaseDate":null},"books":[{"bookId":"3","number":"1","title":"b"}]}]}],"errorCode":""}"#
    );
}

#[test]
fn transient_books() {
    let date = "2026-12-25T10:24:50".parse().unwrap();
    let transient = |media_type: MediaType| TransientBook {
        book: Book {
            id: "1".into(),
            file_size: 2048,
            ..Book::new("x", "file:/books/x%20y.pdf", date)
        },
        media: Media {
            status: MediaStatus::Ready,
            media_type: Some(media_type.as_str().into()),
            pages: vec![BookPage {
                file_name: "1".into(),
                media_type: "".into(),
                dimension: Some(Dimension { width: 10, height: 20 }),
                file_hash: "".into(),
                file_size: None,
            }],
            page_count: 1,
            ..Media::default()
        },
        number: Some(1.0),
        series_id: None,
    };
    let zip = json_of(TransientBookDto::try_from(transient(MediaType::Zip)).unwrap());
    let expected = r#"{"id":"1","name":"x","url":"/books/x y.pdf","fileLastModified":"2026-12-25T10:24:50","sizeBytes":2048,"size":"2 KiB","status":"READY","mediaType":"application/zip","pages":[{"number":1,"fileName":"1","mediaType":"","width":10,"height":20,"sizeBytes":null,"size":""}],"files":[],"comment":"","number":1.0,"seriesId":null}"#;
    assert_eq!(zip, expected);
    // the pages of a PDF are the images which are made of them
    let pdf = TransientBookDto::try_from(transient(MediaType::Pdf)).unwrap();
    assert_eq!(
        (pdf.pages[0].media_type.as_str(), pdf.pages[0].height),
        ("image/jpeg", Some(6400))
    );
}
