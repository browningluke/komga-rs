//! Ports `ReferentialV2Controller.kt`.
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::json::PageJson;
use crate::web::negotiation::{JSON, produces};
use crate::web::params::Params;
use crate::web::security::KomgaPrincipal;
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use indexmap::IndexSet;
use komga_core::dto::AuthorDto;
use komga_core::model::{FilterBy, FilterTags, unpack_filters};
use komga_core::search::SearchContext;
use komga_db::dao::referential;

pub fn router() -> Router<AppState> {
    let routes = Router::new()
        .route("/api/v2/authors", get(get_authors))
        .route("/api/v2/authors/roles", get(get_authors_roles))
        .route("/api/v2/authors/names", get(get_authors_names))
        .route("/api/v2/genres", get(get_genres))
        .route("/api/v2/sharing-labels", get(get_sharing_labels))
        .route("/api/v2/languages", get(get_languages))
        .route("/api/v2/publishers", get(get_publishers))
        .route("/api/v2/tags", get(get_tags))
        .route("/api/v2/series/release-years", get(get_series_release_years))
        .route("/api/v2/age-ratings", get(get_age_ratings));
    produces(JSON, routes)
}

type Page<T> = Result<Json<PageJson<T>>, ApiError>;

/// The first filter which has values.
pub fn filter_by_any(params: &Params) -> Option<FilterBy> {
    unpack_filters(
        params.set("library_id"),
        params.set("collection_id"),
        params.set("series_id"),
        params.set("readlist_id"),
    )
}

fn filter_by_library_or_collection(params: &Params) -> Option<FilterBy> {
    unpack_filters(
        params.set("library_id"),
        params.set("collection_id"),
        IndexSet::new(),
        IndexSet::new(),
    )
}

async fn get_authors(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> Page<AuthorDto> {
    let (search, role) = (params.text("search"), params.text("role"));
    let page_request = params.unpack_page_params()?;
    let filter_by = filter_by_any(&params);
    let page = referential::find_authors(
        &mut state.db.read().await?,
        &SearchContext::new(&principal.user),
        search.as_deref(),
        role.as_deref(),
        filter_by.as_ref(),
        &page_request,
    )
    .await?;
    Ok(Json(PageJson(page)))
}

async fn get_authors_roles(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> Page<String> {
    let page_request = params.unpack_page_params()?;
    let filter_by = filter_by_any(&params);
    let context = SearchContext::new(&principal.user);
    let mut c = state.db.read().await?;
    let page = referential::find_authors_roles(&mut c, &context, filter_by.as_ref(), &page_request);
    Ok(Json(PageJson(page.await?)))
}

async fn get_authors_names(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> Page<String> {
    let (search, role) = (params.text("search"), params.text("role"));
    let page_request = params.unpack_page_params()?;
    let filter_by = filter_by_any(&params);
    let page = referential::find_authors_names(
        &mut state.db.read().await?,
        &SearchContext::new(&principal.user),
        search.as_deref(),
        role.as_deref(),
        filter_by.as_ref(),
        &page_request,
    )
    .await?;
    Ok(Json(PageJson(page)))
}

/// For the values of series with a text to search.
macro_rules! find {
    ($state:ident, $principal:ident, $params:ident, $function:ident) => {{
        let search = $params.text("search");
        let page_request = $params.unpack_page_params()?;
        let filter_by = filter_by_library_or_collection(&$params);
        let context = SearchContext::new(&$principal.user);
        let mut c = $state.db.read().await?;
        let page = referential::$function(&mut c, &context, search.as_deref(), filter_by.as_ref(), &page_request);
        Ok(Json(PageJson(page.await?)))
    }};
}

async fn get_genres(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> Page<String> {
    find!(state, principal, params, find_genres)
}

async fn get_sharing_labels(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> Page<String> {
    find!(state, principal, params, find_sharing_labels)
}

async fn get_languages(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> Page<String> {
    find!(state, principal, params, find_languages)
}

async fn get_publishers(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> Page<String> {
    find!(state, principal, params, find_publishers)
}

async fn get_tags(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> Page<String> {
    let search = params.text("search");
    let include_tags = params.enum_value("include")?.unwrap_or(FilterTags::Both);
    let page_request = params.unpack_page_params()?;
    let filter_by = filter_by_any(&params);
    let page = referential::find_tags(
        &mut state.db.read().await?,
        &SearchContext::new(&principal.user),
        search.as_deref(),
        filter_by.as_ref(),
        include_tags,
        &page_request,
    )
    .await?;
    Ok(Json(PageJson(page)))
}

async fn get_series_release_years(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> Page<String> {
    let page_request = params.unpack_page_params()?;
    let filter_by = filter_by_library_or_collection(&params);
    let context = SearchContext::new(&principal.user);
    let mut c = state.db.read().await?;
    let page = referential::find_series_release_years(&mut c, &context, filter_by.as_ref(), &page_request);
    Ok(Json(PageJson(page.await?)))
}

async fn get_age_ratings(State(state): State<AppState>, principal: KomgaPrincipal, params: Params) -> Page<i32> {
    let page_request = params.unpack_page_params()?;
    let filter_by = filter_by_library_or_collection(&params);
    let context = SearchContext::new(&principal.user);
    let mut c = state.db.read().await?;
    let page = referential::find_age_ratings(&mut c, &context, filter_by.as_ref(), &page_request);
    Ok(Json(PageJson(page.await?)))
}
