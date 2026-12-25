//! Ports `ReferentialV3Controller.kt`.
use crate::api::rest::referential_v2::filter_by_any;
use crate::state::AppState;
use crate::web::error::ApiError;
use crate::web::json::PageResponse;
use crate::web::negotiation::{JSON, produces};
use crate::web::params::Params;
use crate::web::security::KomgaPrincipal;
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use komga_core::dto::NotableEntityDto;
use komga_core::search::SearchContext;
use komga_db::dao::referential;

pub fn router() -> Router<AppState> {
    let routes = Router::new()
        .route("/api/v3/notable-entities", get(get_notable_entities))
        .route("/api/v3/notable-entities/kinds", get(get_notable_entities_kinds))
        .route("/api/v3/notable-entities/names", get(get_notable_entities_names));
    produces(JSON, routes)
}

async fn get_notable_entities(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> Result<Json<PageResponse<NotableEntityDto>>, ApiError> {
    let (search, kind) = (params.text("search"), params.text("kind"));
    let page_request = params.unpack_page_params()?;
    let filter_by = filter_by_any(&params);
    let page = referential::find_notable_entities(
        &mut state.db.read().await?,
        &SearchContext::new(&principal.user),
        search.as_deref(),
        kind.as_deref(),
        filter_by.as_ref(),
        &page_request,
    )
    .await?;
    Ok(Json(PageResponse::new(page.content, page.total, &page_request)))
}

async fn get_notable_entities_kinds(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> Result<Json<PageResponse<String>>, ApiError> {
    let page_request = params.unpack_page_params()?;
    let filter_by = filter_by_any(&params);
    let context = SearchContext::new(&principal.user);
    let mut c = state.db.read().await?;
    let page = referential::find_notable_entities_kinds(&mut c, &context, filter_by.as_ref(), &page_request).await?;
    Ok(Json(PageResponse::new(page.content, page.total, &page_request)))
}

async fn get_notable_entities_names(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    params: Params,
) -> Result<Json<PageResponse<String>>, ApiError> {
    let (search, kind) = (params.text("search"), params.text("kind"));
    let page_request = params.unpack_page_params()?;
    let filter_by = filter_by_any(&params);
    let page = referential::find_notable_entities_names(
        &mut state.db.read().await?,
        &SearchContext::new(&principal.user),
        search.as_deref(),
        kind.as_deref(),
        filter_by.as_ref(),
        &page_request,
    )
    .await?;
    Ok(Json(PageResponse::new(page.content, page.total, &page_request)))
}
