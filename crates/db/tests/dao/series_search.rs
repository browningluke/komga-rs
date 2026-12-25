//! Ports `SeriesSearchTest.kt`.
use super::*;
use komga_core::page::Pageable;
use komga_core::search::{SearchContext, SeriesCondition, SeriesSearch};

/// Creates series named from 1, the odd ones in the first library.
async fn setup_search(c: &mut Conn, count: usize) -> ([Library; 2], Vec<Series>, [KomgaUser; 2]) {
    let libraries = [create_library(c, "1").await, create_library(c, "2").await];
    let mut series = vec![];
    for i in 0..count {
        let s = make_series(&(i + 1).to_string(), &libraries[i % 2]);
        series.push(create_series(c, s).await);
    }
    let users = [
        create_user(c, KomgaUser::new("user1@example.org", "p")).await,
        create_user(c, KomgaUser::new("user2@example.org", "p")).await,
    ];
    (libraries, series, users)
}

/// Checks the names of the series which match, with both DAOs.
async fn check(c: &mut Conn, user: &KomgaUser, condition: &str, expected: &[&str]) {
    let context = SearchContext::new(user);
    let search: SeriesCondition = serde_json::from_str(condition).unwrap();
    for pageable in [Pageable::unpaged(), Pageable::paged(0, 20)] {
        let found = dao::series::find_all_by_condition(c, Some(&search), &context, &pageable)
            .await
            .unwrap();
        assert_eq!(found.total, expected.len() as u64, "{condition}");
        assert_eq!(
            sorted(found.content.into_iter().map(|s| s.name)),
            expected,
            "{condition}"
        );
        let search = SeriesSearch {
            condition: Some(search.clone()),
            ..SeriesSearch::default()
        };
        let found = dao::series_dto::find_all(c, &search, &context, &pageable, None)
            .await
            .unwrap();
        assert_eq!(found.total, expected.len() as u64, "{condition}");
        assert_eq!(
            sorted(found.content.into_iter().map(|s| s.name)),
            expected,
            "{condition}"
        );
    }
}

fn condition(name: &str, operator: &str, value: &str) -> String {
    format!(r#"{{"{name}":{{"operator":"{operator}","value":{value}}}}}"#)
}

fn without_value(name: &str, operator: &str) -> String {
    format!(r#"{{"{name}":{{"operator":"{operator}"}}}}"#)
}

fn all_of(conditions: &[String]) -> String {
    format!(r#"{{"allOf":[{}]}}"#, conditions.join(","))
}

fn any_of(conditions: &[String]) -> String {
    format!(r#"{{"anyOf":[{}]}}"#, conditions.join(","))
}

#[tokio::test]
async fn library_and_empty_conditions() {
    on_all_databases(async |c| {
        let ([library, _], _, [user, _]) = setup_search(c, 2).await;
        let id = format!("{:?}", library.id);
        check(c, &user, &condition("libraryId", "is", &id), &["1"]).await;
        check(c, &user, &condition("libraryId", "isNot", &id), &["2"]).await;
        check(c, &user, r#"{"allOf":[]}"#, &["1", "2"]).await;
        check(c, &user, r#"{"anyOf":[]}"#, &["1", "2"]).await;
        let restricted = KomgaUser {
            shared_all_libraries: false,
            shared_libraries_ids: [library.id.clone()].into(),
            ..user.clone()
        };
        check(c, &restricted, r#"{"allOf":[]}"#, &["1"]).await;
        let restricted = KomgaUser {
            restrictions: ContentRestrictions::new(None, ["kids"], ["adult"]),
            ..user
        };
        check(c, &restricted, r#"{"allOf":[]}"#, &[]).await;
    })
    .await;
}

#[tokio::test]
async fn collection() {
    on_all_databases(async |c| {
        let (_, series, [user, _]) = setup_search(c, 3).await;
        let collection = |name: &str, order: &[usize]| SeriesCollection {
            ordered: true,
            series_ids: order.iter().map(|i| series[*i].id.clone()).collect(),
            ..SeriesCollection::new(name)
        };
        let single = collection("single", &[0]);
        let col1 = collection("col1", &[0, 1, 2]);
        let col2 = collection("col2", &[2, 1, 0]);
        for collection in [&single, &col1, &col2] {
            dao::series_collection::insert(c, collection).await.unwrap();
        }
        let id = |c: &SeriesCollection| format!("{:?}", c.id);
        let is = |c: &SeriesCollection| condition("collectionId", "is", &id(c));
        check(c, &user, &is(&single), &["1"]).await;
        check(c, &user, &condition("collectionId", "isNot", &id(&single)), &["2", "3"]).await;
        check(c, &user, &any_of(&[is(&col1), is(&col2)]), &["1", "2", "3"]).await;

        for (collection, expected) in [(&col1, ["1", "2", "3"]), (&col2, ["3", "2", "1"])] {
            let search = SeriesSearch {
                condition: serde_json::from_str(&is(collection)).unwrap(),
                ..SeriesSearch::default()
            };
            let pageable = Pageable::unpaged().sorted("collection.number", true);
            let found = dao::series_dto::find_all(c, &search, &SearchContext::new(&user), &pageable, None)
                .await
                .unwrap();
            let names: Vec<_> = found.content.into_iter().map(|s| s.name).collect();
            assert_eq!(names, expected);
        }
    })
    .await;
}

#[tokio::test]
async fn deleted_and_one_shot() {
    on_all_databases(async |c| {
        let (_, series, [user, _]) = setup_search(c, 2).await;
        let changed = Series {
            deleted_date: Some(now()),
            oneshot: true,
            ..series[0].clone()
        };
        dao::series::update(c, &changed, false).await.unwrap();
        for name in ["deleted", "oneShot"] {
            check(c, &user, &without_value(name, "isTrue"), &["1"]).await;
            check(c, &user, &without_value(name, "isFalse"), &["2"]).await;
        }
    })
    .await;
}

#[tokio::test]
async fn complete() {
    on_all_databases(async |c| {
        let (_, series, [user, _]) = setup_search(c, 3).await;
        for (s, total) in series.iter().zip([Some(1), Some(2), None]) {
            add_book(c, s, &s.name).await;
            update_series_metadata(c, s, |m| m.total_book_count = total).await;
        }
        check(c, &user, &without_value("complete", "isTrue"), &["1"]).await;
        check(c, &user, &without_value("complete", "isFalse"), &["2"]).await;
    })
    .await;
}

#[tokio::test]
async fn release_date() {
    on_all_databases(async |c| {
        let (_, series, [user, _]) = setup_search(c, 2).await;
        let book = add_book(c, &series[0], "1").await;
        update_book_metadata(c, &book, |m| m.release_date = Some(days_ago(5))).await;
        aggregate_metadata(c, &book).await;
        for (operator, expected) in [
            (
                format!(r#""after","dateTime":"{}T00:00:00+02:00""#, days_ago(10)),
                vec!["1"],
            ),
            (format!(r#""before","dateTime":"{}T00:00:00Z""#, days_ago(0)), vec!["1"]),
            (r#""isInTheLast","duration":"P10D""#.into(), vec!["1"]),
            (r#""isNotInTheLast","duration":"P10D""#.into(), vec![]),
            (r#""isNotInTheLast","duration":"P1D""#.into(), vec!["1"]),
            (r#""isNull""#.into(), vec!["2"]),
            (r#""isNotNull""#.into(), vec!["1"]),
        ] {
            let search = format!(r#"{{"releaseDate":{{"operator":{operator}}}}}"#);
            check(c, &user, &search, &expected).await;
        }
    })
    .await;
}

/// Checks a condition on series which have these values: 1 has a and b, 2 has a, 3 has c, 4 has nothing.
async fn check_values(c: &mut Conn, user: &KomgaUser, name: &str, [a, b, other]: [&str; 3]) {
    let is = |operator, value: &str| condition(name, operator, &format!("{value:?}"));
    check(c, user, &is("is", a), &["1", "2"]).await;
    check(c, user, &all_of(&[is("is", a), is("is", b)]), &["1"]).await;
    let any = any_of(&[is("is", b), is("is", "notexist"), is("is", other)]);
    check(c, user, &any, &["1", "3"]).await;
    check(c, user, &all_of(&[is("is", a), is("isNot", b)]), &["2"]).await;
    check(c, user, &is("isNot", a), &["3", "4"]).await;
    check(c, user, &without_value(name, "isNull"), &["4"]).await;
    check(c, user, &without_value(name, "isNotNull"), &["1", "2", "3"]).await;
}

#[tokio::test]
async fn tag() {
    on_all_databases(async |c| {
        let (_, series, [user, _]) = setup_search(c, 4).await;
        // tags of the series, or of its books
        for i in [0, 1] {
            update_series_metadata(c, &series[i], |m| m.tags = tags(&["fiction"])).await;
        }
        for (i, tag) in [(0, "horror"), (2, "fantasy")] {
            let book = add_book(c, &series[i], "1").await;
            update_book_metadata(c, &book, |m| m.tags = tags(&[tag])).await;
            aggregate_metadata(c, &book).await;
        }
        check_values(c, &user, "tag", ["FîCTION", "hórror", "fantasy"]).await;
    })
    .await;
}

#[tokio::test]
async fn sharing_label_and_genre() {
    on_all_databases(async |c| {
        let (_, series, [user, _]) = setup_search(c, 4).await;
        for (s, values) in series.iter().zip([vec!["kids", "teens"], vec!["kÎds"], vec!["adult"]]) {
            update_series_metadata(c, s, |m| {
                m.sharing_labels = tags(&values);
                m.genres = tags(&values);
            })
            .await;
        }
        for name in ["sharingLabel", "genre"] {
            check_values(c, &user, name, ["kids", "teens", "adult"]).await;
        }
    })
    .await;
}

#[tokio::test]
async fn publisher_language_and_status() {
    on_all_databases(async |c| {
        let (_, series, [user, _]) = setup_search(c, 3).await;
        for (s, publisher, language, status) in [
            (&series[0], "marvelous", "en", SeriesStatus::Ended),
            (&series[1], "infinity", "fr", SeriesStatus::Ongoing),
        ] {
            update_series_metadata(c, s, |m| {
                m.publisher = publisher.into();
                m.language = language.into();
                m.status = status;
            })
            .await;
        }
        for (name, value) in [
            ("publisher", r#""mÂrvelOUS""#),
            ("language", r#""EN""#),
            ("seriesStatus", r#""ENDED""#),
        ] {
            check(c, &user, &condition(name, "is", value), &["1"]).await;
            check(c, &user, &condition(name, "isNot", value), &["2", "3"]).await;
        }
        let status = |value| condition("seriesStatus", "is", value);
        let both = [status(r#""ENDED""#), status(r#""HIATUS""#)];
        check(c, &user, &all_of(&both), &[]).await;
        check(c, &user, &any_of(&both), &["1"]).await;
    })
    .await;
}

#[tokio::test]
async fn read_status() {
    on_all_databases(async |c| {
        let (_, series, users) = setup_search(c, 3).await;
        let books = [make_book("1", &series[0]), make_book("2", &series[0])];
        add_books(c, &series[0], &books).await;
        read(c, &books[0], &users[0], true).await;
        let book = add_book(c, &series[1], "1").await;
        read(c, &book, &users[0], true).await;
        let status = |operator, value: &str| condition("readStatus", operator, &format!("{value:?}"));
        for (operator, value, expected) in [
            ("is", "IN_PROGRESS", vec!["1"]),
            ("is", "UNREAD", vec!["3"]),
            ("is", "READ", vec!["2"]),
            ("isNot", "IN_PROGRESS", vec!["2", "3"]),
            ("isNot", "UNREAD", vec!["1", "2"]),
            ("isNot", "READ", vec!["1", "3"]),
        ] {
            check(c, &users[0], &status(operator, value), &expected).await;
        }
        check(c, &users[1], &status("is", "READ"), &[]).await;
        check(c, &users[1], &status("is", "UNREAD"), &["1", "2", "3"]).await;

        // without a user
        let search = SeriesSearch {
            condition: serde_json::from_str(&status("is", "READ")).unwrap(),
            ..SeriesSearch::default()
        };
        let (context, all) = (SearchContext::empty(), Pageable::unpaged());
        let found = dao::series::find_all_by_condition(c, search.condition.as_ref(), &context, &all)
            .await
            .unwrap();
        assert!(found.content.is_empty());
        assert!(
            dao::series_dto::find_all(c, &search, &context, &all, None)
                .await
                .is_err()
        );
    })
    .await;
}

#[tokio::test]
async fn author_and_notable_entity() {
    on_all_databases(async |c| {
        let (_, series, [user, _]) = setup_search(c, 4).await;
        for (s, values) in series.iter().zip([
            vec![("john", "writer"), ("jim", "cover")],
            vec![("john", "artist"), ("amanda", "artist")],
            vec![("jack", "writer")],
        ]) {
            let book = add_book(c, s, &s.name).await;
            update_book_metadata(c, &book, |m| {
                m.authors = values.iter().map(|(name, role)| Author::new(name, role)).collect();
                m.notable_entities = values.iter().map(|(n, k)| NotableEntity::new(k, n)).collect();
            })
            .await;
            aggregate_metadata(c, &book).await;
        }
        for (name, role) in [("author", "role"), ("notableEntity", "kind")] {
            for (operator, value, expected) in [
                ("is", r#""name":"john""#, vec!["1", "2"]),
                ("is", r#""name":"john","ROLE":"writer""#, vec!["1"]),
                ("is", r#""ROLE":"writer""#, vec!["1", "3"]),
                ("isNot", r#""name":"john","ROLE":"writer""#, vec!["2", "3", "4"]),
                ("isNot", r#""name":"jOhn""#, vec!["3", "4"]),
                ("isNot", r#""ROLE":"writer""#, vec!["2", "4"]),
                ("is", "", vec!["1", "2", "3"]),
            ] {
                let value = format!("{{{}}}", value.replace("ROLE", role));
                check(c, &user, &condition(name, operator, &value), &expected).await;
            }
        }
    })
    .await;
}

#[tokio::test]
async fn age_rating() {
    on_all_databases(async |c| {
        let (_, series, [user, _]) = setup_search(c, 3).await;
        for (s, age) in series.iter().zip([Some(1), Some(10), None]) {
            update_series_metadata(c, s, |m| m.age_rating = age).await;
        }
        let age = |operator, value| condition("ageRating", operator, value);
        for (operator, value, expected) in [
            ("is", "10", vec!["2"]),
            ("isNot", "10", vec!["1", "3"]),
            ("greaterThan", "0", vec!["1", "2"]),
            ("greaterThan", "5", vec!["2"]),
            ("greaterThan", "10", vec!["2"]),
            ("lessThan", "11", vec!["1", "2"]),
            ("lessThan", "1", vec!["1"]),
        ] {
            check(c, &user, &age(operator, value), &expected).await;
        }
        check(c, &user, &without_value("ageRating", "isNull"), &["3"]).await;
        check(c, &user, &without_value("ageRating", "isNotNull"), &["1", "2"]).await;
        let both = [age("is", "10"), age("is", "1")];
        check(c, &user, &any_of(&both), &["1", "2"]).await;
        check(c, &user, &all_of(&both), &[]).await;
    })
    .await;
}

#[tokio::test]
async fn titles() {
    on_all_databases(async |c| {
        let (_, series, [user, _]) = setup_search(c, 2).await;
        for (s, title) in series.iter().zip(["Series 1", "Series two"]) {
            update_series_metadata(c, s, |m| {
                m.title = title.into();
                m.title_sort = title.into();
            })
            .await;
        }
        for name in ["title", "titleSort"] {
            for (operator, value, expected) in [
                ("is", "séRIES 1", vec!["1"]),
                ("isNot", "séRIES 1", vec!["2"]),
                ("contains", "séRIES", vec!["1", "2"]),
                ("doesNotContain", "TWÔ", vec!["1"]),
                ("beginsWith", "séRIES", vec!["1", "2"]),
                ("doesNotBeginWith", "séRIES", vec![]),
                ("endsWith", "TWÔ", vec!["2"]),
                ("doesNotEndWith", "TWÔ", vec!["1"]),
            ] {
                let search = condition(name, operator, &format!("{value:?}"));
                check(c, &user, &search, &expected).await;
            }
        }
    })
    .await;
}
