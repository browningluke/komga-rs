use super::*;
use komga_core::dto::SeriesDto;
use komga_core::model::*;
use komga_core::page::Pageable;
use komga_core::search::{SearchContext, SeriesSearch};
use komga_db::Conn;
use komga_db::dao::thumbnail::ThumbnailOwner;
use komga_db::dao::{self, series_dto};
use komga_server::api::content_restriction_checker::*;
use komga_server::web::error::ApiError;

/// A series for adults with one book, and a poster for each.
async fn insert(c: &mut Conn) -> (Series, Book, [Thumbnail; 2]) {
    let library = Library::new("library", "file:/library/");
    dao::library::insert(c, &library).await.unwrap();
    let date = "2020-01-31T10:00:00".parse().unwrap();
    let mut series = Series::new("series", "file:/library/series/", date);
    series.library_id = library.id.clone();
    dao::series::insert(c, &series).await.unwrap();
    let metadata = SeriesMetadata {
        series_id: series.id.clone(),
        age_rating: Some(18),
        sharing_labels: ["adult".to_string()].into(),
        ..SeriesMetadata::new("series")
    };
    dao::series_metadata::insert(c, &metadata).await.unwrap();
    let aggregation = BookMetadataAggregation {
        series_id: series.id.clone(),
        authors: vec![],
        notable_entities: vec![],
        tags: Default::default(),
        release_date: None,
        summary: String::new(),
        summary_number: String::new(),
        created_date: date,
        last_modified_date: date,
    };
    dao::book_metadata_aggregation::insert(c, &aggregation).await.unwrap();
    let mut book = Book::new("book", "file:/library/series/1.cbz", date);
    (book.library_id, book.series_id) = (library.id, series.id.clone());
    dao::book::insert(c, &book).await.unwrap();
    let dimension = Dimension { width: 1, height: 1 };
    let poster = |owner: &str| Thumbnail::new(owner, ThumbnailType::Generated, "image/jpeg", dimension);
    let posters = [poster(&book.id), poster(&series.id)];
    let owners = [ThumbnailOwner::Book, ThumbnailOwner::Series];
    for (owner, poster) in owners.into_iter().zip(&posters) {
        dao::thumbnail::insert(c, owner, poster).await.unwrap();
    }
    (series, book, posters)
}

fn status(result: Result<(), ApiError>) -> u16 {
    result.map_or_else(|e| e.status().as_u16(), |()| 200)
}

#[tokio::test]
async fn restrictions_of_users() {
    let server = Server::new(&[]).await;
    let mut c = server.state.db.begin().await.unwrap();
    let c = &mut c;
    let (series, book, [book_poster, series_poster]) = insert(c).await;
    let libraries = |ids: &[&str]| KomgaUser {
        shared_all_libraries: false,
        shared_libraries_ids: ids.iter().map(|id| id.to_string()).collect(),
        ..user(&[])
    };
    let restricted = |age: i32| KomgaUser {
        restrictions: ContentRestrictions::new(
            Some(AgeRestriction {
                age,
                restriction: AllowExclude::Exclude,
            }),
            [""; 0],
            [""; 0],
        ),
        ..user(&[])
    };
    // for what exists, and what doesn't
    for (user, expected, missing) in [
        (user(&[]), 200, 200),
        (user(&[UserRole::Admin]), 200, 200),
        (libraries(&[&series.library_id]), 200, 404),
        (libraries(&["other"]), 403, 404),
        (restricted(21), 200, 404),
        (restricted(16), 403, 404),
    ] {
        let user = &user;
        for (id, expected) in [(&book.id, expected), (&"nope".to_string(), missing)] {
            assert_eq!(status(check_content_restriction_book(c, user, id).await), expected);
        }
        for (id, expected) in [(&book_poster.id, expected), (&"nope".to_string(), missing)] {
            assert_eq!(
                status(check_content_restriction_book_thumbnail(c, user, id).await),
                expected
            );
        }
        for (id, expected) in [(&series_poster.id, expected), (&"nope".to_string(), missing)] {
            assert_eq!(
                status(check_content_restriction_series_thumbnail(c, user, id).await),
                expected
            );
        }
        // the original fails when there is no metadata
        let missing_series = if user.restrictions.is_restricted() {
            500
        } else {
            missing
        };
        for (id, expected) in [(&series.id, expected), (&"nope".to_string(), missing_series)] {
            assert_eq!(status(check_content_restriction_series(c, user, id).await), expected);
        }
        let of_book = check_content_restriction_of_book(c, user, &book.library_id, &book.series_id).await;
        assert_eq!(status(of_book), expected);
        assert_eq!(
            status(check_content_restriction_series_dto(user, &series_dto(c).await)),
            expected
        );
    }
}

async fn series_dto(c: &mut Conn) -> SeriesDto {
    let (search, context) = (SeriesSearch::default(), SearchContext::anonymous());
    let page = series_dto::find_all(c, &search, &context, &Pageable::unpaged(), None).await;
    page.unwrap().content.remove(0)
}
