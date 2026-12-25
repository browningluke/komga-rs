//! Login with OAuth2 and OpenID Connect. Ports the package `infrastructure.security.oauth2`, and what it uses from Spring
//! Security: the authorization code flow, with the same requests, checks, and error codes.
use super::params::Params;
use super::request::Values;
use crate::state::AppState;
use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use base64::Engine;
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE, BASE64_URL_SAFE_NO_PAD};
use chrono::Utc;
use komga_core::config::{OAuth2Client, OAuth2Provider, OAuth2Registration};
use komga_core::model::KomgaUser;
use komga_core::{Error, Result};
use komga_db::dao::komga_user;
use komga_service::session_repository::AuthorizationRequest;
use percent_encoding::{AsciiSet, CONTROLS, NON_ALPHANUMERIC, utf8_percent_encode};
use rand::distr::{Alphanumeric, SampleString};
use rand::{Rng, rng};
use reqwest::RequestBuilder;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::fmt::Display;
use tokio::sync::OnceCell;

/// Difference allowed between the clocks, in seconds.
const CLOCK_SKEW: f64 = 60.0;
const DEFAULT_REDIRECT_URI: &str = "{baseUrl}/{action}/oauth2/code/{registrationId}";

type Claims = Map<String, Value>;

/// The code is shown on the login page. The details are only for the log.
#[derive(Debug, thiserror::Error)]
#[error("[{code}] {details}")]
pub struct OAuth2Error {
    code: String,
    details: String,
}

impl OAuth2Error {
    pub fn new(code: impl Into<String>, details: impl Display) -> Self {
        OAuth2Error {
            code: code.into(),
            details: details.to_string(),
        }
    }

    /// The code can come from the client, and is used in a URL.
    pub fn encoded_code(&self) -> String {
        let code: String = self.code.chars().take(200).collect();
        const SAFE: &AsciiSet = &NON_ALPHANUMERIC.remove(b'_').remove(b'-').remove(b'.');
        utf8_percent_encode(&code, SAFE).to_string()
    }
}

impl From<Error> for OAuth2Error {
    fn from(error: Error) -> Self {
        OAuth2Error::new("server_error", error)
    }
}

/// `spring.security.oauth2.client`
#[derive(Default)]
pub struct ClientRegistrations(Vec<ClientRegistration>);

pub struct ClientRegistration {
    pub registration_id: String,
    pub client_name: String,
    client_id: String,
    client_secret: String,
    authentication_method: AuthenticationMethod,
    redirect_uri: String,
    scopes: Vec<String>,
    /// Without what comes from the discovery.
    provider: OAuth2Provider,
    discovered: OnceCell<OAuth2Provider>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum AuthenticationMethod {
    ClientSecretBasic,
    ClientSecretPost,
    /// Public clients, which use PKCE.
    None,
}

/// The values of `CommonOAuth2Provider`: the name, the scopes, and the provider.
fn common_provider(id: &str) -> Option<(&'static str, &'static [&'static str], OAuth2Provider)> {
    let provider = |uris: [&str; 3], user_name_attribute: &str| OAuth2Provider {
        authorization_uri: Some(uris[0].into()),
        token_uri: Some(uris[1].into()),
        user_info_uri: Some(uris[2].into()),
        user_name_attribute: Some(user_name_attribute.into()),
        ..OAuth2Provider::default()
    };
    Some(match id {
        "google" => {
            let uris = [
                "https://accounts.google.com/o/oauth2/v2/auth",
                "https://www.googleapis.com/oauth2/v4/token",
                "https://www.googleapis.com/oauth2/v3/userinfo",
            ];
            let google = OAuth2Provider {
                jwk_set_uri: Some("https://www.googleapis.com/oauth2/v3/certs".into()),
                issuer_uri: Some("https://accounts.google.com".into()),
                ..provider(uris, "sub")
            };
            ("Google", &["openid", "profile", "email"], google)
        }
        "github" => {
            let uris = [
                "https://github.com/login/oauth/authorize",
                "https://github.com/login/oauth/access_token",
                "https://api.github.com/user",
            ];
            ("GitHub", &["read:user"], provider(uris, "id"))
        }
        "facebook" => {
            let uris = [
                "https://www.facebook.com/v2.8/dialog/oauth",
                "https://graph.facebook.com/v2.8/oauth/access_token",
                "https://graph.facebook.com/me?fields=id,name,email",
            ];
            ("Facebook", &["public_profile", "email"], provider(uris, "id"))
        }
        "okta" => {
            let okta = OAuth2Provider {
                user_name_attribute: Some("sub".into()),
                ..OAuth2Provider::default()
            };
            ("Okta", &["openid", "profile", "email"], okta)
        }
        _ => return None,
    })
}

/// The values of `first`, or else the ones of `second`.
fn merge(first: &OAuth2Provider, second: &OAuth2Provider) -> OAuth2Provider {
    macro_rules! merge {
        ($($field:ident),*) => {
            OAuth2Provider { $($field: first.$field.clone().or_else(|| second.$field.clone())),* }
        };
    }
    merge!(
        authorization_uri,
        token_uri,
        user_info_uri,
        user_info_authentication_method,
        user_name_attribute,
        jwk_set_uri,
        issuer_uri
    )
}

impl ClientRegistrations {
    /// The error is for a mistake in the configuration.
    pub fn new(config: &OAuth2Client) -> Result<Self> {
        let registrations = config.registration.iter();
        let registrations = registrations.map(|(id, r)| ClientRegistration::new(id, r, config));
        Ok(ClientRegistrations(registrations.collect::<Result<_>>()?))
    }

    pub fn is_enabled(&self) -> bool {
        !self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &ClientRegistration> {
        self.0.iter()
    }

    pub fn find(&self, registration_id: &str) -> Option<&ClientRegistration> {
        self.0.iter().find(|r| r.registration_id == registration_id)
    }
}

impl ClientRegistration {
    fn new(id: &str, registration: &OAuth2Registration, config: &OAuth2Client) -> Result<Self> {
        let invalid = |reason: String| Error::Configuration(format!("OAuth2 client registration '{id}': {reason}"));
        let provider_id = registration.provider.as_deref().unwrap_or(id);
        let configured = config.provider.get(provider_id);
        let common = common_provider(&provider_id.to_lowercase());
        if configured.is_none() && common.is_none() {
            return Err(invalid(format!("unknown provider '{provider_id}'")));
        }
        let configured = configured.cloned().unwrap_or_default();
        // with an issuer, the common values are not used
        let common = common.filter(|_| configured.issuer_uri.is_none());
        let default_method = match &common {
            Some(("Facebook", ..)) => AuthenticationMethod::ClientSecretPost,
            _ => AuthenticationMethod::ClientSecretBasic,
        };
        let authentication_method = match registration.client_authentication_method.as_deref() {
            None => default_method,
            Some("client_secret_basic") => AuthenticationMethod::ClientSecretBasic,
            Some("client_secret_post") => AuthenticationMethod::ClientSecretPost,
            Some("none") => AuthenticationMethod::None,
            Some(method) => {
                return Err(invalid(format!(
                    "client-authentication-method '{method}' is not supported"
                )));
            }
        };
        if let Some(grant) = &registration.authorization_grant_type
            && grant != "authorization_code"
        {
            return Err(invalid(format!("authorization-grant-type '{grant}' is not supported")));
        }
        let (name, scopes, provider) = match common {
            Some((name, scopes, provider)) => (name.to_string(), scopes, merge(&configured, &provider)),
            None => {
                let name = configured.issuer_uri.clone().unwrap_or_else(|| id.to_string());
                (name, &[][..], configured.clone())
            }
        };
        if configured.issuer_uri.is_none() && (provider.authorization_uri.is_none() || provider.token_uri.is_none()) {
            return Err(invalid(
                "the provider needs authorization-uri and token-uri, or issuer-uri".into(),
            ));
        }
        let default_scopes = || scopes.iter().map(|s| s.to_string()).collect();
        Ok(ClientRegistration {
            registration_id: id.to_string(),
            client_name: registration.client_name.clone().unwrap_or(name),
            client_id: registration.client_id.clone(),
            client_secret: registration.client_secret.clone().unwrap_or_default(),
            authentication_method,
            redirect_uri: registration
                .redirect_uri
                .clone()
                .unwrap_or_else(|| DEFAULT_REDIRECT_URI.into()),
            scopes: registration.scope.clone().unwrap_or_else(default_scopes),
            // the issuer of a common provider doesn't need a discovery
            discovered: match configured.issuer_uri {
                Some(_) => OnceCell::new(),
                None => OnceCell::new_with(Some(provider.clone())),
            },
            provider,
        })
    }

    fn is_oidc(&self) -> bool {
        self.scopes.iter().any(|s| s == "openid")
    }

    /// The discovery is done at the first login, so that the server starts even if the provider is not available.
    async fn provider(&self, http: &reqwest::Client) -> Result<&OAuth2Provider, OAuth2Error> {
        let issuer = self.provider.issuer_uri.as_deref().unwrap_or_default();
        let discover = async {
            let discovered = discover(http, issuer).await?;
            Ok(merge(&self.provider, &discovered))
        };
        self.discovered.get_or_try_init(|| discover).await
    }

    /// Ports the templates of `redirect-uri`.
    fn redirect_uri(&self, info: &Values) -> String {
        let port = info.port.map(|p| format!(":{p}")).unwrap_or_default();
        [
            ("{baseUrl}", info.base_url().as_str()),
            ("{baseScheme}", &info.scheme),
            ("{baseHost}", &info.host),
            ("{basePort}", &port),
            ("{basePath}", &info.context_path),
            ("{action}", "login"),
            ("{registrationId}", &self.registration_id),
        ]
        .iter()
        .fold(self.redirect_uri.clone(), |uri, (name, value)| uri.replace(name, value))
    }
}

/// Reads the metadata of the provider, at one of the 3 places where it can be.
async fn discover(http: &reqwest::Client, issuer: &str) -> Result<OAuth2Provider, OAuth2Error> {
    let error = |details: String| OAuth2Error::new("invalid_provider_configuration", details);
    let base = issuer.trim_end_matches('/');
    let url: reqwest::Url = base.parse().map_err(|e| error(format!("invalid issuer-uri: {e}")))?;
    let origin = url.origin().ascii_serialization();
    let path = url.path().trim_end_matches('/');
    let mut locations = vec![
        format!("{base}/.well-known/openid-configuration"),
        format!("{origin}/.well-known/openid-configuration{path}"),
        format!("{origin}/.well-known/oauth-authorization-server{path}"),
    ];
    locations.dedup();
    for location in &locations {
        let Ok(metadata) = json(http.get(location)).await else {
            continue;
        };
        let get = |name: &str| metadata.get(name).and_then(Value::as_str).map(String::from);
        if get("issuer").as_deref() != Some(issuer) {
            return Err(error(format!("the issuer at {location} is not the one of issuer-uri")));
        }
        return Ok(OAuth2Provider {
            authorization_uri: get("authorization_endpoint"),
            token_uri: get("token_endpoint"),
            user_info_uri: get("userinfo_endpoint"),
            jwk_set_uri: get("jwks_uri"),
            user_name_attribute: Some("sub".into()),
            ..OAuth2Provider::default()
        });
    }
    Err(error(format!("no metadata found at {}", locations.join(", "))))
}

/// An object, from a successful response.
async fn json(request: RequestBuilder) -> Result<Claims, String> {
    let response = request.header("accept", "application/json").send().await;
    let response = response.and_then(|r| r.error_for_status());
    // URLs can have secrets
    let error = |e: reqwest::Error| e.without_url().to_string();
    response.map_err(error)?.json().await.map_err(error)
}

fn random_text<const N: usize>(engine: &impl Engine) -> String {
    let mut bytes = [0u8; N];
    rng().fill_bytes(&mut bytes);
    engine.encode(bytes)
}

/// What identity providers get instead of the value, for the nonce and PKCE.
fn hash(value: &str) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(value))
}

/// Returns the URL where the user can log in, and what has to be kept until the user is back.
pub async fn authorization_request(
    state: &AppState,
    registration: &ClientRegistration,
    info: &Values,
) -> Result<(String, AuthorizationRequest), OAuth2Error> {
    /// The same characters as `UriComponentsBuilder`, except `+` which has two meanings.
    const QUERY: &AsciiSet = &CONTROLS
        .add(b' ')
        .add(b'"')
        .add(b'#')
        .add(b'%')
        .add(b'&')
        .add(b'+')
        .add(b'<')
        .add(b'=')
        .add(b'>')
        .add(b'[')
        .add(b'\\')
        .add(b']')
        .add(b'^')
        .add(b'`')
        .add(b'{')
        .add(b'|')
        .add(b'}');
    let provider = registration.provider(&state.http).await?;
    let missing = || OAuth2Error::new("invalid_provider_configuration", "authorization-uri is missing");
    let uri = provider.authorization_uri.as_deref().ok_or_else(missing)?;
    let is_public = registration.authentication_method == AuthenticationMethod::None;
    let request = AuthorizationRequest {
        registration_id: registration.registration_id.clone(),
        redirect_uri: registration.redirect_uri(info),
        state: random_text::<32>(&BASE64_URL_SAFE),
        nonce: registration
            .is_oidc()
            .then(|| random_text::<96>(&BASE64_URL_SAFE_NO_PAD)),
        code_verifier: is_public.then(|| random_text::<96>(&BASE64_URL_SAFE_NO_PAD)),
    };
    let mut parameters = vec![
        ("response_type", "code".to_string()),
        ("client_id", registration.client_id.clone()),
    ];
    if !registration.scopes.is_empty() {
        parameters.push(("scope", registration.scopes.join(" ")));
    }
    parameters.push(("state", request.state.clone()));
    parameters.push(("redirect_uri", request.redirect_uri.clone()));
    if let Some(nonce) = &request.nonce {
        parameters.push(("nonce", hash(nonce)));
    }
    if let Some(code_verifier) = &request.code_verifier {
        parameters.push(("code_challenge", hash(code_verifier)));
        parameters.push(("code_challenge_method", "S256".into()));
    }
    let query: Vec<String> = parameters
        .iter()
        .map(|(name, value)| format!("{name}={}", utf8_percent_encode(value, QUERY)))
        .collect();
    let separator = if uri.contains('?') { '&' } else { '?' };
    Ok((format!("{uri}{separator}{}", query.join("&")), request))
}

/// What the browser brings back from the provider.
pub struct AuthorizationResponse {
    pub state: String,
    /// The code, or an error.
    result: Result<String, String>,
}

impl AuthorizationResponse {
    pub fn parse(params: &Params) -> Result<Self, OAuth2Error> {
        let get = |name: &str| params.first(name).filter(|v| !v.trim().is_empty()).map(String::from);
        let result = match (get("code"), get("error")) {
            (Some(code), _) => Ok(code),
            (None, Some(error)) => Err(error),
            (None, None) => return Err(OAuth2Error::new("invalid_request", "code is missing")),
        };
        match get("state") {
            Some(state) => Ok(AuthorizationResponse { state, result }),
            None => Err(OAuth2Error::new("invalid_request", "state is missing")),
        }
    }
}

/// Finds the user at the provider, and then here.
pub async fn login(
    state: &AppState,
    registration: &ClientRegistration,
    request: &AuthorizationRequest,
    response: AuthorizationResponse,
) -> Result<KomgaUser, OAuth2Error> {
    let code = response
        .result
        .map_err(|code| OAuth2Error::new(code, "refused by the provider"))?;
    let provider = registration.provider(&state.http).await?;
    let token = fetch_token(state, registration, provider, request, &code).await?;
    let email = if registration.is_oidc() {
        let id_token = token.get("id_token").and_then(Value::as_str);
        let id_token = id_token.ok_or_else(|| OAuth2Error::new("invalid_id_token", "there is none"))?;
        let claims = verify_id_token(&state.http, registration, provider, id_token).await?;
        check_nonce(request, &claims)?;
        let user_info = match &provider.user_info_uri {
            Some(uri) => fetch_user_info(&state.http, provider, uri, access_token(&token)?).await?,
            None => claims.clone(),
        };
        if user_info.get("sub") != claims.get("sub") {
            return Err(OAuth2Error::new(
                "invalid_user_info_response",
                "it's for another subject",
            ));
        }
        // the ID token is signed, so it wins
        let mut all = user_info;
        all.extend(claims);
        oidc_email(&all, state.config.komga.oidc_email_verification)?
    } else {
        let user_info = fetch_oauth2_user(&state.http, registration, provider, access_token(&token)?).await?;
        let email = text(&user_info, "email");
        email.ok_or_else(|| OAuth2Error::new("ERR_1024", "the provider gave no email"))?
    };

    if let Some(user) = find_user(state, &email).await? {
        return Ok(user);
    }
    if !state.config.komga.oauth2_account_creation {
        return Err(OAuth2Error::new("ERR_1025", format!("no user with the email {email}")));
    }
    tracing::info!("Creating new user from OAuth2 login: {email}");
    let password = Alphanumeric.sample_string(&mut rng(), 12);
    Ok(state
        .user_lifecycle
        .create_user(KomgaUser::new(email, password))
        .await?)
}

async fn find_user(state: &AppState, email: &str) -> Result<Option<KomgaUser>> {
    let mut c = state.db.read().await?;
    Ok(komga_user::find_by_email_ignore_case_or_null(&mut c, email).await?)
}

/// A text which is not blank.
fn text(claims: &Claims, name: &str) -> Option<String> {
    let value = claims.get(name).and_then(Value::as_str);
    value.filter(|v| !v.trim().is_empty()).map(String::from)
}

fn oidc_email(claims: &Claims, must_be_verified: bool) -> Result<String, OAuth2Error> {
    let email = text(claims, "email");
    let email = email.ok_or_else(|| OAuth2Error::new("ERR_1028", "the provider gave no email"))?;
    let is_verified = match claims.get("email_verified") {
        None | Some(Value::Null) => None,
        Some(Value::String(value)) => Some(value.eq_ignore_ascii_case("true")),
        Some(value) => Some(*value == Value::Bool(true)),
    };
    match is_verified {
        None if must_be_verified => Err(OAuth2Error::new("ERR_1027", "email_verified is missing")),
        Some(false) if must_be_verified => Err(OAuth2Error::new("ERR_1026", "the email is not verified")),
        _ => Ok(email),
    }
}

fn access_token(token: &Claims) -> Result<&str, OAuth2Error> {
    let value = token.get("access_token").and_then(Value::as_str);
    value.ok_or_else(|| OAuth2Error::new("invalid_token_response", "access_token is missing"))
}

/// Exchanges the code.
async fn fetch_token(
    state: &AppState,
    registration: &ClientRegistration,
    provider: &OAuth2Provider,
    request: &AuthorizationRequest,
    code: &str,
) -> Result<Claims, OAuth2Error> {
    let error = |details: String| OAuth2Error::new("invalid_token_response", details);
    let uri = provider.token_uri.as_deref();
    let uri = uri.ok_or_else(|| error("token-uri is missing".into()))?;
    let (id, secret) = (registration.client_id.as_str(), registration.client_secret.as_str());
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", &request.redirect_uri),
    ];
    let mut post = state.http.post(uri).header("accept", "application/json");
    match registration.authentication_method {
        AuthenticationMethod::ClientSecretBasic => {
            // encoded twice, see section 2.3.1 of RFC 6749
            let credentials = format!("{}:{}", form_encode(id), form_encode(secret));
            post = post.header(
                "authorization",
                format!("Basic {}", BASE64_STANDARD.encode(credentials)),
            );
        }
        AuthenticationMethod::ClientSecretPost => form.extend([("client_id", id), ("client_secret", secret)]),
        AuthenticationMethod::None => form.push(("client_id", id)),
    }
    if let Some(code_verifier) = &request.code_verifier {
        form.push(("code_verifier", code_verifier));
    }
    let body: Vec<String> = form
        .iter()
        .map(|(name, value)| format!("{name}={}", form_encode(value)))
        .collect();
    let post = post
        .header("content-type", "application/x-www-form-urlencoded;charset=UTF-8")
        .body(body.join("&"));
    let response = post.send().await.map_err(|e| error(e.without_url().to_string()))?;
    let status = response.status();
    let token: Claims = response.json().await.unwrap_or_default();
    if !status.is_success() {
        let code = text(&token, "error").unwrap_or_else(|| "invalid_token_response".into());
        return Err(OAuth2Error::new(
            code,
            format!("the token was refused with status {status}"),
        ));
    }
    let is_bearer = text(&token, "token_type").is_some_and(|t| t.eq_ignore_ascii_case("bearer"));
    match is_bearer {
        true => Ok(token),
        false => Err(error("token_type must be Bearer".into())),
    }
}

/// Same as `java.net.URLEncoder`.
fn form_encode(value: &str) -> String {
    const SET: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'.')
        .remove(b'*')
        .remove(b'_')
        .remove(b'-')
        .remove(b' ');
    utf8_percent_encode(value, SET).to_string().replace(' ', "+")
}

async fn fetch_user_info(
    http: &reqwest::Client,
    provider: &OAuth2Provider,
    uri: &str,
    access_token: &str,
) -> Result<Claims, OAuth2Error> {
    let request = match provider.user_info_authentication_method.as_deref() {
        Some("form") => {
            let body = format!("access_token={}", form_encode(access_token));
            let post = http.post(uri).body(body);
            post.header("content-type", "application/x-www-form-urlencoded;charset=UTF-8")
        }
        _ => http.get(uri).bearer_auth(access_token),
    };
    let error = |e| OAuth2Error::new("invalid_user_info_response", e);
    json(request).await.map_err(error)
}

fn missing_setting(code: &str) -> OAuth2Error {
    OAuth2Error::new(code, "missing in the configuration of the provider")
}

/// Ports `DefaultOAuth2UserService` and `GithubOAuth2UserService.kt`.
async fn fetch_oauth2_user(
    http: &reqwest::Client,
    registration: &ClientRegistration,
    provider: &OAuth2Provider,
    access_token: &str,
) -> Result<Claims, OAuth2Error> {
    let uri = provider.user_info_uri.as_deref();
    let uri = uri.ok_or_else(|| missing_setting("missing_user_info_uri"))?;
    let name = provider.user_name_attribute.as_deref();
    let name = name.ok_or_else(|| missing_setting("missing_user_name_attribute"))?;
    let mut user = fetch_user_info(http, provider, uri, access_token).await?;
    if user.get(name).is_none_or(Value::is_null) {
        return Err(OAuth2Error::new(
            "invalid_user_info_response",
            format!("{name} is missing"),
        ));
    }
    let can_read_emails = registration.scopes.iter().any(|s| s == "user:email" || s == "user");
    let is_github = registration.registration_id.eq_ignore_ascii_case("github");
    if is_github && can_read_emails && text(&user, "email").is_none() {
        // the public profile doesn't always have it
        let emails = http.get(format!("{uri}/emails")).bearer_auth(access_token).send().await;
        let emails = match emails.and_then(|r| r.error_for_status()) {
            Ok(response) => response.json::<Vec<Claims>>().await,
            Err(e) => Err(e),
        };
        match emails {
            Ok(emails) => {
                let is_true = |e: &Claims, name: &str| e.get(name) == Some(&Value::Bool(true));
                let primary = emails.iter().find(|e| is_true(e, "verified") && is_true(e, "primary"));
                if let Some(email) = primary.and_then(|e| text(e, "email")) {
                    user.insert("email".into(), email.into());
                }
            }
            Err(e) => tracing::warn!("Could not retrieve emails: {}", e.without_url()),
        }
    }
    Ok(user)
}

async fn verify_id_token(
    http: &reqwest::Client,
    registration: &ClientRegistration,
    provider: &OAuth2Provider,
    token: &str,
) -> Result<Claims, OAuth2Error> {
    let uri = provider.jwk_set_uri.as_deref();
    let uri = uri.ok_or_else(|| missing_setting("missing_signature_verifier"))?;
    let invalid = |details: String| OAuth2Error::new("invalid_id_token", details);
    let keys = json(http.get(uri)).await.map_err(invalid)?;
    let claims = verify_signature(&keys, token).map_err(|e| invalid(e.into()))?;
    let issuer = provider.issuer_uri.as_deref();
    validate_claims(&claims, issuer, &registration.client_id, Utc::now().timestamp() as f64)
        .map_err(|e| invalid(e.into()))?;
    Ok(claims)
}

/// Only RS256 is accepted, which is the default of OpenID Connect and of the original server.
/// The algorithm must never be chosen by the token.
fn verify_signature(keys: &Claims, token: &str) -> Result<Claims, &'static str> {
    let parts: Vec<&str> = token.split('.').collect();
    let [header, payload, signature] = parts[..] else {
        return Err("it's not a signed JWT");
    };
    let decode = |part: &str| BASE64_URL_SAFE_NO_PAD.decode(part).map_err(|_| "it's not in base64");
    let object = |part: &str| serde_json::from_slice::<Claims>(&decode(part)?).map_err(|_| "it's not in JSON");
    let header_claims = object(header)?;
    let get = |claims: &Claims, name: &str| claims.get(name).and_then(Value::as_str).map(String::from);
    if get(&header_claims, "alg").as_deref() != Some("RS256") {
        return Err("the algorithm is not RS256");
    }
    if header_claims.contains_key("crit") {
        return Err("it has critical headers");
    }
    let id = get(&header_claims, "kid");
    let signature = decode(signature)?;
    let message = format!("{header}.{payload}");
    let keys = keys.get("keys").and_then(Value::as_array).ok_or("there are no keys")?;
    let is_signed_by = |key: &Value| {
        let key = key.as_object()?;
        let is_usable = get(key, "kty").as_deref() == Some("RSA")
            && get(key, "use").is_none_or(|u| u == "sig")
            && get(key, "alg").is_none_or(|a| a == "RS256")
            && (id.is_none() || get(key, "kid") == id);
        if !is_usable {
            return None;
        }
        let number = |name: &str| {
            let bytes = decode(&get(key, name)?).ok()?;
            let start = bytes.iter().position(|b| *b != 0)?;
            Some(bytes[start..].to_vec())
        };
        let key = RsaPublicKeyComponents {
            n: number("n")?,
            e: number("e")?,
        };
        key.verify(&RSA_PKCS1_2048_8192_SHA256, message.as_bytes(), &signature)
            .ok()
    };
    if !keys.iter().any(|key| is_signed_by(key).is_some()) {
        return Err("no key matches the signature");
    }
    object(payload)
}

/// Ports `OidcIdTokenValidator` and `JwtTimestampValidator`. `now` is in seconds.
fn validate_claims(claims: &Claims, issuer: Option<&str>, client_id: &str, now: f64) -> Result<(), &'static str> {
    let get = |name: &str| claims.get(name).filter(|v| !v.is_null());
    let actual_issuer = text(claims, "iss").ok_or("iss is missing")?;
    if issuer.is_some_and(|issuer| issuer != actual_issuer) {
        return Err("iss is not the one of the provider");
    }
    text(claims, "sub").ok_or("sub is missing")?;
    let audience: Vec<&str> = match get("aud") {
        Some(Value::String(audience)) => vec![audience],
        Some(Value::Array(audience)) => audience.iter().filter_map(Value::as_str).collect(),
        _ => vec![],
    };
    if !audience.contains(&client_id) {
        return Err("aud is not this client");
    }
    match get("azp") {
        Some(azp) if azp != client_id => return Err("azp is not this client"),
        None if audience.len() > 1 => return Err("azp is missing"),
        _ => {}
    }
    let time = |name: &str| get(name).and_then(Value::as_f64);
    if time("exp").ok_or("exp is missing")? < now - CLOCK_SKEW {
        return Err("it's expired");
    }
    if time("iat").ok_or("iat is missing")? > now + CLOCK_SKEW {
        return Err("iat is in the future");
    }
    match get("nbf").map(|_| time("nbf")) {
        Some(None) => Err("nbf is invalid"),
        Some(Some(nbf)) if nbf > now + CLOCK_SKEW => Err("nbf is in the future"),
        _ => Ok(()),
    }
}

/// The ID token must be for the login started by this browser.
fn check_nonce(request: &AuthorizationRequest, claims: &Claims) -> Result<(), OAuth2Error> {
    let expected = request.nonce.as_deref().map(hash);
    match expected.is_some() && text(claims, "nonce") == expected {
        true => Ok(()),
        false => Err(OAuth2Error::new("invalid_nonce", "nonce is not the expected one")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn object(value: Value) -> Claims {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn claims_are_validated() {
        let validate = |changes: Value| {
            let mut claims = object(json!({"iss": "i", "sub": "s", "aud": "c", "exp": 2000, "iat": 1000}));
            claims.extend(object(changes));
            validate_claims(&claims, Some("i"), "c", 1500.0).is_ok()
        };
        for valid in [
            json!({}),
            json!({"aud": ["c"]}),
            json!({"aud": ["c", "d"], "azp": "c"}),
            json!({"exp": 1441}),
            json!({"iat": 1559}),
            json!({"nbf": 1559.5}),
        ] {
            assert!(validate(valid.clone()), "{valid}");
        }
        for invalid in [
            json!({"iss": "j"}),
            json!({"iss": null}),
            json!({"sub": null}),
            json!({"aud": "d"}),
            json!({"aud": null}),
            json!({"aud": ["c", "d"]}),
            json!({"azp": "d"}),
            json!({"azp": 1}),
            json!({"exp": 1439}),
            json!({"exp": null}),
            json!({"exp": "2000"}),
            json!({"iat": 1561}),
            json!({"iat": null}),
            json!({"nbf": 1561}),
            json!({"nbf": "1"}),
        ] {
            assert!(!validate(invalid.clone()), "{invalid}");
        }
    }

    #[test]
    fn emails_have_to_be_verified() {
        let check = |claims: Value, must_be_verified| match oidc_email(&object(claims), must_be_verified) {
            Ok(email) => email,
            Err(e) => e.encoded_code(),
        };
        assert_eq!(check(json!({"email": "a@b.c", "email_verified": true}), true), "a@b.c");
        assert_eq!(
            check(json!({"email": "a@b.c", "email_verified": "true"}), true),
            "a@b.c"
        );
        for value in [json!(false), json!("false"), json!(1), json!("yes")] {
            let claims = json!({"email": "a@b.c", "email_verified": value});
            assert_eq!(check(claims.clone(), true), "ERR_1026");
            assert_eq!(check(claims, false), "a@b.c");
        }
        assert_eq!(check(json!({"email": "a@b.c"}), true), "ERR_1027");
        assert_eq!(check(json!({"email": "a@b.c"}), false), "a@b.c");
        for email in [json!(null), json!(""), json!(5)] {
            assert_eq!(
                check(json!({"email": email, "email_verified": true}), false),
                "ERR_1028"
            );
        }
    }

    #[test]
    fn registrations_use_the_known_providers() {
        let registration = OAuth2Registration {
            client_id: "c".into(),
            ..OAuth2Registration::default()
        };
        let config = |id: &str, registration: &OAuth2Registration, provider: OAuth2Provider| OAuth2Client {
            registration: [(id.to_string(), registration.clone())].into(),
            provider: match provider.token_uri.is_some() || provider.issuer_uri.is_some() {
                true => [(id.to_string(), provider)].into(),
                false => Default::default(),
            },
        };
        let new = |id: &str, r: &OAuth2Registration, p| ClientRegistrations::new(&config(id, r, p));
        for (id, name, scopes, is_oidc) in [
            ("google", "Google", 3, true),
            ("github", "GitHub", 1, false),
            ("facebook", "Facebook", 2, false),
        ] {
            let registrations = new(id, &registration, OAuth2Provider::default()).unwrap();
            let found = registrations.find(id).unwrap();
            assert_eq!((found.client_name.as_str(), found.scopes.len()), (name, scopes));
            assert_eq!(found.is_oidc(), is_oidc);
            assert!(found.discovered.initialized());
        }
        let issuer = OAuth2Provider {
            issuer_uri: Some("https://i".into()),
            ..OAuth2Provider::default()
        };
        let registrations = new("okta", &registration, issuer).unwrap();
        let okta = registrations.find("okta").unwrap();
        assert_eq!(okta.client_name, "https://i");
        assert!(!okta.discovered.initialized());

        assert!(new("okta", &registration, OAuth2Provider::default()).is_err());
        assert!(new("unknown", &registration, OAuth2Provider::default()).is_err());
        let invalid = OAuth2Registration {
            client_authentication_method: Some("private_key_jwt".into()),
            ..registration
        };
        assert!(new("google", &invalid, OAuth2Provider::default()).is_err());
    }

    #[test]
    fn error_codes_are_safe_in_urls() {
        let error = OAuth2Error::new("a b&c=<d>\r\n", "");
        assert_eq!(error.encoded_code(), "a%20b%26c%3D%3Cd%3E%0D%0A");
        assert_eq!(OAuth2Error::new("ERR_1024", "").encoded_code(), "ERR_1024");
        assert_eq!(form_encode("se cret:+"), "se+cret%3A%2B");
    }
}
