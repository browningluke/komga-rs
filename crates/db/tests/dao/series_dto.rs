//! Ports `SeriesDtoDaoTest.kt`. The search itself is tested with the index, here the ids are already found.
use super::*;
use dao::series_dto::*;
use komga_core::dto::SeriesDto;
use komga_core::page::{Page, Pageable};
use komga_core::search::{SearchContext, SearchField, SeriesSearch};

fn names(page: &Page<SeriesDto>) -> Vec<&str> {
    page.content.iter().map(|s| s.name.as_str()).collect()
}

/// 1 is in progress, 2 is read, 3 is unread, and 4 has books of each kind.
async fn setup_progress(c: &mut Conn) -> (Vec<Series>, KomgaUser) {
    let library = create_library(c, "library").await;
    let user = create_user(c, KomgaUser::new("user@example.org", "")).await;
    let mut created = vec![];
    for (i, statuses) in [
        [Some(false); 3],
        [Some(true); 3],
        [None; 3],
        [Some(false), Some(true), None],
    ]
    .iter()
    .enumerate()
    {
        let series = create_series(c, make_series(&(i + 1).to_string(), &library)).await;
        let books = [1, 2, 3].map(|n| make_book(&n.to_string(), &series));
        add_books(c, &series, &books).await;
        for (book, status) in books.iter().zip(statuses) {
            if let Some(completed) = status {
                read(c, book, &user, *completed).await;
            }
        }
        created.push(series);
    }
    (created, user)
}

#[tokio::test]
async fn all_fields() {
    on_all_databases(async |c| {
        let (series, user) = setup_progress(c).await;
        let series = &series[3];
        update_series_metadata(c, series, |m| {
            m.title = "Títle".into();
            m.title_sort = "Title, The".into();
            m.status = SeriesStatus::Hiatus;
            m.summary = "summary".into();
            m.reading_direction = Some(ReadingDirection::LeftToRight);
            m.publisher = "P".into();
            m.age_rating = Some(12);
            m.language = "fr-FR".into();
            m.genres = tags(&["g2", "g1"]);
            m.tags = tags(&["st"]);
            m.sharing_labels = tags(&["kids"]);
            m.total_book_count = Some(4);
            m.links = vec![WebLink {
                label: "l".into(),
                url: "https://example.org".into(),
            }];
            m.alternate_titles = vec![AlternateTitle {
                label: "en".into(),
                title: "Alt".into(),
            }];
            m.title_sort_lock = true;
            m.genres_lock = true;
            m.alternate_titles_lock = true;
        })
        .await;
        let mut aggregation = dao::book_metadata_aggregation::find_by_id(c, &series.id).await.unwrap();
        aggregation.authors = vec![Author::new("Bob", "writer")];
        aggregation.notable_entities = vec![NotableEntity::new("team", "X")];
        aggregation.tags = tags(&["b", "a"]);
        aggregation.release_date = "1999-05-12".parse().ok();
        aggregation.summary = "s".into();
        aggregation.summary_number = "2.5".into();
        dao::book_metadata_aggregation::update(c, &aggregation).await.unwrap();

        let found = find_by_id_or_null(c, &series.id, &user.id).await.unwrap().unwrap();
        let mut json = serde_json::to_value(&found).unwrap();
        for object in ["metadata", "booksMetadata"] {
            for date in ["created", "lastModified"] {
                assert!(json[object].as_object_mut().unwrap().shift_remove(date).is_some());
            }
        }
        let expected = r#"{"status":"HIATUS","statusLock":false,"title":"Títle","titleLock":false,"titleSort":"Title, The","titleSortLock":true,"summary":"summary","summaryLock":false,"readingDirection":"LEFT_TO_RIGHT","readingDirectionLock":false,"publisher":"P","publisherLock":false,"ageRating":12,"ageRatingLock":false,"language":"fr-FR","languageLock":false,"genres":["g2","g1"],"genresLock":true,"tags":["st"],"tagsLock":false,"totalBookCount":4,"totalBookCountLock":false,"sharingLabels":["kids"],"sharingLabelsLock":false,"links":[{"label":"l","url":"https://example.org"}],"linksLock":false,"alternateTitles":[{"label":"en","title":"Alt"}],"alternateTitlesLock":true}"#;
        assert_eq!(json["metadata"].to_string(), expected);
        let expected = r#"{"authors":[{"name":"Bob","role":"writer"}],"notableEntities":[{"kind":"team","name":"X"}],"tags":["b","a"],"releaseDate":"1999-05-12","summary":"s","summaryNumber":"2.5"}"#;
        assert_eq!(json["booksMetadata"].to_string(), expected);
        assert_eq!(json["url"], "/library/4");
        assert_eq!(json["fileLastModified"], "2020-01-01T12:30:15Z");
        let counts = [found.books_count, found.books_read_count, found.books_in_progress_count, found.books_unread_count];
        assert_eq!((counts, found.deleted, found.oneshot), ([3, 1, 1, 1], false, false));

        let other = find_by_id_or_null(c, &series.id, "other").await.unwrap().unwrap();
        assert_eq!((other.books_read_count, other.books_unread_count), (0, 3));
        assert!(find_by_id_or_null(c, "x", &user.id).await.unwrap().is_none());
    })
    .await;
}

#[tokio::test]
async fn read_status() {
    on_all_databases(async |c| {
        let (_, user) = setup_progress(c).await;
        for (statuses, expected) in [
            (vec!["READ"], vec!["2"]),
            (vec!["UNREAD"], vec!["3"]),
            (vec!["IN_PROGRESS"], vec!["1", "4"]),
            (vec!["READ", "UNREAD"], vec!["2", "3"]),
            (vec!["READ", "IN_PROGRESS"], vec!["1", "2", "4"]),
            (vec!["UNREAD", "IN_PROGRESS"], vec!["1", "3", "4"]),
            (vec![], vec!["1", "2", "3", "4"]),
        ] {
            let any: Vec<_> = statuses
                .iter()
                .map(|s| format!(r#"{{"readStatus":{{"operator":"is","value":"{s}"}}}}"#))
                .collect();
            let search = SeriesSearch {
                condition: serde_json::from_str(&format!(r#"{{"anyOf":[{}]}}"#, any.join(","))).unwrap(),
                ..SeriesSearch::default()
            };
            let page = find_all(c, &search, &SearchContext::new(&user), &Pageable::paged(0, 20), None)
                .await
                .unwrap();
            assert_eq!(sorted(names(&page)), expected);
        }
    })
    .await;
}

#[tokio::test]
async fn sorts() {
    on_all_databases(async |c| {
        let library = create_library(c, "library").await;
        for name in ["Éb", "Ea", "Ec"] {
            create_series(c, make_series(name, &library)).await;
        }
        let (search, context) = (SeriesSearch::default(), SearchContext::anonymous());
        let pageable = Pageable::unpaged().sorted("metadata.titleSort", true);
        let page = find_all(c, &search, &context, &pageable, None).await.unwrap();
        assert_eq!(names(&page), ["Ea", "Éb", "Ec"]);
        for property in [
            "createdDate",
            "created",
            "lastModifiedDate",
            "lastModified",
            "booksMetadata.releaseDate",
            "readDate",
            "name",
            "booksCount",
            "random",
        ] {
            for ascending in [true, false] {
                let pageable = Pageable::paged(0, 2).sorted(property, ascending);
                let page = find_all(c, &search, &context, &pageable, None).await.unwrap();
                assert_eq!(
                    (page.content.len(), page.total, &page.pageable),
                    (2, 3, &pageable),
                    "{property}"
                );
            }
        }
        let pageable = Pageable::unpaged().sorted("collection.number", true);
        let page = find_all(c, &search, &context, &pageable, None).await.unwrap();
        assert!(page.pageable.sort.is_empty());
    })
    .await;
}

#[tokio::test]
async fn full_text_search() {
    on_all_databases(async |c| {
        let (series, user) = setup_progress(c).await;
        let context = SearchContext::new(&user);
        let found: Vec<String> = [2, 0, 1].map(|i: usize| series[i].id.clone()).into();
        let search = SeriesSearch::default();
        for (sort, ascending, expected) in [
            ("relevance", true, ["3", "1", "2"]),
            ("relevance", false, ["2", "1", "3"]),
            ("name", true, ["1", "2", "3"]),
        ] {
            let pageable = Pageable::unpaged().sorted(sort, ascending);
            let page = find_all(c, &search, &context, &pageable, Some(found.clone()))
                .await
                .unwrap();
            assert_eq!(names(&page), expected);
            let pageable = Pageable::paged(1, 2).sorted(sort, ascending);
            let page = find_all(c, &search, &context, &pageable, Some(found.clone()))
                .await
                .unwrap();
            assert_eq!((names(&page), page.total), (vec![expected[2]], 3));
        }
        let page = find_all(c, &search, &context, &Pageable::unpaged(), Some(vec![]))
            .await
            .unwrap();
        assert_eq!(page.total, 0);
        let counts = count_by_first_character(c, &search, &context, Some(found))
            .await
            .unwrap();
        assert_eq!(
            counts.iter().map(|g| g.group.as_str()).collect::<Vec<_>>(),
            ["1", "2", "3"]
        );
        assert!(
            count_by_first_character(c, &search, &context, Some(vec![]))
                .await
                .unwrap()
                .is_empty()
        );
    })
    .await;
}

#[tokio::test]
async fn recently_updated() {
    on_all_databases(async |c| {
        let (series, user) = setup_progress(c).await;
        // dates set by the database are only equal when the series was not updated
        for s in &series {
            let id = &s.id;
            c.execute_script(&format!(
                "update series set last_modified_date = created_date where id = '{id}'"
            ))
            .await
            .unwrap();
        }
        c.execute_script(&format!(
            "update series set last_modified_date = '2100-01-01 00:00:00' where id = '{}'",
            series[1].id
        ))
        .await
        .unwrap();
        let context = SearchContext::new(&user);
        let page = find_all_recently_updated(c, None, &context, &Pageable::paged(0, 5), None)
            .await
            .unwrap();
        assert_eq!((names(&page), page.total), (vec!["2"], 1));
    })
    .await;
}

#[tokio::test]
async fn regex_and_first_characters() {
    on_all_databases(async |c| {
        let library = create_library(c, "library").await;
        for name in ["éclair", "Zorro", "Eclipse", "abc", "_1", "Abd"] {
            create_series(c, make_series(name, &library)).await;
        }
        let context = SearchContext::anonymous();
        for (regex, field, expected) in [
            ("^E", SearchField::Title, vec!["Eclipse"]),
            ("^z", SearchField::TitleSort, vec!["Zorro"]),
            ("^ab[cd]$", SearchField::Title, vec!["Abd", "abc"]),
            ("' or 1=1", SearchField::Title, vec![]),
        ] {
            let search = SeriesSearch {
                regex_search: Some((regex.into(), field)),
                ..SeriesSearch::default()
            };
            let page = find_all(c, &search, &context, &Pageable::paged(0, 9), None)
                .await
                .unwrap();
            assert_eq!(
                (sorted(names(&page)), page.total),
                (expected.clone(), expected.len() as u64)
            );
            let groups = count_by_first_character(c, &search, &context, None).await.unwrap();
            assert_eq!(groups.iter().map(|g| g.count).sum::<i64>(), expected.len() as i64);
        }
        let groups = count_by_first_character(c, &SeriesSearch::default(), &context, None)
            .await
            .unwrap();
        let groups: Vec<_> = groups.iter().map(|g| (g.group.as_str(), g.count)).collect();
        let accented = ("é", 1);
        assert_eq!(
            sorted(groups.clone()),
            [("_", 1), ("a", 2), ("e", 1), ("z", 1), accented]
        );
        assert_eq!(groups[0].0, "_");
        assert!(
            count_by_first_character(c, &SeriesSearch::default(), &SearchContext::empty(), None)
                .await
                .is_err()
        );
    })
    .await;
}
