//! Ports `generateOpdsAuthDocument` of `OpdsGenerator.kt`, and `OpdsAuthenticationEntryPoint.kt`. The publications are
//! made by [`crate::api::web_pub_generator::WebPubGenerator::opds`].
use crate::api::dto::MEDIATYPE_OPDS_AUTHENTICATION_JSON_VALUE;
use crate::web::error::body_without_length;
use crate::web::filters::BeforeHandler;
use crate::web::request::Values;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

/// Describes how to log in, see <https://drafts.opds.io/authentication-for-opds-1.0.html>.
pub fn generate_opds_auth_document(info: &Values) -> Value {
    json!({
        "authentication": [{
            "type": "http://opds-spec.org/auth/basic",
            "labels": {"login": "Email", "password": "Password"},
        }],
        "title": "Komga",
        "id": auth_url(info),
        "description": "Enter your email and password to authenticate.",
        "links": [
            {"rel": "help", "href": "https://komga.org"},
            {"rel": "logo", "href": format!("{}/android-chrome-512x512.png", info.base_url())},
        ],
    })
}

fn auth_url(info: &Values) -> String {
    format!("{}/opds/v2/auth", info.base_url())
}

/// The answer to requests without a user.
pub fn authentication_entry_point(info: &Values) -> Response {
    let headers = [
        (
            header::CONTENT_TYPE,
            "application/opds-authentication+json;charset=UTF-8",
        ),
        (header::WWW_AUTHENTICATE, "Basic realm=\"Realm\""),
    ];
    let body = body_without_length(generate_opds_auth_document(info).to_string());
    let mut response = (StatusCode::UNAUTHORIZED, headers, body).into_response();
    let link = format!(
        "<{}>; rel=\"http://opds-spec.org/auth/document\"; type=\"{MEDIATYPE_OPDS_AUTHENTICATION_JSON_VALUE}\"",
        auth_url(info)
    );
    // the host is chosen by the client
    if let Ok(link) = HeaderValue::try_from(link) {
        response.headers_mut().insert(header::LINK, link);
    }
    response.extensions_mut().insert(BeforeHandler);
    response
}
