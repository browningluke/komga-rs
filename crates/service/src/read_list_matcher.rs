//! Ports `ReadListMatcher.kt`.
use crate::services::Services;
use komga_core::Result;
use komga_core::model::{ReadListRequest, ReadListRequestMatch};
use komga_db::dao;

pub async fn match_read_list_request(s: &Services, request: ReadListRequest) -> Result<ReadListRequestMatch> {
    tracing::info!("Trying to match {request:?}");
    let mut c = s.read().await?;
    let exists = dao::read_list::exists_by_name(&mut c, &request.name).await?;
    Ok(ReadListRequestMatch {
        name: request.name,
        name_error_code: if exists { "ERR_1009" } else { "" }.to_owned(),
        requests: dao::read_list_request::match_book_requests(&mut c, request.books).await?,
        error_code: String::new(),
    })
}
