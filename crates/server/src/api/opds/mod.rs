//! Ports the package `interfaces.api.opds`.
pub mod opds_common;
pub mod opds_generator;
pub mod v1;
pub mod v2;

use crate::api::web_pub_generator::{encode_path, encode_query_param};
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::json::zoned_date_time;
use crate::web::request::Values;
use axum::Router;
use chrono::{DateTime, Local, Utc};
use komga_core::model::{KomgaUser, Library, MediaStatus};
use komga_core::page::Page;
use komga_core::search::{BookCondition, BookSearch, BooleanOp, Equality, SeriesCondition, SeriesSearch};
use komga_db::Conn;
use komga_db::dao::library;

pub fn router() -> Router<AppState> {
    Router::new()
        .merge(opds_common::router())
        .merge(v1::router())
        .merge(v2::router())
}

/// Makes the links of one version of the catalog.
struct Links {
    /// `https://example.org/komga/opds/v2`
    base_url: String,
}

impl Links {
    /// `version` is `v1.2` or `v2`.
    fn new(info: &Values, version: &str) -> Self {
        Links {
            base_url: format!("{}/opds/{version}", info.base_url()),
        }
    }

    /// The path is not encoded yet, and has no slash at the start.
    fn uri(&self, path: &str) -> String {
        format!("{}{}", self.base_url, encode_path(&format!("/{path}")))
    }
}

/// Same as `queryParam` of `UriComponentsBuilder`.
fn with_query_param(uri: &str, name: &str, value: &str) -> String {
    let separator = if uri.contains('?') { '&' } else { '?' };
    format!("{uri}{separator}{name}={}", encode_query_param(value))
}

/// The links to the previous and to the next page, for those which exist.
fn page_uris<T>(uri: &str, page: &Page<T>) -> [Option<String>; 2] {
    let (number, size) = page.pageable.page.unwrap_or((0, 1));
    let is_last = u64::from(number) + 1 >= page.total.div_ceil(u64::from(size.max(1)));
    let previous = number.checked_sub(1);
    let next = number.checked_add(1).filter(|_| !is_last);
    [previous, next].map(|number| number.map(|n| with_query_param(uri, "page", &n.to_string())))
}

/// In the timezone of the server.
fn local_date(date: DateTime<Utc>) -> String {
    zoned_date_time::local::format(&date, &Local)
}

/// Those the user can access.
async fn find_libraries(c: &mut Conn, user: &KomgaUser) -> Result<Vec<Library>, ApiError> {
    if user.can_access_all_libraries() {
        return Ok(library::find_all(c).await?);
    }
    let ids: Vec<String> = user.shared_libraries_ids.iter().cloned().collect();
    Ok(library::find_all_by_ids(c, &ids).await?)
}

fn is<T>(value: T) -> Equality<T> {
    Equality::Is { value }
}

/// Books which match the condition, are analyzed, and are not in the trash.
fn ready_books(condition: Option<BookCondition>) -> BookSearch {
    let ready = [
        BookCondition::MediaStatus(is(MediaStatus::Ready)),
        BookCondition::Deleted(BooleanOp::IsFalse),
    ];
    BookSearch {
        condition: Some(BookCondition::AllOf(condition.into_iter().chain(ready).collect())),
        full_text_search: None,
    }
}

/// Series which match all conditions, and are not in the trash.
fn existing_series(mut conditions: Vec<SeriesCondition>) -> SeriesSearch {
    conditions.push(SeriesCondition::Deleted(BooleanOp::IsFalse));
    SeriesSearch {
        condition: Some(SeriesCondition::AllOf(conditions)),
        ..SeriesSearch::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use komga_core::page::Pageable;

    /// The expected values come from the original server.
    #[test]
    fn query_parameters_are_encoded_like_in_the_original() {
        assert_eq!(
            with_query_param(
                "http://komga/x",
                "publisher",
                "P&Q=1+2;3/4?5#6 7%{x}:@!$'()*,[]|^\"<>\\~é😀"
            ),
            "http://komga/x?publisher=P%26Q%3D1+2;3/4?5%236%207%25%7Bx%7D:@!$'()*,%5B%5D%7C%5E%22%3C%3E%5C~%C3%A9%F0%9F%98%80"
        );
        assert_eq!(with_query_param("x?a=1", "page", "2"), "x?a=1&page=2");
    }

    #[test]
    fn links_to_other_pages() {
        for (number, total, expected) in [
            (0, 0, [None, None]),
            (0, 2, [None, None]),
            (0, 3, [None, Some("x?page=1")]),
            (1, 5, [Some("x?page=0"), Some("x?page=2")]),
            (2, 5, [Some("x?page=1"), None]),
            (9, 5, [Some("x?page=8"), None]),
        ] {
            let page = Page::<()> {
                content: vec![],
                pageable: Pageable::paged(number, 2),
                total,
            };
            let expected = expected.map(|uri| uri.map(str::to_owned));
            assert_eq!(page_uris("x", &page), expected, "page {number} of {total}");
        }
    }
}
