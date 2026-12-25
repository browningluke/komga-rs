//! Ports `ReferentialV1Controller.kt`. All of it is deprecated upstream.
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::negotiation::{JSON, produces};
use crate::web::params::Params;
use crate::web::security::KomgaPrincipal;
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use chrono::Datelike;
use indexmap::IndexSet;
use komga_core::dto::AuthorDto;
use komga_db::dao::referential;

pub fn router() -> Router<AppState> {
    let routes = Router::new()
        .route("/api/v1/authors", get(get_authors_deprecated))
        .route("/api/v1/authors/names", get(get_authors_names))
        .route("/api/v1/authors/roles", get(get_authors_roles))
        .route("/api/v1/genres", get(get_genres))
        .route("/api/v1/sharing-labels", get(get_sharing_labels))
        .route("/api/v1/tags", get(get_tags))
        .route("/api/v1/tags/book", get(get_book_tags))
        .route("/api/v1/tags/series", get(get_series_tags))
        .route("/api/v1/languages", get(get_languages))
        .route("/api/v1/publishers", get(get_publishers))
        .route("/api/v1/age-ratings", get(get_age_ratings))
        .route("/api/v1/series/release-dates", get(get_series_release_dates));
    produces(JSON, routes)
}

type Names = Result<Json<Vec<String>>, ApiError>;

async fn get_authors_deprecated(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> Result<Json<Vec<AuthorDto>>, ApiError> {
    let search = params.text("search").unwrap_or_default();
    let libraries = principal.user.authorized_library_ids(None);
    let libraries = libraries.as_deref();
    let mut c = state.db.read().await?;
    let authors = if let Some(id) = params.text("library_id") {
        referential::find_all_authors_by_name_and_library(&mut c, &search, &id, libraries).await?
    } else if let Some(id) = params.text("collection_id") {
        referential::find_all_authors_by_name_and_collection(&mut c, &search, &id, libraries).await?
    } else if let Some(id) = params.text("series_id") {
        referential::find_all_authors_by_name_and_series(&mut c, &search, &id, libraries).await?
    } else {
        referential::find_all_authors_by_name(&mut c, &search, libraries).await?
    };
    Ok(Json(authors))
}

async fn get_authors_names(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> Names {
    let search = params.text("search").unwrap_or_default();
    let libraries = principal.user.authorized_library_ids(None);
    let mut c = state.db.read().await?;
    let names = referential::find_all_authors_names_by_name(&mut c, &search, libraries.as_deref()).await?;
    Ok(Json(names))
}

async fn get_authors_roles(State(state): State<AppState>, principal: KomgaPrincipal) -> Names {
    let libraries = principal.user.authorized_library_ids(None);
    let mut c = state.db.read().await?;
    Ok(Json(
        referential::find_all_authors_roles(&mut c, libraries.as_deref()).await?,
    ))
}

/// Calls the function for the libraries, the collection, or everything: only the first filter is used.
macro_rules! find {
    ($state:ident, $principal:ident, $params:ident, $by_libraries:ident, $by_collection:ident, $all:ident) => {{
        let library_ids = $params.list("library_id").unwrap_or_default();
        let libraries = $principal.user.authorized_library_ids(None);
        let libraries = libraries.as_deref();
        let mut c = $state.db.read().await?;
        if !library_ids.is_empty() {
            referential::$by_libraries(&mut c, &library_ids, libraries).await?
        } else if let Some(id) = $params.text("collection_id") {
            referential::$by_collection(&mut c, &id, libraries).await?
        } else {
            referential::$all(&mut c, libraries).await?
        }
    }};
}

async fn get_genres(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> Names {
    Ok(Json(find!(
        state,
        principal,
        params,
        find_all_genres_by_libraries,
        find_all_genres_by_collection,
        find_all_genres
    )))
}

async fn get_sharing_labels(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> Names {
    Ok(Json(find!(
        state,
        principal,
        params,
        find_all_sharing_labels_by_libraries,
        find_all_sharing_labels_by_collection,
        find_all_sharing_labels
    )))
}

async fn get_tags(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> Names {
    Ok(Json(find!(
        state,
        principal,
        params,
        find_all_series_and_book_tags_by_libraries,
        find_all_series_and_book_tags_by_collection,
        find_all_series_and_book_tags
    )))
}

async fn get_book_tags(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> Names {
    let library_ids = params.list("library_id").unwrap_or_default();
    let libraries = principal.user.authorized_library_ids(None);
    let libraries = libraries.as_deref();
    let mut c = state.db.read().await?;
    let tags = if let Some(id) = params.text("series_id") {
        referential::find_all_book_tags_by_series(&mut c, &id, libraries).await?
    } else if let Some(id) = params.text("readlist_id") {
        referential::find_all_book_tags_by_read_list(&mut c, &id, libraries).await?
    } else if !library_ids.is_empty() {
        let libraries = principal.user.authorized_library_ids(Some(&library_ids));
        referential::find_all_book_tags(&mut c, libraries.as_deref()).await?
    } else {
        referential::find_all_book_tags(&mut c, libraries).await?
    };
    Ok(Json(tags))
}

/// Unlike the others, this one has a single library.
async fn get_series_tags(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> Names {
    let libraries = principal.user.authorized_library_ids(None);
    let libraries = libraries.as_deref();
    let mut c = state.db.read().await?;
    let tags = if let Some(id) = params.text("library_id") {
        referential::find_all_series_tags_by_library(&mut c, &id, libraries).await?
    } else if let Some(id) = params.text("collection_id") {
        referential::find_all_series_tags_by_collection(&mut c, &id, libraries).await?
    } else {
        referential::find_all_series_tags(&mut c, libraries).await?
    };
    Ok(Json(tags))
}

async fn get_languages(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> Names {
    Ok(Json(find!(
        state,
        principal,
        params,
        find_all_languages_by_libraries,
        find_all_languages_by_collection,
        find_all_languages
    )))
}

async fn get_publishers(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> Names {
    Ok(Json(find!(
        state,
        principal,
        params,
        find_all_publishers_by_libraries,
        find_all_publishers_by_collection,
        find_all_publishers
    )))
}

async fn get_age_ratings(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> Result<Json<IndexSet<String>>, ApiError> {
    let ratings = find!(
        state,
        principal,
        params,
        find_all_age_ratings_by_libraries,
        find_all_age_ratings_by_collection,
        find_all_age_ratings
    );
    let text = |rating: Option<i32>| rating.map_or("None".to_string(), |r| r.to_string());
    Ok(Json(ratings.into_iter().map(text).collect()))
}

async fn get_series_release_dates(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> Result<Json<IndexSet<String>>, ApiError> {
    let dates = find!(
        state,
        principal,
        params,
        find_all_series_release_dates_by_libraries,
        find_all_series_release_dates_by_collection,
        find_all_series_release_dates
    );
    Ok(Json(dates.into_iter().map(|date| date.year().to_string()).collect()))
}
