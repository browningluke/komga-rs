//! Ports `ContentRestrictionChecker.kt`: errors are 403 when the user can't access something, and 404 when it doesn't
//! exist.
//!
//! Only what the restrictions of the user need is read. So for users without any, nothing is checked, not even that
//! the book or series exists.
use crate::web::error::ApiError;
use axum::http::StatusCode;
use komga_core::dto::SeriesDto;
use komga_core::model::KomgaUser;
use komga_db::Conn;
use komga_db::dao::{book, series, series_metadata, thumbnail};

type Result<T = ()> = std::result::Result<T, ApiError>;

fn check(is_allowed: bool) -> Result {
    match is_allowed {
        true => Ok(()),
        false => Err(StatusCode::FORBIDDEN.into()),
    }
}

fn found<T>(value: Option<T>) -> Result<T> {
    value.ok_or_else(|| StatusCode::NOT_FOUND.into())
}

async fn check_series_metadata(c: &mut Conn, user: &KomgaUser, series_id: &str) -> Result {
    let metadata = series_metadata::find_by_id(c, series_id).await?;
    let labels: Vec<&String> = metadata.sharing_labels.iter().collect();
    check(user.is_content_allowed(metadata.age_rating, &labels))
}

/// For a book which was already read, as an entity or a DTO.
pub async fn check_content_restriction_of_book(
    c: &mut Conn,
    user: &KomgaUser,
    library_id: &str,
    series_id: &str,
) -> Result {
    check(user.can_access_library_id(library_id))?;
    if user.restrictions.is_restricted() {
        check_series_metadata(c, user, series_id).await?;
    }
    Ok(())
}

pub async fn check_content_restriction_book(c: &mut Conn, user: &KomgaUser, book_id: &str) -> Result {
    if !user.can_access_all_libraries() {
        let library_id = found(book::get_library_id_or_null(c, book_id).await?)?;
        check(user.can_access_library_id(&library_id))?;
    }
    if user.restrictions.is_restricted() {
        let series_id = found(book::get_series_id_or_null(c, book_id).await?)?;
        check_series_metadata(c, user, &series_id).await?;
    }
    Ok(())
}

pub async fn check_content_restriction_book_thumbnail(c: &mut Conn, user: &KomgaUser, thumbnail_id: &str) -> Result {
    if !user.can_access_all_libraries() {
        let library_id = found(thumbnail::get_library_id_by_book_thumbnail_or_null(c, thumbnail_id).await?)?;
        check(user.can_access_library_id(&library_id))?;
    }
    if user.restrictions.is_restricted() {
        let series_id = found(thumbnail::get_series_id_by_book_thumbnail_or_null(c, thumbnail_id).await?)?;
        check_series_metadata(c, user, &series_id).await?;
    }
    Ok(())
}

/// For a series which was already read.
pub fn check_content_restriction_series_dto(user: &KomgaUser, series: &SeriesDto) -> Result {
    check(user.can_access_library_id(&series.library_id))?;
    let labels: Vec<&String> = series.metadata.sharing_labels.iter().collect();
    check(user.is_content_allowed(series.metadata.age_rating, &labels))
}

pub async fn check_content_restriction_series(c: &mut Conn, user: &KomgaUser, series_id: &str) -> Result {
    if !user.can_access_all_libraries() {
        let library_id = found(series::get_library_id(c, series_id).await?)?;
        check(user.can_access_library_id(&library_id))?;
    }
    if user.restrictions.is_restricted() {
        check_series_metadata(c, user, series_id).await?;
    }
    Ok(())
}

pub async fn check_content_restriction_series_thumbnail(c: &mut Conn, user: &KomgaUser, thumbnail_id: &str) -> Result {
    if !user.can_access_all_libraries() {
        let library_id = found(thumbnail::get_library_id_by_series_thumbnail_or_null(c, thumbnail_id).await?)?;
        check(user.can_access_library_id(&library_id))?;
    }
    if user.restrictions.is_restricted() {
        let series_id = found(thumbnail::get_series_id_by_series_thumbnail_or_null(c, thumbnail_id).await?)?;
        check_series_metadata(c, user, &series_id).await?;
    }
    Ok(())
}
