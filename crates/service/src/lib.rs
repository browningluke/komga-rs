//! Services: scanning, analysis, and metadata. Ports `domain/service` and parts of `infrastructure`.
pub mod book_analyzer;
pub mod events;
pub mod file_system_scanner;
pub mod kobo;
pub mod koreader;
pub mod metadata;
pub mod metadata_aggregator;
pub mod metadata_applier;
pub mod path;
pub mod settings;
pub mod temp_directory_checker;
mod xml;
