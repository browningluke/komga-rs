//! Services: scanning, analysis, metadata, and users. Ports `domain/service` and parts of `infrastructure`.
pub mod authentication_activity;
pub mod book_analyzer;
pub mod events;
pub mod file_system_scanner;
pub mod initial_users;
pub mod kepub_converter;
pub mod kobo;
pub mod komga_user_lifecycle;
pub mod koreader;
pub mod metadata;
pub mod metadata_aggregator;
pub mod metadata_applier;
pub mod password_encoder;
pub mod path;
pub mod session_repository;
pub mod settings;
pub mod temp_directory_checker;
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
