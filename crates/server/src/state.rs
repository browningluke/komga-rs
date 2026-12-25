//! What handlers share.
use komga_core::config::{Config, LogLevel};
use std::net::SocketAddr;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Cheap to clone. Databases, services, and caches are added to [`Inner`].
#[derive(Clone)]
pub struct AppState(Arc<Inner>);

pub struct Inner {
    pub config: Config,
    /// Cancelled when the server stops. Responses which never end, like events, must stop then.
    pub shutdown: CancellationToken,
    /// For requests to other servers.
    pub http: reqwest::Client,
    pub web_interfaces: crate::mvc::WebInterfaces,
    /// Whether `CommonsRequestLoggingFilter` is on.
    pub log_requests: bool,
    web_settings: RwLock<WebSettings>,
}

/// The settings stored in the database which are needed for all requests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WebSettings {
    pub kobo_port: Option<u16>,
    pub next_ui_as_default: bool,
}

impl Deref for AppState {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl AppState {
    pub fn new(config: Config) -> anyhow::Result<Self> {
        let directory = std::env::var_os("KOMGA_WEBUI_DIR").unwrap_or_else(|| "/app/public".into());
        Self::with_web_interfaces(config, directory.into())
    }

    pub fn with_web_interfaces(config: Config, directory: PathBuf) -> anyhow::Result<Self> {
        let filter = "org.springframework.web.filter.CommonsRequestLoggingFilter";
        let http = reqwest::Client::builder()
            .user_agent(concat!("komga/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(60))
            .build()?;
        Ok(AppState(Arc::new(Inner {
            // names from environment variables are in lowercase
            log_requests: config
                .logging
                .levels
                .iter()
                .any(|(name, level)| name.eq_ignore_ascii_case(filter) && *level == LogLevel::Debug),
            web_interfaces: crate::mvc::WebInterfaces::load(directory),
            shutdown: CancellationToken::new(),
            web_settings: RwLock::default(),
            http,
            config,
        })))
    }

    pub fn web_settings(&self) -> WebSettings {
        *self.web_settings.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Must be called at startup and when the settings change.
    pub fn set_web_settings(&self, settings: WebSettings) {
        *self.web_settings.write().unwrap_or_else(PoisonError::into_inner) = settings;
    }
}

/// The other side of the connection.
#[derive(Clone, Copy, Debug)]
pub struct RemoteAddress(pub SocketAddr);
