use super::*;
use dao::{book_metadata, book_metadata_aggregation, series_metadata};

fn links() -> Vec<WebLink> {
    vec![WebLink {
        label: "Comicvine".into(),
        url: "https://comicvine.gamespot.com/doctor-strange/4050-2676/".into(),
    }]
}

fn set(values: &[&str]) -> indexmap::IndexSet<String> {
    values.iter().map(|v| v.to_string()).collect()
}

#[tokio::test]
async fn book() {
    on_all_databases(async |c| {
        let (_, _, [full, minimum]) = setup_books::<2>(c).await;
        let same_dates = |m: &BookMetadata, from: &BookMetadata| BookMetadata {
            created_date: from.created_date,
            last_modified_date: from.last_modified_date,
            ..m.clone()
        };
        let metadata = BookMetadata {
            book_id: full.id.clone(),
            summary: "Summary".into(),
            release_date: Some("2020-02-29".parse().unwrap()),
            authors: vec![Author::new("author", "role"), Author::new("another", "role")],
            notable_entities: vec![
                NotableEntity::new("power", "elasticity"),
                NotableEntity::new("team", "mutants"),
            ],
            tags: set(&["tag", "another"]),
            isbn: "987654321".into(),
            links: links(),
            title_lock: true,
            number_lock: true,
            release_date_lock: true,
            notable_entities_lock: true,
            isbn_lock: true,
            ..BookMetadata::new("Book", "1", 1.5)
        };
        let small = BookMetadata {
            book_id: minimum.id.clone(),
            ..BookMetadata::new("Book", "1", 1.0)
        };
        book_metadata::insert_all(c, &[metadata.clone(), small.clone()])
            .await
            .unwrap();
        assert_eq!(book_metadata::count(c).await.unwrap(), 2);
        let created = book_metadata::find_by_id(c, &full.id).await.unwrap();
        assert_close(created.created_date, now());
        assert_eq!(created, same_dates(&metadata, &created));
        let found = book_metadata::find_by_id(c, &minimum.id).await.unwrap();
        assert_eq!(found, same_dates(&small, &found));
        let both = [full.id.clone(), minimum.id.clone()];
        assert_eq!(book_metadata::find_all_by_ids(c, &both).await.unwrap().len(), 2);

        let updated = BookMetadata {
            title: "BookUpdated".into(),
            summary: "SummaryUpdated".into(),
            number: "2".into(),
            number_sort: 2.0,
            release_date: None,
            authors: vec![Author::new("author2", "role2")],
            notable_entities: vec![NotableEntity::new("team", "mutants")],
            tags: set(&["another"]),
            isbn: "123".into(),
            links: vec![],
            title_lock: false,
            summary_lock: true,
            number_lock: false,
            number_sort_lock: true,
            release_date_lock: false,
            authors_lock: true,
            notable_entities_lock: false,
            tags_lock: true,
            isbn_lock: false,
            links_lock: true,
            ..created.clone()
        };
        book_metadata::update_all(c, std::slice::from_ref(&updated))
            .await
            .unwrap();
        let modified = book_metadata::find_by_id(c, &full.id).await.unwrap();
        assert_close(modified.last_modified_date, now());
        assert_ne!(modified.last_modified_date, created.last_modified_date);
        assert_eq!(modified, same_dates(&updated, &modified));

        assert!(book_metadata::find_by_id_or_null(c, "128742").await.unwrap().is_none());
        assert!(book_metadata::find_by_id(c, "128742").await.is_err());
        book_metadata::delete(c, &full.id).await.unwrap();
        assert_eq!(book_metadata::count(c).await.unwrap(), 1);
        book_metadata::delete_by_book_ids(c, &both).await.unwrap();
        assert_eq!(book_metadata::count(c).await.unwrap(), 0);
    })
    .await;
}

#[tokio::test]
async fn series() {
    on_all_databases(async |c| {
        let (library, full) = setup(c).await;
        let minimum = make_series("minimum", &library);
        dao::series::insert(c, &minimum).await.unwrap();
        let same_dates = |m: &SeriesMetadata, from: &SeriesMetadata| SeriesMetadata {
            created_date: from.created_date,
            last_modified_date: from.last_modified_date,
            ..m.clone()
        };
        let metadata = SeriesMetadata {
            series_id: full.id.clone(),
            status: SeriesStatus::Ended,
            title_sort: "Series, The".into(),
            summary: "Summary".into(),
            reading_direction: Some(ReadingDirection::LeftToRight),
            publisher: "publisher".into(),
            age_rating: Some(18),
            language: "en".into(),
            genres: set(&["action", "adventure"]),
            tags: set(&["tag", "another"]),
            total_book_count: Some(5),
            sharing_labels: set(&["kids"]),
            links: links(),
            alternate_titles: vec![AlternateTitle {
                label: "fr".into(),
                title: "La Series".into(),
            }],
            title_lock: true,
            summary_lock: true,
            publisher_lock: true,
            language_lock: true,
            tags_lock: true,
            sharing_labels_lock: true,
            alternate_titles_lock: true,
            ..SeriesMetadata::new("Series")
        };
        let small = SeriesMetadata {
            series_id: minimum.id.clone(),
            ..SeriesMetadata::new("Series")
        };
        for m in [&metadata, &small] {
            series_metadata::insert(c, m).await.unwrap();
            let created = series_metadata::find_by_id(c, &m.series_id).await.unwrap();
            assert_close(created.created_date, now());
            assert_eq!(created, same_dates(m, &created));
        }

        let updated = SeriesMetadata {
            series_id: full.id.clone(),
            status: SeriesStatus::Hiatus,
            title_sort: "Changed, The".into(),
            summary: "SummaryUpdated".into(),
            reading_direction: Some(ReadingDirection::RightToLeft),
            publisher: "publisher2".into(),
            age_rating: Some(15),
            language: "jp".into(),
            genres: set(&["adventure"]),
            tags: set(&["another"]),
            total_book_count: Some(8),
            sharing_labels: set(&["adult"]),
            status_lock: true,
            title_sort_lock: true,
            reading_direction_lock: true,
            age_rating_lock: true,
            genres_lock: true,
            total_book_count_lock: true,
            links_lock: true,
            ..SeriesMetadata::new("Changed")
        };
        series_metadata::update(c, &updated).await.unwrap();
        let modified = series_metadata::find_by_id(c, &full.id).await.unwrap();
        assert_close(modified.last_modified_date, now());
        assert_ne!(modified.last_modified_date, modified.created_date);
        assert_eq!(modified, same_dates(&updated, &modified));

        assert!(
            series_metadata::find_by_id_or_null(c, "128742")
                .await
                .unwrap()
                .is_none()
        );
        assert!(series_metadata::find_by_id(c, "128742").await.is_err());
        series_metadata::delete(c, &full.id).await.unwrap();
        assert_eq!(series_metadata::count(c).await.unwrap(), 1);
        series_metadata::delete_by_series_ids(c, &[minimum.id]).await.unwrap();
        assert_eq!(series_metadata::count(c).await.unwrap(), 0);
    })
    .await;
}

#[tokio::test]
async fn aggregation() {
    on_all_databases(async |c| {
        let (library, full) = setup(c).await;
        let minimum = make_series("minimum", &library);
        dao::series::insert(c, &minimum).await.unwrap();
        let aggregation = |series: &Series| BookMetadataAggregation {
            series_id: series.id.clone(),
            authors: vec![],
            notable_entities: vec![],
            tags: set(&[]),
            release_date: None,
            summary: String::new(),
            summary_number: String::new(),
            created_date: now(),
            last_modified_date: now(),
        };
        let same_dates = |m: &BookMetadataAggregation, from: &BookMetadataAggregation| BookMetadataAggregation {
            created_date: from.created_date,
            last_modified_date: from.last_modified_date,
            ..m.clone()
        };
        let metadata = BookMetadataAggregation {
            authors: vec![Author::new("author", "role")],
            notable_entities: vec![
                NotableEntity::new("power", "elasticity"),
                NotableEntity::new("team", "mutants"),
            ],
            tags: set(&["tag1", "tag2"]),
            release_date: Some("2020-02-29".parse().unwrap()),
            summary: "Summary".into(),
            summary_number: "1".into(),
            ..aggregation(&full)
        };
        for m in [&metadata, &aggregation(&minimum)] {
            book_metadata_aggregation::insert(c, m).await.unwrap();
            let created = book_metadata_aggregation::find_by_id(c, &m.series_id).await.unwrap();
            assert_close(created.created_date, now());
            assert_eq!(created, same_dates(m, &created));
        }
        let updated = BookMetadataAggregation {
            authors: vec![Author::new("authorUpdated", "role"), Author::new("author2", "role2")],
            notable_entities: vec![NotableEntity::new("power", "updated")],
            tags: set(&["tag1", "tag2updated"]),
            release_date: Some("2021-02-28".parse().unwrap()),
            summary: "SummaryUpdated".into(),
            summary_number: "2".into(),
            ..aggregation(&full)
        };
        book_metadata_aggregation::update(c, &updated).await.unwrap();
        let modified = book_metadata_aggregation::find_by_id(c, &full.id).await.unwrap();
        assert_ne!(modified.last_modified_date, modified.created_date);
        assert_eq!(modified, same_dates(&updated, &modified));

        assert!(
            book_metadata_aggregation::find_by_id_or_null(c, "128742")
                .await
                .unwrap()
                .is_none()
        );
        assert!(book_metadata_aggregation::find_by_id(c, "128742").await.is_err());
        book_metadata_aggregation::delete(c, &full.id).await.unwrap();
        assert_eq!(book_metadata_aggregation::count(c).await.unwrap(), 1);
        book_metadata_aggregation::delete_by_series_ids(c, &[minimum.id])
            .await
            .unwrap();
        assert_eq!(book_metadata_aggregation::count(c).await.unwrap(), 0);
    })
    .await;
}
