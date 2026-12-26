//! What handlers share.
use crate::api::rest::fonts::Fonts;
use crate::api::sse::SseEvents;
use crate::web::kobo_proxy::KoboProxy;
use crate::web::login_limit::LoginLimit;
use crate::web::oauth2::ClientRegistrations;
use komga_core::config::{Config, LogLevel};
use komga_db::Db;
use komga_service::authentication_activity::AuthenticationActivityRecorder;
use komga_service::events::EventPublisher;
use komga_service::komga_user_lifecycle::KomgaUserLifecycle;
use komga_service::password_encoder::PasswordEncoder;
use komga_service::services::Services;
use komga_service::session_repository::SessionRepository;
use komga_service::settings::SettingsProvider;
use std::net::SocketAddr;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Cheap to clone. Services and caches are added to [`Inner`].
#[derive(Clone)]
pub struct AppState(Arc<Inner>);

pub struct Inner {
    /// With the port and the context path which are used, see [`Inner::configured_port`].
    pub config: Config,
    /// The values of the configuration, which settings of the database can replace.
    pub configured_port: u16,
    pub configured_context_path: Option<String>,
    /// Libraries, series, books, tasks, and the search index. What follows is shared with it.
    pub services: Services,
    /// The main database.
    pub db: Db,
    pub settings: SettingsProvider,
    pub events: EventPublisher,
    pub sse_events: SseEvents,
    pub sessions: Arc<SessionRepository>,
    pub password_encoder: PasswordEncoder,
    pub login_limit: LoginLimit,
    pub user_lifecycle: KomgaUserLifecycle,
    pub authentication_activity: AuthenticationActivityRecorder,
    pub oauth2: ClientRegistrations,
    pub fonts: Fonts,
    /// Cancelled when the server stops. Responses which never end, like events, must stop then.
    pub shutdown: CancellationToken,
    /// For requests to other servers.
    pub http: reqwest::Client,
    pub kobo_proxy: KoboProxy,
    pub web_interfaces: crate::mvc::WebInterfaces,
    /// Whether `CommonsRequestLoggingFilter` is on.
    pub log_requests: bool,
}

impl Deref for AppState {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.0
    }
}

impl AppState {
    /// Opens and migrates the databases. Tasks only run after `services.start()`.
    pub async fn new(config: Config) -> anyhow::Result<Self> {
        let directory = std::env::var_os("KOMGA_WEBUI_DIR").unwrap_or_else(|| "/app/public".into());
        Self::with_web_interfaces(config, directory.into()).await
    }

    pub async fn with_web_interfaces(mut config: Config, directory: PathBuf) -> anyhow::Result<Self> {
        let filter = "org.springframework.web.filter.CommonsRequestLoggingFilter";
        let http = reqwest::Client::builder()
            .user_agent(concat!("komga/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(30))
            .timeout(Duration::from_secs(60))
            .build()?;
        let kobo_proxy = KoboProxy::new()?;
        // a mistake in there must not wait for the migrations
        let oauth2 = ClientRegistrations::new(&config.oauth2)?;
        let services = Services::open(config.clone()).await?;
        let (main, sessions) = (services.databases.main.clone(), services.databases.sessions.clone());
        let (settings, events) = (services.settings.clone(), services.events.clone());
        let (configured_port, configured_context_path) = (config.server.port, config.server.context_path.clone());
        customize(&mut config, &settings);

        let sessions = Arc::new(SessionRepository::new(sessions, config.server.session_timeout));
        let password_encoder = PasswordEncoder::default();
        let shutdown = CancellationToken::new();
        Ok(AppState(Arc::new(Inner {
            // names from environment variables are in lowercase
            log_requests: config
                .logging
                .levels
                .iter()
                .any(|(name, level)| name.eq_ignore_ascii_case(filter) && *level == LogLevel::Debug),
            fonts: Fonts::load(config.komga.fonts_data_directory.as_ref()),
            web_interfaces: crate::mvc::WebInterfaces::load(directory),
            sse_events: SseEvents::start(services.clone(), shutdown.clone()),
            shutdown,
            user_lifecycle: KomgaUserLifecycle::new(
                main.clone(),
                sessions.clone(),
                password_encoder.clone(),
                events.clone(),
            ),
            authentication_activity: AuthenticationActivityRecorder::start(main.clone()),
            services,
            db: main,
            configured_port,
            configured_context_path,
            settings,
            events,
            sessions,
            password_encoder,
            login_limit: LoginLimit::default(),
            oauth2,
            http,
            kobo_proxy,
            config,
        })))
    }
}

/// Settings of the database replace the configuration. Ports `WebServerConfiguration.kt`.
fn customize(config: &mut Config, settings: &SettingsProvider) {
    let settings = settings.get();
    if let Some(port) = settings.server_port {
        match u16::try_from(port) {
            Ok(port) if port > 1 => config.server.port = port,
            _ => tracing::warn!("Ignoring invalid server port: {port}"),
        }
    }
    if let Some(path) = &settings.server_context_path {
        if path.starts_with('/') && !path.ends_with('/') {
            config.server.context_path = Some(path.clone());
        } else {
            tracing::warn!("Ignoring invalid server context path: {path}");
        }
    }
}

/// The other side of the connection.
#[derive(Clone, Copy, Debug)]
pub struct RemoteAddress(pub SocketAddr);
