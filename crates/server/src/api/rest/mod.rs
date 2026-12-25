//! Ports the package `interfaces.api.rest`.
pub mod announcement;
pub mod book;
pub mod book_import;
pub mod claim;
pub mod client_settings;
pub mod dto;
pub mod file_system;
pub mod fonts;
pub mod historical_event;
pub mod library;
pub mod login;
pub mod oauth2;
pub mod page_hash;
pub mod read_list;
pub mod referential_v1;
pub mod referential_v2;
pub mod release;
pub mod series;
pub mod series_collection;
pub mod settings;
pub mod sync_point;
pub mod task;
pub mod transient_books;
pub mod user;
pub mod v3;

use crate::state::AppState;
use axum::Router;

pub fn router() -> Router<AppState> {
    Router::new()
        .merge(announcement::router())
        .merge(book::router())
        .merge(book_import::router())
        .merge(claim::router())
        .merge(client_settings::router())
        .merge(file_system::router())
        .merge(fonts::router())
        .merge(historical_event::router())
        .merge(library::router())
        .merge(login::router())
        .merge(oauth2::router())
        .merge(page_hash::router())
        .merge(read_list::router())
        .merge(referential_v1::router())
        .merge(referential_v2::router())
        .merge(release::router())
        .merge(series::router())
        .merge(series_collection::router())
        .merge(settings::router())
        .merge(sync_point::router())
        .merge(task::router())
        .merge(transient_books::router())
        .merge(user::router())
        .merge(v3::router())
}
