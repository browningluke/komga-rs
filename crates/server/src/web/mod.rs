//! What Spring does for the controllers of the original server. Ports the package `infrastructure.web`.
pub mod authentication;
pub mod cache;
pub mod cookies;
pub mod download;
pub mod error;
pub mod filters;
pub mod json;
pub mod multipart;
pub mod negotiation;
pub mod oauth2;
pub mod params;
pub mod remember_me;
pub mod request;
pub mod response;
pub mod security;
pub mod validation;
pub mod zip_download;
