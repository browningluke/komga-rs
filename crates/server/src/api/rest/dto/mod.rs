//! Ports the package `interfaces.api.rest.dto`, except for what is only used by one of the small controllers, and for
//! the objects which are read from the database: these are in `komga_core::dto`.
//!
//! In requests, [`Patch`](crate::web::json::Patch) is for the properties where null is not the same as absent.
mod book;
mod collection;
mod library;
mod metadata;
mod page_hash;
mod read_list;
mod series;
mod thumbnail;
mod transient_book;
mod user;

pub use book::*;
pub use collection::*;
pub use library::*;
pub use metadata::*;
pub use page_hash::*;
pub use read_list::*;
pub use series::*;
pub use thumbnail::*;
pub use transient_book::*;
pub use user::*;

#[cfg(test)]
mod tests;
