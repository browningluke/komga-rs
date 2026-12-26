//! Finds the user of a request. Ports the filters configured by `SecurityConfiguration.kt`, `LoginListener.kt`, and the
//! packages `infrastructure.security.apikey` and `infrastructure.session`.
//!
//! - Passwords, remember-me cookies, and OAuth2 create a session. API keys don't.
//! - The id of the session is in a cookie, or in the header `X-Auth-Token` for requests which have this header.
//! - The original server also creates sessions for refused requests without a user. Clients get the same cookie here, but
//!   nothing is stored: otherwise anyone could fill the database.
use super::cookies;
use super::error::ApiError;
use super::filters::{BeforeHandler, SESSION_HEADER};
use super::json::read_body;
use super::oauth2::{self, AuthorizationResponse, OAuth2Error};
use super::params::Params;
use super::remember_me;
use super::request::RequestInfo;
use super::security::{
    AnonymousRefused, FilterChain, KomgaPrincipal, accepts_api_response, basic_entry_point, is_page_remembered,
    is_script, redirect,
};
use crate::state::AppState;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures::future::BoxFuture;
use komga_core::Result;
use komga_core::model::{AuthenticationActivity, KomgaUser, now};
use komga_db::dao::komga_user;
use komga_media::hash::compute_hash;
use komga_service::password_encoder::encode_token;
use komga_service::session_repository::{Session, SessionAttributes, SessionRepository};
use std::sync::Arc;
use std::time::Duration;

const BAD_CREDENTIALS: &str = "Bad credentials";
/// The message of Spring Security.
const EXPIRED: &str = "This session has been expired (possibly due to multiple concurrent logins being attempted as the \
                       same user).";
/// Characters of a value from the client which are kept in the activity. Anyone can fail to log in.
const MAX_ACTIVITY_TEXT: usize = 512;
/// More session cookies than that are not tried.
const MAX_SESSION_IDS: usize = 4;

/// In the extensions of the request: the id of the session, if there is one.
#[derive(Clone)]
pub struct CurrentSession(pub String);

pub async fn authenticate(State(state): State<AppState>, info: RequestInfo, request: Request, next: Next) -> Response {
    let Some(chain) = FilterChain::of(request.uri().path(), &state.config.management.base_path) else {
        return next.run(request).await;
    };
    let mut login = Login::new(&state, info, &request);
    // boxed, because it is large and would be part of the future of every request
    let result: BoxFuture<Result<Response>> = match chain {
        FilterChain::Main => Box::pin(login.main(request, next)),
        FilterChain::Kobo | FilterChain::Kosync => Box::pin(login.devices(chain, request, next)),
    };
    let result = result.await;
    let mut response = result.unwrap_or_else(|e| ApiError::from(e).before_handler().into_response());
    login.finish(&mut response);
    response
}

/// The state of one request.
struct Login<'a> {
    state: &'a AppState,
    info: RequestInfo,
    path: String,
    query: Params,
    headers: HeaderMap,
    session: Option<Session>,
    principal: Option<KomgaPrincipal>,
    /// Added to the response.
    cookies: Vec<HeaderValue>,
    /// The value of `X-Auth-Token` in the response.
    token: Option<String>,
}

impl<'a> Login<'a> {
    fn new(state: &'a AppState, info: RequestInfo, request: &Request) -> Self {
        Login {
            state,
            info,
            path: request.uri().path().to_string(),
            query: Params::parse(request.uri().query().unwrap_or_default(), false),
            headers: request.headers().clone(),
            session: None,
            principal: None,
            cookies: vec![],
            token: None,
        }
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    async fn main(&mut self, request: Request, next: Next) -> Result<Response> {
        self.load_session().await?;
        let has_logout = matches!(
            *request.method(),
            Method::GET | Method::POST | Method::PUT | Method::DELETE
        );
        if self.path == "/api/logout" && has_logout {
            self.logout().await?;
            let is_api = is_script(&self.headers) || accepts_api_response(&self.headers);
            return Ok(match is_api {
                true => before_handler(StatusCode::NO_CONTENT),
                false => redirect(&format!("{}/login?logout", self.info.base_url())),
            });
        }
        if self.state.oauth2.is_enabled() {
            let registration = segment(&self.path, "/oauth2/authorization/").filter(|id| !id.is_empty());
            if let Some(registration_id) = registration.map(String::from) {
                return self.start_oauth2(&registration_id).await;
            }
            if segment(&self.path, "/login/oauth2/code/").is_some() {
                return self.finish_oauth2(request).await;
            }
        }
        if self.session.as_ref().is_some_and(|s| s.attributes.expired) {
            self.logout().await?;
            return Ok(before_handler((StatusCode::OK, EXPIRED)));
        }
        self.load_principal().await?;

        let mut is_new_login = false;
        if let Some(credentials) = self.basic_credentials() {
            // the password is not checked again when the session has the same user
            let session_name = self.principal.as_ref().map(|p| p.user.email.as_str());
            let name = credentials.as_ref().map(|(name, _)| name.as_str());
            if name.is_none() || name != session_name {
                if let Some((name, password)) = &credentials {
                    let limit = &self.state.login_limit;
                    if let Err(wait) = limit.attempt(name, &self.info.nearest_address, password) {
                        return Ok(too_many_logins(wait));
                    }
                }
                let Some(user) = self.check_password(credentials).await? else {
                    self.cancel_remember_me();
                    return Ok(basic_entry_point(&self.headers));
                };
                if self.is_remember_me_requested() {
                    self.cookies.push(remember_me::cookie(self.state, &self.info, &user));
                }
                self.principal = Some(KomgaPrincipal::new(user));
                is_new_login = true;
            }
        }
        let mut is_refused = false;
        if let Some(key) = self.header("X-API-Key").map(String::from) {
            is_new_login = false;
            is_refused = !self.check_api_key(&key).await?;
        } else if self.principal.is_none() {
            is_new_login = self.auto_login().await?;
        }
        // a session keeps the user who created it, even if a request also has the password of someone else
        if is_new_login && self.session.as_ref().is_none_or(|s| s.user_id.is_none()) {
            let user_id = self.principal.as_ref().map(|p| p.user.id.clone());
            self.new_session(user_id.as_deref()).await?;
        }
        let mut response = self.run(request, next).await;
        if is_refused && response.status() == StatusCode::OK {
            // public paths still answer, but the client has to know that the key is wrong
            *response.status_mut() = StatusCode::UNAUTHORIZED;
        }
        Ok(response)
    }

    /// Kobo has the API key in the path, and KOReader in the header for the name of the user.
    async fn devices(&mut self, chain: FilterChain, request: Request, next: Next) -> Result<Response> {
        self.load_session().await?;
        if self.session.as_ref().is_some_and(|s| !s.attributes.expired) {
            self.load_principal().await?;
        }
        let key = match chain {
            FilterChain::Kobo => kobo_api_key(&self.path).map(String::from),
            _ => self.header("X-Auth-User").map(String::from),
        };
        if let Some(key) = key {
            self.check_api_key(&key).await?;
        }
        Ok(self.run(request, next).await)
    }

    async fn run(&mut self, mut request: Request, next: Next) -> Response {
        if let Some(principal) = &self.principal {
            request.extensions_mut().insert(principal.clone());
        }
        if let Some(session) = &self.session {
            request.extensions_mut().insert(CurrentSession(session.id.clone()));
        }
        let response = next.run(request).await;
        if response.extensions().get::<AnonymousRefused>().is_some() && is_page_remembered(&self.path, &self.headers) {
            self.send_unknown_session();
        }
        response
    }

    fn finish(self, response: &mut Response) {
        for cookie in self.cookies {
            response.headers_mut().append(header::SET_COOKIE, cookie);
        }
        if let Some(token) = self.token.and_then(|t| HeaderValue::try_from(t).ok()) {
            response.headers_mut().insert(SESSION_HEADER, token);
        }
    }

    async fn load_session(&mut self) -> Result<()> {
        let ids: Vec<String> = match self.headers.get(SESSION_HEADER) {
            Some(id) => id.to_str().map(String::from).into_iter().collect(),
            None => cookies::session_ids(&self.headers, &self.state.config.server.session_cookie),
        };
        for (i, id) in ids.iter().enumerate().take(MAX_SESSION_IDS) {
            if let Some(session) = self.state.sessions.find_by_id_or_null(id).await? {
                self.session = Some(session);
                if i > 0 {
                    self.send_session(Some(id));
                }
                return Ok(());
            }
        }
        Ok(())
    }

    async fn load_principal(&mut self) -> Result<()> {
        let Some(user_id) = self.session.as_ref().and_then(|s| s.user_id.as_ref()) else {
            return Ok(());
        };
        let user = komga_user::find_by_id_or_null(&mut self.state.db.read().await?, user_id).await?;
        match user {
            Some(user) => self.principal = Some(KomgaPrincipal::new(user)),
            // deleted by the other server
            None => self.session = None,
        }
        Ok(())
    }

    /// Ports `SmartHttpSessionIdResolver.kt`. `None` removes the session of the client.
    fn send_session(&mut self, id: Option<&str>) {
        if self.headers.contains_key(SESSION_HEADER) {
            self.token = Some(id.unwrap_or_default().to_string());
        } else {
            let config = &self.state.config.server.session_cookie;
            self.cookies.push(cookies::session(config, &self.info, id));
        }
    }

    /// The id always changes at login, so that nobody can choose the one of someone else.
    async fn new_session(&mut self, user_id: Option<&str>) -> Result<()> {
        let sessions = &self.state.sessions;
        let session = sessions
            .replace(self.session.as_ref(), user_id, SessionAttributes::default())
            .await?;
        self.send_session(Some(&session.id));
        self.session = Some(session);
        Ok(())
    }

    /// Same answer as the original server, without storing anything.
    fn send_unknown_session(&mut self) {
        if self.session.is_none() {
            self.send_session(Some(&SessionRepository::new_id()));
        }
    }

    async fn logout(&mut self) -> Result<()> {
        let name = &self.state.config.server.session_cookie.name;
        self.cookies.push(cookies::cleared(name, &self.info));
        self.cancel_remember_me();
        if let Some(session) = self.session.take() {
            self.state.sessions.delete_by_id(&session.id).await?;
            self.send_session(None);
        }
        Ok(())
    }

    fn cancel_remember_me(&mut self) {
        self.cookies
            .push(cookies::cleared(remember_me::COOKIE_NAME, &self.info));
    }

    fn is_remember_me_requested(&self) -> bool {
        let value = self.query.text(remember_me::PARAMETER).unwrap_or_default();
        ["true", "on", "yes", "1"].iter().any(|v| value.eq_ignore_ascii_case(v))
    }

    /// `None` without HTTP Basic, and `Some(None)` if the header is invalid.
    fn basic_credentials(&self) -> Option<Option<(String, String)>> {
        let header = self.header(header::AUTHORIZATION.as_str())?.trim();
        let (scheme, token) = header.split_once(' ').unwrap_or((header, ""));
        if !scheme.eq_ignore_ascii_case("basic") {
            return None;
        }
        let text = cookies::decode_base64(token.trim());
        Some(text.and_then(|t| t.split_once(':').map(|(name, password)| (name.into(), password.into()))))
    }

    async fn check_password(&self, credentials: Option<(String, String)>) -> Result<Option<KomgaUser>> {
        let Some((name, password)) = credentials else {
            return Ok(None);
        };
        // the connection is given back before the hash, which is slow
        let user = komga_user::find_by_email_ignore_case_or_null(&mut self.state.db.read().await?, &name).await?;
        let hash = user.as_ref().map(|u| u.password.as_str());
        let is_valid = self.state.password_encoder.matches(&password, hash).await?;
        let user = user.filter(|_| is_valid);
        match &user {
            Some(user) => {
                let limit = &self.state.login_limit;
                limit.succeeded(&name, &self.info.nearest_address, &password);
                self.record_success(&KomgaPrincipal::new(user.clone()), "Password")
                    .await
            }
            None => {
                let mut activity = self.activity("Password");
                activity.email = Some(shortened(&name));
                activity.error = Some(BAD_CREDENTIALS.into());
                self.state.authentication_activity.record(activity).await;
            }
        }
        Ok(user)
    }

    /// Returns false for an unknown key, then there is no user at all.
    async fn check_api_key(&mut self, key: &str) -> Result<bool> {
        let found = komga_user::find_by_api_key_or_null(&mut self.state.db.read().await?, &encode_token(key)).await?;
        self.principal = found.map(|(user, api_key)| KomgaPrincipal {
            user: Arc::new(user),
            api_key: Some(Arc::new(api_key)),
        });
        match &self.principal {
            Some(principal) => self.record_success(principal, "ApiKey").await,
            None => {
                let mut activity = self.activity("ApiKey");
                activity.api_key_comment = Some(compute_hash(key.as_bytes()));
                activity.error = Some(BAD_CREDENTIALS.into());
                self.state.authentication_activity.record(activity).await;
            }
        }
        Ok(self.principal.is_some())
    }

    /// Uses the remember-me cookie, and removes it if it's not valid.
    async fn auto_login(&mut self) -> Result<bool> {
        let Some(cookie) = cookies::values(&self.headers, remember_me::COOKIE_NAME)
            .first()
            .copied()
        else {
            return Ok(false);
        };
        let Some(user) = remember_me::auto_login(self.state, cookie).await? else {
            self.cancel_remember_me();
            return Ok(false);
        };
        let principal = KomgaPrincipal::new(user);
        self.record_success(&principal, "RememberMe").await;
        self.principal = Some(principal);
        Ok(true)
    }

    async fn start_oauth2(&mut self, registration_id: &str) -> Result<Response> {
        let Some(registration) = self.state.oauth2.find(registration_id) else {
            return Err(komga_core::Error::internal("unknown OAuth2 client registration"));
        };
        let (location, authorization_request) = oauth2::authorization_request(self.state, registration, &self.info)
            .await
            .map_err(komga_core::Error::internal)?;
        let attributes = SessionAttributes {
            authorization_request: Some(authorization_request),
            ..SessionAttributes::default()
        };
        // a session which was changed in the meantime is replaced
        let is_updated = match self.session.as_ref().filter(|s| !s.attributes.expired) {
            Some(session) => self.state.sessions.update_attributes(session, &attributes).await?,
            None => false,
        };
        if !is_updated {
            let session = self.state.sessions.create(None, attributes).await?;
            self.send_session(Some(&session.id));
        }
        Ok(redirect(&location))
    }

    async fn finish_oauth2(&mut self, request: Request) -> Result<Response> {
        let is_form = self.header("content-type").is_some_and(|t| {
            let name = t.split(';').next().unwrap_or_default().trim();
            name.eq_ignore_ascii_case("application/x-www-form-urlencoded")
        });
        let mut params = self.query.clone();
        if *request.method() == Method::POST && is_form {
            let body = read_body(request.into_body()).await.unwrap_or_default();
            params.extend(Params::parse(&String::from_utf8_lossy(&body), false));
        }
        let base_url = self.info.base_url();
        match self.login_oauth2(&params).await {
            Ok((user, source)) => {
                let principal = KomgaPrincipal::new(user);
                self.record_success(&principal, &source).await;
                self.new_session(Some(&principal.user.id)).await?;
                Ok(redirect(&format!("{base_url}/?server_redirect=Y")))
            }
            Err(e) => {
                tracing::warn!("Login with OAuth2 failed: {e}");
                self.send_unknown_session();
                let code = e.encoded_code();
                Ok(redirect(&format!("{base_url}/login?server_redirect=Y&error={code}")))
            }
        }
    }

    /// Returns the user, and the source for the authentication activity.
    async fn login_oauth2(&self, params: &Params) -> Result<(KomgaUser, String), OAuth2Error> {
        let response = AuthorizationResponse::parse(params)?;
        let session = self.session.as_ref().filter(|s| !s.attributes.expired);
        let not_found = || OAuth2Error::new("authorization_request_not_found", "no login was started");
        let session = session.ok_or_else(not_found)?;
        let request = session.attributes.authorization_request.as_ref();
        let request = request.filter(|r| r.state == response.state).ok_or_else(not_found)?;
        // it can only be used once
        let empty = SessionAttributes::default();
        if !self.state.sessions.update_attributes(session, &empty).await? {
            return Err(not_found());
        }
        let registration = self.state.oauth2.find(&request.registration_id).ok_or_else(not_found)?;
        let user = oauth2::login(self.state, registration, request, response).await?;
        Ok((user, format!("OAuth2:{}", registration.client_name)))
    }

    fn activity(&self, source: &str) -> AuthenticationActivity {
        AuthenticationActivity {
            user_id: None,
            email: None,
            api_key_id: None,
            api_key_comment: None,
            ip: Some(shortened(&self.info.remote_address)),
            user_agent: Some(shortened(self.header("user-agent").unwrap_or_default())),
            success: false,
            error: None,
            date_time: now(),
            source: Some(source.to_string()),
        }
    }

    async fn record_success(&self, principal: &KomgaPrincipal, source: &str) {
        let activity = AuthenticationActivity {
            user_id: Some(principal.user.id.clone()),
            email: Some(principal.user.email.clone()),
            api_key_id: principal.api_key.as_ref().map(|k| k.id.clone()),
            api_key_comment: principal.api_key.as_ref().map(|k| k.comment.clone()),
            success: true,
            ..self.activity(source)
        };
        self.state.authentication_activity.record(activity).await;
    }
}

fn shortened(text: &str) -> String {
    text.chars().take(MAX_ACTIVITY_TEXT).collect()
}

fn too_many_logins(wait: Duration) -> Response {
    ApiError::new(StatusCode::TOO_MANY_REQUESTS, "Too many failed logins, try again later")
        .with_header(header::RETRY_AFTER, wait.as_secs() + 1)
        .before_handler()
        .into_response()
}

fn before_handler(response: impl IntoResponse) -> Response {
    let mut response = response.into_response();
    response.headers_mut().remove(header::CONTENT_TYPE);
    response.extensions_mut().insert(BeforeHandler);
    response
}

/// The rest of the path, if it's a single segment.
fn segment<'p>(path: &'p str, parent: &str) -> Option<&'p str> {
    path.strip_prefix(parent).filter(|rest| !rest.contains('/'))
}

/// Same as the expression `/kobo/([\w-]+)`.
fn kobo_api_key(path: &str) -> Option<&str> {
    let rest = path.strip_prefix("/kobo/")?;
    let is_part = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    let end = rest.find(|c| !is_part(c)).unwrap_or(rest.len());
    Some(&rest[..end]).filter(|key| !key.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_of_kobo_devices() {
        for (path, expected) in [
            ("/kobo/abc-1_2/v1/x", Some("abc-1_2")),
            ("/kobo/abc", Some("abc")),
            ("/kobo/abc!!/v1", Some("abc")),
            ("/kobo/", None),
            ("/kobo", None),
            ("/kobo/%20/x", None),
        ] {
            assert_eq!(kobo_api_key(path), expected, "{path}");
        }
    }
}
