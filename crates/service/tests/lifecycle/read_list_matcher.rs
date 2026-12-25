//! Ports `ReadListMatcherTest.kt`.
use super::*;
use komga_service::read_list_lifecycle::{add_read_list, match_comic_rack_list};
use komga_service::read_list_matcher::match_read_list_request;

fn request(name: &str, books: &[(&str, &str)]) -> ReadListRequest {
    let to_book = |(series, number): &(&str, &str)| ReadListRequestBook {
        series: [series.to_string()].into(),
        number: number.to_string(),
    };
    ReadListRequest {
        name: name.to_owned(),
        books: books.iter().map(to_book).collect(),
    }
}

/// Id of the series and ids of its books, for each match of each request.
type Ids = Vec<Vec<(String, Vec<String>)>>;

fn ids(result: &ReadListRequestMatch) -> Ids {
    let mut all = vec![];
    for request in &result.requests {
        let matches = request.matches.iter().map(|(series, books)| {
            let books = books.iter().map(|b| b.id.clone());
            (series.id.clone(), sorted(books))
        });
        all.push(matches.collect());
    }
    all
}

fn one(series: &Series, books: &[&Book]) -> Vec<(String, Vec<String>)> {
    vec![(series.id.clone(), sorted(books.iter().map(|b| b.id.clone())))]
}

async fn set_number(s: &Services, book: &Book, number: &str) {
    edit(s, async |c| {
        let mut metadata = dao::book_metadata::find_by_id(c, &book.id).await?;
        metadata.number = number.to_owned();
        dao::book_metadata::update(c, &metadata).await
    })
    .await;
}

#[tokio::test]
async fn given_request_with_existing_series_and_books_then_all_requests_are_matched_with_a_single_result() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let (series1, books1) = add_series(&s, &library, "batman", &["book1", "book5"]).await;
        edit(&s, async |c| {
            let mut metadata = dao::series_metadata::find_by_id(c, &series1.id).await?;
            metadata.title = "Batman: White Knight".to_owned();
            dao::series_metadata::update(c, &metadata).await
        })
        .await;
        let (series2, books2) = add_series(&s, &library, "joker", &["book1", "book2"]).await;
        set_number(&s, &books2[0], "0025").await;
        let expected = [
            one(&series1, &[&books1[0]]),
            one(&series2, &[&books2[1]]),
            one(&series1, &[&books1[1]]),
            one(&series2, &[&books2[0]]),
        ];

        let new = request(
            "readlist request",
            &[
                ("Batman: White Knight", "1"),
                ("joker", "02"),
                ("Batman: White Knight", "2"),
                ("joker", "25"),
            ],
        );
        let result = match_read_list_request(&s, new.clone()).await.unwrap();
        assert_eq!((&result.name, result.name_error_code.as_str()), (&new.name, ""));
        let requests: Vec<_> = result.requests.iter().map(|r| r.request.clone()).collect();
        assert_eq!(requests, new.books);
        assert_eq!(ids(&result), expected);

        // the name is already used, with another case
        add_read_list(&s, &ReadList::new("my ReadList")).await.unwrap();
        let existing = request(
            "my readlist",
            &[
                ("batman: white knight", "1"),
                ("joker", "2"),
                ("BATMAN: WHITE KNIGHT", "2"),
                ("joker", "25"),
            ],
        );
        let result = match_read_list_request(&s, existing).await.unwrap();
        assert_eq!(result.name, "my readlist");
        assert_eq!(result.name_error_code, "ERR_1009");
        assert_eq!(ids(&result), expected);
    })
    .await;
}

#[tokio::test]
async fn given_request_and_some_matching_series_or_books_then_returns_all_matches() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let (series1, books1) = add_series(&s, &library, "batman", &["book1", "book5"]).await;
        set_number(&s, &books1[0], "2").await;
        let (series2, books2) = add_series(&s, &library, "joker", &["book1", "book2"]).await;
        let other = make_series("joker", &library);
        komga_service::series_lifecycle::create_series(&s, &other)
            .await
            .unwrap();

        let books = [("tokyo ghost", "1"), ("batman", "3"), ("joker", "2"), ("batman", "2")];
        let result = match_read_list_request(&s, request("readlist", &books)).await.unwrap();
        assert_eq!(result.name_error_code, "");
        let expected = [
            vec![],
            vec![],
            one(&series2, &[&books2[1]]),
            one(&series1, &[&books1[0], &books1[1]]),
        ];
        assert_eq!(ids(&result), expected);
    })
    .await;
}

#[tokio::test]
async fn comic_rack_lists_are_matched() {
    on_all_databases(async |s, dir| {
        let library = insert_library(&s, &dir.join("library")).await;
        let (series, books) = add_series(&s, &library, "batman", &["book1"]).await;
        let cbl = r#"<ReadingList><Name>mine</Name><Books><Book Series="Batman" Number="1"/></Books></ReadingList>"#;
        let result = match_comic_rack_list(&s, cbl.into()).await.unwrap();
        assert_eq!(
            (result.name.as_str(), ids(&result)),
            ("mine", vec![one(&series, &[&books[0]])])
        );
        assert_eq!(
            match_comic_rack_list(&s, b"x".into()).await.unwrap_err().code(),
            "ERR_1015"
        );
    })
    .await;
}
