//! Ports `SearchIndexController.kt`.
use crate::services::Services;
use komga_core::Result;
use komga_core::task::HIGHEST_PRIORITY;

pub(crate) async fn create_index_if_none_exist(s: &Services) -> Result<()> {
    match s.search_index.version() {
        None => tracing::info!("Search index not found, trigger rebuild"),
        Some(version) => tracing::info!("Search index version: {version}"),
    }
    let entities = s.search_index.entities_to_rebuild();
    if entities.is_empty() {
        return Ok(());
    }
    s.task_emitter.rebuild_index(Some(entities), HIGHEST_PRIORITY).await
}
