//! Ports `KomgaSyncTokenGenerator.kt`.
use base64::Engine;
use base64::alphabet::STANDARD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use komga_core::model::KomgaSyncToken;
use serde_json::Value;

const KOMGA_TOKEN_PREFIX: &str = "KOMGA.";

/// Like Java: padding is optional when decoding, and left out when encoding.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new()
        .with_encode_padding(false)
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// Reads any kind of token. A new one is returned if it is not recognized.
/// - the token of the official Kobo store has two parts in base64, separated by a dot
/// - the token of Calibre Web is a single base64 text
/// - the token of Komga has a prefix
pub fn from_base64(token: &str) -> KomgaSyncToken {
    if let Some(token) = token.strip_prefix(KOMGA_TOKEN_PREFIX) {
        return BASE64
            .decode(token)
            .ok()
            .and_then(|json| serde_json::from_slice(&json).ok())
            .unwrap_or_default();
    }
    let raw_kobo_sync_token = if token.contains('.') {
        Some(token.to_owned())
    } else {
        calibre_web_token(token)
    };
    KomgaSyncToken {
        raw_kobo_sync_token: raw_kobo_sync_token.unwrap_or_default(),
        ..Default::default()
    }
}

fn calibre_web_token(token: &str) -> Option<String> {
    let json: Value = serde_json::from_slice(&BASE64.decode(token).ok()?).ok()?;
    match json.get("data")?.get("raw_kobo_store_token")? {
        Value::String(token) => Some(token.clone()),
        Value::Array(_) | Value::Object(_) => None,
        other => Some(other.to_string()),
    }
}

pub fn to_base64(token: &KomgaSyncToken) -> serde_json::Result<String> {
    Ok(format!(
        "{KOMGA_TOKEN_PREFIX}{}",
        BASE64.encode(serde_json::to_vec(token)?)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(token: &str) -> String {
        from_base64(token).raw_kobo_sync_token
    }

    #[test]
    fn given_kobo_store_token_when_getting_token_then_it_contains_the_kobo_store_token() {
        assert_eq!(raw("fake.token"), "fake.token");
    }

    #[test]
    fn given_calibre_web_token_when_getting_token_then_it_contains_the_kobo_store_token() {
        let json = r#"{"data": {"books_last_created": -62135596800.0, "raw_kobo_store_token": "fake.token"}, "version": "1-1-0"}"#;
        assert_eq!(raw(&BASE64.encode(json)), "fake.token");
        for (json, expected) in [
            (r#"{"data":{"raw_kobo_store_token":null}}"#, "null"),
            (r#"{"data":{"raw_kobo_store_token":{}}}"#, ""),
            (r#"{"data":{}}"#, ""),
            (r#"{"data":null}"#, ""),
        ] {
            assert_eq!(raw(&BASE64.encode(json)), expected, "{json}");
        }
    }

    #[test]
    fn given_komga_token_when_getting_token_then_it_is_the_same() {
        let token = KomgaSyncToken {
            raw_kobo_sync_token: "fake.token".to_owned(),
            ongoing_sync_point_id: Some("1".to_owned()),
            ..Default::default()
        };
        let encoded = to_base64(&token).unwrap();
        assert!(encoded.starts_with("KOMGA."));
        assert_eq!(from_base64(&encoded), token);
        // made by the original server, without its null fields
        assert_eq!(from_base64("KOMGA.eyJ2ZXJzaW9uIjozfQ").version, 3);
        assert_eq!(from_base64("KOMGA.e30="), KomgaSyncToken::default());
    }

    #[test]
    fn given_unidentified_token_when_getting_token_then_it_is_empty() {
        for token in ["unrecognized", "", "KOMGA.", "KOMGA.!!", "KOMGA.W10"] {
            assert_eq!(from_base64(token), KomgaSyncToken::default(), "{token}");
        }
    }
}
