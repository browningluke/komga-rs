//! Services: scanning, analysis, metadata, and users. Ports `domain/service`, `application`, and parts of
//! `infrastructure`.
pub mod authentication_activity;
pub mod book_analyzer;
mod book_archive;
pub mod book_converter;
pub mod book_importer;
pub mod book_lifecycle;
pub mod book_metadata_lifecycle;
pub mod book_page_editor;
pub mod events;
pub mod file_system_scanner;
pub mod initial_users;
pub mod kepub_cache;
pub mod kepub_converter;
pub mod kobo;
pub mod komga_user_lifecycle;
pub mod koreader;
pub mod library_content_lifecycle;
pub mod library_lifecycle;
pub mod library_scan_scheduler;
pub mod local_artwork_lifecycle;
pub mod memory_budget;
pub mod metadata;
pub mod metadata_aggregator;
pub mod metadata_applier;
pub mod metrics_publisher_controller;
mod new_file;
pub mod page_hash_lifecycle;
pub mod password_encoder;
pub mod path;
mod periodic_scanner_controller;
pub mod read_list_lifecycle;
pub mod read_list_matcher;
mod search_index_controller;
pub mod search_index_lifecycle;
pub mod series_collection_lifecycle;
pub mod series_lifecycle;
pub mod series_metadata_lifecycle;
pub mod services;
pub mod session_repository;
pub mod settings;
pub mod sync_point_lifecycle;
pub mod task_emitter;
pub mod task_handler;
mod task_processor;
pub mod temp_directory_checker;
pub mod transient_book_cache;
pub mod transient_book_lifecycle;
mod xml;

#[cfg(test)]
mod tests {
    use komga_core::config::Config;
    use komga_db::Databases;
    use std::path::Path;

    /// Empty databases in memory.
    pub async fn databases() -> Databases {
        let names = ["komga.database.file", "komga.tasks-db.file", "komga.sessions-db.file"];
        let settings = names.map(|name| (name.to_string(), ":memory:".to_string()));
        let config = Config::load_from(&[], settings, Path::new("/nonexistent")).unwrap();
        Databases::open(&config).await.unwrap()
    }
}
