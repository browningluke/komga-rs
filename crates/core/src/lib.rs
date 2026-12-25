//! Domain model shared by all crates. Ports `org.gotson.komga.domain.model` and `org.gotson.komga.language`.
pub mod bcp47;
pub mod config;
pub mod dto;
pub mod error;
pub mod event;
pub mod language;
pub mod model;
pub mod page;
pub mod search;
pub mod task;
pub mod tsid;
pub mod url;

pub use error::{Error, Result};
