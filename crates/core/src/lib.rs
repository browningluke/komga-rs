//! Domain model shared by all crates. Ports `org.gotson.komga.domain.model` and `org.gotson.komga.language`.
pub mod bcp47;
pub mod config;
pub mod dto;
pub mod error;
pub mod event;
pub mod isbn;
pub mod language;
pub mod model;
pub mod page;
pub mod search;
pub mod task;
pub mod text;
pub mod tsid;
pub mod uri;
pub mod url;
pub mod validation;

pub use error::{Error, Result};
