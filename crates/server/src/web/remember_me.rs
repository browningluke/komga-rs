//! Cookies which log users in again after their session is over. Tokens are the ones of `TokenBasedRememberMeServices`,
//! so they stay valid when switching between servers.
//!
//! A token is signed with the hash of the password and the key of the settings: it's not valid anymore when one of them
//! changes.
use super::cookies;
use super::request::Values;
use crate::state::AppState;
use aws_lc_rs::constant_time::verify_slices_are_equal;
use axum::http::HeaderValue;
use base64::Engine;
use base64::prelude::BASE64_STANDARD_NO_PAD;
use chrono::Utc;
use komga_core::Result;
use komga_core::model::KomgaUser;
use komga_db::dao::komga_user;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use sha2::{Digest, Sha256};
use std::time::Duration;

pub const COOKIE_NAME: &str = "komga-remember-me";
/// The parameter of the request.
pub const PARAMETER: &str = "remember-me";
const ALGORITHM: &str = "SHA256";
/// The characters which `java.net.URLEncoder` changes.
const URL_ENCODED: &AsciiSet = &NON_ALPHANUMERIC.remove(b'.').remove(b'*').remove(b'_').remove(b'-');

/// The cookie for a user who just logged in.
pub fn cookie(state: &AppState, info: &Values, user: &KomgaUser) -> HeaderValue {
    let settings = state.settings.get();
    // the original server has this limit too
    let seconds = (settings.remember_me_duration_days.max(0) as u64 * 86400).min(i32::MAX as u64);
    let expiry = Utc::now().timestamp_millis() + seconds as i64 * 1000;
    let token = encode(user, expiry, &settings.remember_me_key);
    cookies::remember_me(COOKIE_NAME, info, &token, Duration::from_secs(seconds))
}

/// Finds the user of a cookie. `None` if it's not valid.
pub async fn auto_login(state: &AppState, cookie: &str) -> Result<Option<KomgaUser>> {
    let Some(token) = Token::decode(cookie).filter(|t| t.expiry >= Utc::now().timestamp_millis()) else {
        return Ok(None);
    };
    let mut c = state.db.read().await?;
    let user = komga_user::find_by_email_ignore_case_or_null(&mut c, &token.username).await?;
    Ok(user.filter(|user| token.is_signed_for(user, &state.settings.get().remember_me_key)))
}

fn encode(user: &KomgaUser, expiry: i64, key: &str) -> String {
    let signature = signature(&user.email, expiry, &user.password, key);
    let username = utf8_percent_encode(&user.email, URL_ENCODED);
    BASE64_STANDARD_NO_PAD.encode(format!("{username}:{expiry}:{ALGORITHM}:{signature}"))
}

fn signature(username: &str, expiry: i64, password: &str, key: &str) -> String {
    hex::encode(Sha256::digest(format!("{username}:{expiry}:{password}:{key}")))
}

struct Token {
    username: String,
    expiry: i64,
    signature: String,
}

impl Token {
    fn decode(cookie: &str) -> Option<Token> {
        let text = cookies::decode_base64(cookie)?;
        let parts: Vec<&str> = text.split(':').collect();
        let (username, expiry, signature) = match parts[..] {
            [username, expiry, signature] | [username, expiry, ALGORITHM, signature] => (username, expiry, signature),
            _ => return None,
        };
        let username = percent_decode_str(&username.replace('+', " "))
            .decode_utf8()
            .ok()?
            .into_owned();
        Some(Token {
            username,
            expiry: expiry.parse().ok()?,
            signature: signature.to_string(),
        })
    }

    fn is_signed_for(&self, user: &KomgaUser, key: &str) -> bool {
        // the original server signs the name of the user, and not the one of the token
        let expected = signature(&user.email, self.expiry, &user.password, key);
        verify_slices_are_equal(expected.as_bytes(), self.signature.as_bytes()).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "0123456789abcdef";

    #[test]
    fn tokens_are_only_valid_for_the_same_user_password_and_key() {
        let user = KomgaUser::new("ünï+a@example.org", "hash");
        let cookie = encode(&user, 1_829_735_419_930, KEY);
        assert!(!cookie.contains('='));
        let text = String::from_utf8(BASE64_STANDARD_NO_PAD.decode(&cookie).unwrap()).unwrap();
        assert!(text.starts_with("%C3%BCn%C3%AF%2Ba%40example.org:1829735419930:SHA256:"));

        let token = Token::decode(&cookie).unwrap();
        assert_eq!(
            (token.username.as_str(), token.expiry),
            (user.email.as_str(), 1_829_735_419_930)
        );
        assert!(token.is_signed_for(&user, KEY));
        assert!(!token.is_signed_for(&user, "other"));
        for (email, password) in [("ünï+a@example.org", "changed"), ("b@example.org", "hash")] {
            assert!(!token.is_signed_for(&KomgaUser::new(email, password), KEY));
        }
        let later = Token {
            expiry: token.expiry + 1,
            ..token
        };
        assert!(!later.is_signed_for(&user, KEY));
    }

    #[test]
    fn invalid_tokens() {
        let encoded = |text: &str| BASE64_STANDARD_NO_PAD.encode(text);
        for cookie in [
            "",
            "zz",
            "é",
            &encoded("a:b"),
            &encoded("a:b:c"),
            &encoded("a:1:MD5:c"),
            &encoded("%ff:1:c"),
        ] {
            assert!(Token::decode(cookie).is_none(), "{cookie}");
        }
        assert!(Token::decode(&encoded("a:1:c")).is_some());
    }
}
