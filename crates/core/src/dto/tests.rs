//! The expected JSON comes from the original server.
use super::*;
use crate::dto::kobo::*;
use crate::model::{R2Location, R2Locator, ReadProgress, SyncPointReadList};
use chrono::{DateTime, NaiveDateTime, Utc};
use indexmap::IndexMap;

fn date(s: &str) -> NaiveDateTime {
    s.parse().unwrap()
}

fn json(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap()
}

fn book() -> BookDto {
    BookDto {
        id: "0SMWN3NXK4EK1".into(),
        series_id: "0SMWN3NXK4EJZ".into(),
        series_title: "Books".into(),
        library_id: "0SMWN3NTQ48AW".into(),
        name: "The Book".into(),
        url: "/books/Books/The Book.epub".into(),
        number: 2,
        created: date("2026-12-25T10:24:50"),
        last_modified: date("2026-12-25T10:24:52.987"),
        file_last_modified: date("2026-12-25T10:24:43.057"),
        size_bytes: 73107,
        size: format_size(73107),
        media: MediaDto {
            status: "READY".into(),
            media_type: "application/epub+zip".into(),
            pages_count: 14,
            comment: "".into(),
            epub_divina_compatible: false,
            epub_is_kepub: false,
        },
        metadata: BookMetadataDto {
            title: "Ünï".into(),
            title_lock: false,
            summary: "s".into(),
            summary_lock: false,
            number: "2.5".into(),
            number_lock: false,
            number_sort: 2.5,
            number_sort_lock: false,
            release_date: "1999-05-12".parse().ok(),
            release_date_lock: false,
            authors: vec![Author::new("Bob", "writer"), Author::new("Al", "inker")],
            authors_lock: false,
            notable_entities: vec![NotableEntity::new("team", "X")],
            notable_entities_lock: false,
            tags: ["a".to_string(), "b".to_string()].into(),
            tags_lock: false,
            isbn: "9782413016878".into(),
            isbn_lock: false,
            links: vec![WebLink {
                label: "l".into(),
                url: "https://example.org/x?y=1".into(),
            }],
            links_lock: false,
            created: date("2026-12-25T10:24:50"),
            last_modified: date("2026-12-25T11:20:20"),
        },
        read_progress: None,
        deleted: false,
        file_hash: "9bd543fe13dd88a418d079635b584af6".into(),
        oneshot: false,
    }
}

#[test]
fn book_json() {
    let expected = r#"{"id":"0SMWN3NXK4EK1","seriesId":"0SMWN3NXK4EJZ","seriesTitle":"Books","libraryId":"0SMWN3NTQ48AW","name":"The Book","url":"/books/Books/The Book.epub","number":2,"created":"2026-12-25T10:24:50Z","lastModified":"2026-12-25T10:24:52Z","fileLastModified":"2026-12-25T10:24:43Z","sizeBytes":73107,"size":"71.4 KiB","media":{"status":"READY","mediaType":"application/epub+zip","pagesCount":14,"comment":"","epubDivinaCompatible":false,"epubIsKepub":false,"mediaProfile":"EPUB"},"metadata":{"title":"Ünï","titleLock":false,"summary":"s","summaryLock":false,"number":"2.5","numberLock":false,"numberSort":2.5,"numberSortLock":false,"releaseDate":"1999-05-12","releaseDateLock":false,"authors":[{"name":"Bob","role":"writer"},{"name":"Al","role":"inker"}],"authorsLock":false,"notableEntities":[{"kind":"team","name":"X"}],"notableEntitiesLock":false,"tags":["a","b"],"tagsLock":false,"isbn":"9782413016878","isbnLock":false,"links":[{"label":"l","url":"https://example.org/x?y=1"}],"linksLock":false,"created":"2026-12-25T10:24:50Z","lastModified":"2026-12-25T11:20:20Z"},"readProgress":null,"deleted":false,"fileHash":"9bd543fe13dd88a418d079635b584af6","oneshot":false}"#;
    assert_eq!(json(&book()), expected);
}

#[test]
fn restricted_book() {
    assert_eq!(book().restrict_url(false).url, "/books/Books/The Book.epub");
    assert_eq!(book().restrict_url(true).url, "The Book.epub");
}

#[test]
fn sizes() {
    for (bytes, expected) in [
        (0, "0 B"),
        (1023, "1,023 B"),
        (1024, "1 KiB"),
        (3260, "3.2 KiB"),
        (20693, "20.2 KiB"),
        (1024 * 1024 - 1, "1,024 KiB"),
        (5 << 40, "5 TiB"),
        (i64::MAX, "8,192 PiB"),
    ] {
        assert_eq!(format_size(bytes), expected);
    }
}

#[test]
fn series_json() {
    let now = date("2026-12-25T10:24:50");
    let series = SeriesDto {
        id: "0SMWN3NXK4EJZ".into(),
        library_id: "0SMWN3NTQ48AW".into(),
        name: "Books".into(),
        url: "/books/Books".into(),
        created: now,
        last_modified: now,
        file_last_modified: date("2026-12-25T10:24:43"),
        books_count: 2,
        books_read_count: 0,
        books_unread_count: 2,
        books_in_progress_count: 0,
        metadata: SeriesMetadataDto {
            status: "ONGOING".into(),
            status_lock: false,
            title: "Books".into(),
            title_lock: false,
            title_sort: "Books".into(),
            title_sort_lock: false,
            summary: "".into(),
            summary_lock: false,
            reading_direction: "LEFT_TO_RIGHT".into(),
            reading_direction_lock: false,
            publisher: "P".into(),
            publisher_lock: false,
            age_rating: Some(12),
            age_rating_lock: false,
            language: "fr-FR".into(),
            language_lock: false,
            genres: ["g1".to_string(), "g2".to_string()].into(),
            genres_lock: false,
            tags: ["st".to_string()].into(),
            tags_lock: false,
            total_book_count: None,
            total_book_count_lock: false,
            sharing_labels: ["kids".to_string()].into(),
            sharing_labels_lock: false,
            links: vec![],
            links_lock: false,
            alternate_titles: vec![AlternateTitle {
                label: "en".into(),
                title: "Alt".into(),
            }],
            alternate_titles_lock: false,
            created: now,
            last_modified: now,
        },
        books_metadata: BookMetadataAggregationDto {
            authors: vec![Author::new("Bob", "writer")],
            notable_entities: vec![NotableEntity::new("team", "X")],
            tags: ["a".to_string()].into(),
            release_date: "0101-01-01".parse().ok(),
            summary: "s".into(),
            summary_number: "2.5".into(),
            created: now,
            last_modified: now,
        },
        deleted: false,
        oneshot: false,
    };
    let expected = r#"{"id":"0SMWN3NXK4EJZ","libraryId":"0SMWN3NTQ48AW","name":"Books","url":"/books/Books","created":"2026-12-25T10:24:50Z","lastModified":"2026-12-25T10:24:50Z","fileLastModified":"2026-12-25T10:24:43Z","booksCount":2,"booksReadCount":0,"booksUnreadCount":2,"booksInProgressCount":0,"metadata":{"status":"ONGOING","statusLock":false,"title":"Books","titleLock":false,"titleSort":"Books","titleSortLock":false,"summary":"","summaryLock":false,"readingDirection":"LEFT_TO_RIGHT","readingDirectionLock":false,"publisher":"P","publisherLock":false,"ageRating":12,"ageRatingLock":false,"language":"fr-FR","languageLock":false,"genres":["g1","g2"],"genresLock":false,"tags":["st"],"tagsLock":false,"totalBookCount":null,"totalBookCountLock":false,"sharingLabels":["kids"],"sharingLabelsLock":false,"links":[],"linksLock":false,"alternateTitles":[{"label":"en","title":"Alt"}],"alternateTitlesLock":false,"created":"2026-12-25T10:24:50Z","lastModified":"2026-12-25T10:24:50Z"},"booksMetadata":{"authors":[{"name":"Bob","role":"writer"}],"notableEntities":[{"kind":"team","name":"X"}],"tags":["a"],"releaseDate":"0101-01-01","summary":"s","summaryNumber":"2.5","created":"2026-12-25T10:24:50Z","lastModified":"2026-12-25T10:24:50Z"},"deleted":false,"oneshot":false}"#;
    assert_eq!(json(&series), expected);
    assert_eq!(series.clone().restrict_url(false).url, "/books/Books");
    assert_eq!(series.restrict_url(true).url, "");
}

#[test]
fn tachiyomi_json() {
    let progress = TachiyomiReadProgressV2Dto {
        books_count: 2,
        books_read_count: 0,
        books_unread_count: 2,
        books_in_progress_count: 0,
        last_read_continuous_number_sort: 0.0,
        max_number_sort: 2.5,
    };
    let expected = r#"{"booksCount":2,"booksReadCount":0,"booksUnreadCount":2,"booksInProgressCount":0,"lastReadContinuousNumberSort":0.0,"maxNumberSort":2.5}"#;
    assert_eq!(json(&progress), expected);
}

#[test]
fn kobo_metadata_json() {
    let id = "0SMWN3NXK4EK1".to_string();
    let metadata = KoboBookMetadataDto {
        categories: vec![DUMMY_ID],
        contributor_roles: vec![ContributorDto { name: "Bob".into() }],
        contributors: vec!["Bob".into()],
        cover_image_id: Some("0SMWN3WRV49G2".into()),
        cross_revision_id: id.clone(),
        current_display_price: AmountDto {
            currency_code: Some("USD".into()),
            total_amount: 0,
        },
        current_love_display_price: AmountDto {
            currency_code: None,
            total_amount: 0,
        },
        description: Some(" ".into()),
        download_urls: vec![DownloadUrlDto {
            drm_type: "None",
            format: FormatDto::Epub3Fl,
            size: 74638,
            platform: "Generic",
            url: "http://localhost/x".into(),
        }],
        entitlement_id: id.clone(),
        external_ids: vec![],
        genre: DUMMY_ID,
        is_eligible_for_kobo_love: false,
        is_internet_archive: false,
        is_pre_order: false,
        is_social_enabled: true,
        isbn: None,
        language: "fr".into(),
        phonetic_pronunciations: IndexMap::new(),
        publication_date: Some(date("0101-01-01T00:00:00").and_utc()),
        publisher: Some(PublisherDto {
            imprint: "".into(),
            name: "P".into(),
        }),
        revision_id: id.clone(),
        series: Some(KoboSeriesDto {
            id: "0SMWN3NXK4EJZ".into(),
            name: "Books".into(),
            number: "1".into(),
            number_float: 1.0,
        }),
        slug: None,
        sub_title: None,
        title: "Ünï".into(),
        work_id: id,
        is_kepub: false,
        is_pre_paginated: true,
        file_size: 5,
        extra_file_sizes: IndexMap::new(),
    };
    let expected = r#"{"Categories":["00000000-0000-0000-0000-000000000001"],"ContributorRoles":[{"Name":"Bob"}],"Contributors":["Bob"],"CoverImageId":"0SMWN3WRV49G2","CrossRevisionId":"0SMWN3NXK4EK1","CurrentDisplayPrice":{"CurrencyCode":"USD","TotalAmount":0},"CurrentLoveDisplayPrice":{"TotalAmount":0},"Description":" ","DownloadUrls":[{"DrmType":"None","Format":"EPUB3FL","Size":74638,"Platform":"Generic","Url":"http://localhost/x"}],"EntitlementId":"0SMWN3NXK4EK1","ExternalIds":[],"Genre":"00000000-0000-0000-0000-000000000001","IsEligibleForKoboLove":false,"IsInternetArchive":false,"IsPreOrder":false,"IsSocialEnabled":true,"Language":"fr","PhoneticPronunciations":{},"PublicationDate":"0101-01-01T00:00:00Z","Publisher":{"Imprint":"","Name":"P"},"RevisionId":"0SMWN3NXK4EK1","Series":{"Id":"0SMWN3NXK4EJZ","Name":"Books","Number":"1","NumberFloat":1.0},"Title":"Ünï","WorkId":"0SMWN3NXK4EK1"}"#;
    assert_eq!(json(&metadata), expected);
    let result = json(&SyncResultDto::ChangedProductMetadata(Box::new(metadata)));
    assert_eq!(result, format!(r#"{{"ChangedProductMetadata":{expected}}}"#));
}

#[test]
fn kobo_reading_state() {
    let at = date("2026-12-25T10:24:50");
    let mut progress = ReadProgress {
        created_date: at,
        last_modified_date: at,
        ..ReadProgress::new("0SMWN3NXK4EK1", "user", 1, false)
    };
    let expected = r#"{"Created":"2026-12-25T10:24:50Z","CurrentBookmark":{"LastModified":"2026-12-25T10:24:50Z"},"EntitlementId":"0SMWN3NXK4EK1","LastModified":"2026-12-25T10:24:50Z","PriorityTimestamp":"2026-12-25T10:24:50Z","Statistics":{"LastModified":"2026-12-25T10:24:50Z"},"StatusInfo":{"LastModified":"2026-12-25T10:24:50Z","Status":"Reading","TimesStartedReading":1}}"#;
    assert_eq!(json(&ReadingStateDto::from(&progress)), expected);

    progress.completed = true;
    progress.locator = Some(R2Locator {
        href: "a.xhtml".into(),
        kobo_span: Some("kobo.1.2".into()),
        locations: Some(R2Location {
            progression: Some(0.5),
            total_progression: Some(0.25),
            ..R2Location::default()
        }),
        ..R2Locator::default()
    });
    let state = ReadingStateDto::from(&progress);
    let bookmark = r#"{"LastModified":"2026-12-25T10:24:50Z","ProgressPercent":25.0,"ContentSourceProgressPercent":50.0,"Location":{"Value":"kobo.1.2","Type":"KoboSpan","Source":"a.xhtml"}}"#;
    assert_eq!(json(&state.current_bookmark), bookmark);
    assert_eq!(state.status_info.status, StatusDto::Finished);
    let update: ReadingStateStateUpdateDto =
        serde_json::from_str(&format!(r#"{{"ReadingStates":[{}]}}"#, json(&state))).unwrap();
    assert_eq!(update.reading_states, [state]);
}

#[test]
fn kobo_tag_and_dates() {
    let read_list = SyncPointReadList {
        sync_point_id: "s".into(),
        read_list_id: "r".into(),
        read_list_name: "On Deck".into(),
        created_date: date("2026-12-25T10:24:43.057"),
        last_modified_date: date("2026-12-25T11:20:24.753886418"),
        synced: false,
    };
    let tag = WrappedTagDto::new(&read_list, Some(vec![TagItemDto::new("b")]));
    let expected = r#"{"NewTag":{"Tag":{"Id":"r","Created":"2026-12-25T10:24:43.057Z","LastModified":"2026-12-25T11:20:24.753886418Z","Name":"On Deck","Type":"UserTag","Items":[{"RevisionId":"b","Type":"ProductRevisionTagItem"}]}}}"#;
    assert_eq!(json(&SyncResultDto::NewTag(tag)), expected);

    let period = PeriodDto {
        from: "2026-12-25T10:00:00.5+01:00".parse::<DateTime<Utc>>().unwrap(),
    };
    assert_eq!(json(&period), r#"{"From":"2026-12-25T09:00:00.5Z"}"#);
}

#[test]
fn kobo_removed_book() {
    let expected = r#"{"Categories":["00000000-0000-0000-0000-000000000001"],"ContributorRoles":[],"Contributors":[],"CoverImageId":"1","CrossRevisionId":"1","CurrentDisplayPrice":{"CurrencyCode":"USD","TotalAmount":0},"CurrentLoveDisplayPrice":{"TotalAmount":0},"DownloadUrls":[],"EntitlementId":"1","ExternalIds":[],"Genre":"00000000-0000-0000-0000-000000000001","IsEligibleForKoboLove":false,"IsInternetArchive":false,"IsPreOrder":false,"IsSocialEnabled":true,"Language":"en","PhoneticPronunciations":{},"RevisionId":"1","Title":"1","WorkId":"1"}"#;
    let removed = KoboBookMetadataDto::removed("1");
    assert_eq!(serde_json::to_string(&removed).unwrap(), expected);
}
