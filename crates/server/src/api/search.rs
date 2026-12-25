//! What the lists of series and books have in common: the full text search, which the DAOs of the original do
//! themselves, and the pagination.
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::params::Params;
use komga_core::dto::{BookDto, GroupCountDto, SeriesDto};
use komga_core::page::{Page, Pageable, SortOrder};
use komga_core::search::{BookSearch, SearchContext, SeriesSearch};
use komga_core::task::LuceneEntity;
use komga_db::dao::{book_dto, series_dto};
use komga_service::services::blocking;

pub fn sort_by(property: &str, ascending: bool) -> Vec<SortOrder> {
    Pageable::unpaged().sorted(property, ascending).sort
}

/// Without a sort in the request, results are sorted by relevance if there is a text to search.
pub fn page_request(params: &Params, unpaged: bool, search_term: Option<&str>) -> Pageable {
    let default_sort = match search_term.is_some_and(|text| !text.trim().is_empty()) {
        true => sort_by("relevance", true),
        false => vec![],
    };
    page_request_or(params, unpaged, default_sort)
}

pub fn page_request_or(params: &Params, unpaged: bool, default_sort: Vec<SortOrder>) -> Pageable {
    let mut pageable = params.pageable();
    if pageable.sort.is_empty() {
        pageable.sort = default_sort;
    }
    if unpaged {
        pageable.page = None;
    }
    pageable
}

/// The sort of the request is ignored.
pub fn page_request_sorted(params: &Params, unpaged: bool, property: &str, ascending: bool) -> Pageable {
    Pageable {
        page: params.pageable().page.filter(|_| !unpaged),
        sort: sort_by(property, ascending),
    }
}

/// `None` if there is nothing to search for.
pub async fn search_entities_ids(
    state: &AppState,
    search_term: Option<&str>,
    entity: LuceneEntity,
) -> Result<Option<Vec<String>>, ApiError> {
    let Some(text) = search_term.filter(|text| !text.trim().is_empty()) else {
        return Ok(None);
    };
    let (index, text) = (state.services.search_index.clone(), text.to_string());
    Ok(blocking(move || Ok(index.search_entities_ids(Some(&text), entity))).await?)
}

/// Same as `BookDtoRepository.findAll`.
pub async fn find_all_books(
    state: &AppState,
    search: &BookSearch,
    context: &SearchContext,
    pageable: &Pageable,
) -> Result<Page<BookDto>, ApiError> {
    let ids = search_entities_ids(state, search.full_text_search.as_deref(), LuceneEntity::Book).await?;
    let mut c = state.db.read().await?;
    Ok(book_dto::find_all(&mut c, search.condition.as_ref(), context, pageable, ids).await?)
}

/// Same as `SeriesDtoRepository.findAll`.
pub async fn find_all_series(
    state: &AppState,
    search: &SeriesSearch,
    context: &SearchContext,
    pageable: &Pageable,
) -> Result<Page<SeriesDto>, ApiError> {
    let ids = search_entities_ids(state, search.full_text_search.as_deref(), LuceneEntity::Series).await?;
    let mut c = state.db.read().await?;
    Ok(series_dto::find_all(&mut c, search, context, pageable, ids).await?)
}

/// Same as `SeriesDtoRepository.findAllRecentlyUpdated`.
pub async fn find_all_series_recently_updated(
    state: &AppState,
    search: &SeriesSearch,
    context: &SearchContext,
    pageable: &Pageable,
) -> Result<Page<SeriesDto>, ApiError> {
    let ids = search_entities_ids(state, search.full_text_search.as_deref(), LuceneEntity::Series).await?;
    let mut c = state.db.read().await?;
    let condition = search.condition.as_ref();
    Ok(series_dto::find_all_recently_updated(&mut c, condition, context, pageable, ids).await?)
}

/// Same as `SeriesDtoRepository.countByFirstCharacter`.
pub async fn count_series_by_first_character(
    state: &AppState,
    search: &SeriesSearch,
    context: &SearchContext,
) -> Result<Vec<GroupCountDto>, ApiError> {
    let ids = search_entities_ids(state, search.full_text_search.as_deref(), LuceneEntity::Series).await?;
    let mut c = state.db.read().await?;
    Ok(series_dto::count_by_first_character(&mut c, search, context, ids).await?)
}
