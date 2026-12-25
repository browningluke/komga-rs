//! The settings read at startup. Ports `KomgaProperties`, `ConfigurationChecker`, and the parts of the configuration
//! of Spring Boot which users change.
//!
//! Settings come from the same files, environment variables, and arguments as the original server.
mod sources;

use crate::{Error, Result};
use indexmap::IndexMap;
use regex::Regex;
use sources::Environment;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Config {
    pub komga: KomgaProperties,
    pub server: Server,
    pub multipart: Multipart,
    pub logging: Logging,
    pub oauth2: OAuth2Client,
    pub management: Management,
    /// `spring.profiles.include` and `spring.profiles.active`
    pub profiles: Vec<String>,
    /// `spring.flyway.placeholders`, which are used in migrations.
    pub flyway_placeholders: IndexMap<String, String>,
}

#[derive(Clone, Debug)]
pub struct KomgaProperties {
    pub page_hashing: u32,
    pub epub_divina_letter_count_threshold: u32,
    pub oauth2_account_creation: bool,
    pub oidc_email_verification: bool,
    pub jdbc_session_enabled: bool,
    pub database: Database,
    pub tasks_db: Database,
    pub sessions_db: Database,
    pub postgresql: Postgresql,
    /// `komga.cors.allowed-origins`
    pub cors_allowed_origins: Vec<String>,
    pub lucene: Lucene,
    pub config_dir: Option<String>,
    pub kobo: Kobo,
    /// `komga.fonts.data-directory`
    pub fonts_data_directory: String,
}

/// Without a setting. More than in the original, which has one: each query waits for the thread of its connection.
const DEFAULT_READ_POOL_SIZE: u32 = 4;

/// A SQLite database.
#[derive(Clone, Debug)]
pub struct Database {
    pub file: String,
    pub batch_chunk_size: usize,
    pub pool_size: Option<u32>,
    pub max_pool_size: Option<u32>,
    pub journal_mode: Option<JournalMode>,
    pub busy_timeout: Option<Duration>,
    pub pragmas: IndexMap<String, String>,
    pub check_local_filesystem: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JournalMode {
    Delete,
    Truncate,
    Persist,
    Memory,
    Wal,
    Off,
}

impl JournalMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Delete => "DELETE",
            Self::Truncate => "TRUNCATE",
            Self::Persist => "PERSIST",
            Self::Memory => "MEMORY",
            Self::Wal => "WAL",
            Self::Off => "OFF",
        }
    }
}

/// Used instead of SQLite for all databases when there is a URL.
#[derive(Clone)]
pub struct Postgresql {
    pub url: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    /// For the main database.
    pub schema: String,
    pub pool_size: u32,
    pub write_pool_size: u32,
}

/// Connection options from a JDBC URL.
#[derive(Clone, PartialEq)]
pub struct PostgresConnection {
    pub host: String,
    pub port: u16,
    pub database: String,
    pub username: Option<String>,
    pub password: Option<String>,
    /// `disable`, `allow`, `prefer`, `require`, `verify-ca`, or `verify-full`
    pub ssl_mode: Option<String>,
    pub ssl_root_cert: Option<String>,
    pub ssl_cert: Option<String>,
    pub ssl_key: Option<String>,
    pub application_name: Option<String>,
    /// Names of parameters which have no equivalent here, to log them.
    pub ignored: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Lucene {
    pub data_directory: String,
    pub commit_delay: Duration,
    pub min_gram: usize,
    pub max_gram: usize,
    pub preserve_original: bool,
}

#[derive(Clone, Debug)]
pub struct Kobo {
    pub sync_item_limit: usize,
    pub kepubify_path: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Server {
    pub port: u16,
    pub address: Option<IpAddr>,
    /// Starts with a slash and doesn't end with one, or `None` for the root.
    pub context_path: Option<String>,
    /// `X-Forwarded-*` headers are used.
    pub forward_headers: bool,
    /// Only when enabled.
    pub ssl: Option<Ssl>,
    /// `spring.session.timeout`, or `None` if sessions don't expire.
    pub session_timeout: Option<Duration>,
    pub session_cookie: SessionCookie,
}

/// Paths of PEM files.
#[derive(Clone, Debug, PartialEq)]
pub struct Ssl {
    pub certificate: String,
    pub certificate_private_key: String,
}

/// `server.servlet.session.cookie`
#[derive(Clone, Debug)]
pub struct SessionCookie {
    pub name: String,
    /// `None` for a cookie which is deleted with the browser session.
    pub max_age: Option<Duration>,
    pub path: Option<String>,
    pub domain: Option<String>,
    /// By default, only if the request is secure.
    pub secure: Option<bool>,
    pub http_only: Option<bool>,
    /// `none`, `lax`, `strict`, or `omitted`
    pub same_site: Option<String>,
}

/// `spring.servlet.multipart`, with sizes in bytes. `None` if there is no limit.
#[derive(Clone, Debug)]
pub struct Multipart {
    pub max_file_size: Option<u64>,
    pub max_request_size: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Off,
}

#[derive(Clone, Debug)]
pub struct Logging {
    /// `logging.level`, by logger. The names are the ones of the original server, and `root`.
    pub levels: IndexMap<String, LogLevel>,
    /// `logging.file.name`, or `None` to only log in the console.
    pub file: Option<PathBuf>,
    /// `logging.logback.rollingpolicy`: the days to keep. Sizes are in bytes, 0 means no limit.
    pub max_history: u32,
    pub max_file_size: u64,
    pub total_size_cap: u64,
    pub clean_history_on_start: bool,
}

/// `spring.security.oauth2.client`, by id.
#[derive(Clone, Debug, Default)]
pub struct OAuth2Client {
    pub registration: IndexMap<String, OAuth2Registration>,
    pub provider: IndexMap<String, OAuth2Provider>,
}

#[derive(Clone, Default)]
pub struct OAuth2Registration {
    pub client_id: String,
    pub client_secret: Option<String>,
    pub client_name: Option<String>,
    pub client_authentication_method: Option<String>,
    pub authorization_grant_type: Option<String>,
    pub redirect_uri: Option<String>,
    pub scope: Option<Vec<String>>,
    /// The id of the provider, when it's not the same as this one.
    pub provider: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct OAuth2Provider {
    pub authorization_uri: Option<String>,
    pub token_uri: Option<String>,
    pub user_info_uri: Option<String>,
    pub user_info_authentication_method: Option<String>,
    pub user_name_attribute: Option<String>,
    pub jwk_set_uri: Option<String>,
    pub issuer_uri: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Management {
    /// `/actuator` by default.
    pub base_path: String,
    /// `management.endpoints.web.exposure`
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    /// `management.endpoint.<id>.enabled` or `access`, when they are set.
    pub enabled: IndexMap<String, bool>,
    /// `management.endpoints.enabled-by-default` or `access.default`
    pub enabled_by_default: bool,
    /// `management.endpoint.health.show-details`: `never`, `when-authorized`, or `always`
    pub health_show_details: String,
}

impl Management {
    pub fn is_exposed(&self, endpoint: &str) -> bool {
        let matches = |list: &[String]| list.iter().any(|e| e == "*" || e == endpoint);
        self.enabled.get(endpoint).copied().unwrap_or(self.enabled_by_default)
            && matches(&self.include)
            && !matches(&self.exclude)
    }
}

// passwords must not be in logs
macro_rules! hide_secrets {
    ($type:ty, $shown:ident) => {
        impl std::fmt::Debug for $type {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_struct(stringify!($type))
                    .field(stringify!($shown), &self.$shown)
                    .finish_non_exhaustive()
            }
        }
    };
}
hide_secrets!(Postgresql, schema);
hide_secrets!(PostgresConnection, host);
hide_secrets!(OAuth2Registration, client_id);

impl Config {
    /// Reads the settings of this process.
    pub fn load() -> Result<Config> {
        let arguments: Vec<String> = std::env::args_os()
            .skip(1)
            .filter_map(|a| a.into_string().ok())
            .collect();
        let variables = std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)));
        Self::load_from(&arguments, variables, &std::env::current_dir()?)
    }

    pub fn load_from(
        arguments: &[String],
        variables: impl IntoIterator<Item = (String, String)>,
        working_directory: &Path,
    ) -> Result<Config> {
        let binder = Binder(Environment::load(arguments, variables, working_directory)?);
        Ok(Config {
            komga: komga_properties(&binder)?,
            server: server(&binder)?,
            multipart: Multipart {
                max_file_size: binder.size("spring.servlet.multipart.max-file-size", Some(1 << 20))?,
                max_request_size: binder.size("spring.servlet.multipart.max-request-size", Some(10 << 20))?,
            },
            logging: logging(&binder)?,
            oauth2: oauth2_client(&binder)?,
            management: management(&binder)?,
            profiles: binder.0.profiles()?,
            flyway_placeholders: binder.0.map("spring.flyway.placeholders")?,
        })
    }
}

/// Reads typed values.
struct Binder(Environment);

impl Binder {
    fn invalid(&self, name: &str, value: &str, reason: &str) -> Error {
        let origin = self.0.origin(name);
        Error::Configuration(format!("Invalid value '{value}' for {name} in {origin}: {reason}"))
    }

    fn text(&self, name: &str) -> Result<Option<String>> {
        self.0.get(name)
    }

    fn not_blank(&self, name: &str) -> Result<Option<String>> {
        Ok(self.text(name)?.filter(|v| !v.trim().is_empty()))
    }

    /// An empty value is the same as none.
    fn optional<T>(&self, name: &str, parse: impl Fn(&str) -> Result<T, String>) -> Result<Option<T>> {
        match self.not_blank(name)? {
            None => Ok(None),
            Some(value) => parse(value.trim())
                .map(Some)
                .map_err(|reason| self.invalid(name, &value, &reason)),
        }
    }

    /// An empty value is an error.
    fn required<T>(&self, name: &str, default: T, parse: impl Fn(&str) -> Result<T, String>) -> Result<T> {
        match self.text(name)? {
            None => Ok(default),
            Some(value) => parse(value.trim()).map_err(|reason| self.invalid(name, &value, &reason)),
        }
    }

    fn bool(&self, name: &str, default: bool) -> Result<bool> {
        self.required(name, default, parse_bool)
    }

    /// `min` is only for errors which would also stop the original server, or make no sense at all.
    fn number(&self, name: &str, default: u32, min: u32) -> Result<u32> {
        self.required(name, default, |v| parse_number(v, min))
    }

    /// `None` if negative.
    fn size(&self, name: &str, default: Option<u64>) -> Result<Option<u64>> {
        Ok(self.optional(name, parse_size)?.unwrap_or(default))
    }

    /// Numbers without unit are seconds. `None` if negative.
    fn seconds(&self, name: &str) -> Result<Option<Option<Duration>>> {
        self.optional(name, parse_duration)
    }

    fn positive_seconds(&self, name: &str) -> Result<Option<Duration>> {
        self.optional(name, |v| {
            parse_duration(v)?.ok_or_else(|| "must not be negative".to_string())
        })
    }
}

fn parse_bool(value: &str) -> Result<bool, String> {
    match value.to_lowercase().as_str() {
        "true" | "on" | "yes" | "1" => Ok(true),
        "false" | "off" | "no" | "0" => Ok(false),
        _ => Err("must be true or false".into()),
    }
}

fn parse_number(value: &str, min: u32) -> Result<u32, String> {
    let hexadecimal = ["0x", "0X", "#"].iter().find_map(|p| value.strip_prefix(p));
    let number = match hexadecimal {
        Some(digits) => i32::from_str_radix(digits, 16),
        None => value.parse::<i32>(),
    }
    .map_err(|_| "must be a whole number".to_string())?;
    u32::try_from(number)
        .ok()
        .filter(|n| *n >= min)
        .ok_or_else(|| format!("must be greater than or equal to {min}"))
}

/// `10MB`, or a number of bytes. `None` if negative.
fn parse_size(value: &str) -> Result<Option<u64>, String> {
    let split = value
        .char_indices()
        .find(|(i, c)| !c.is_ascii_digit() && !(*i == 0 && matches!(c, '-' | '+')))
        .map_or(value.len(), |(i, _)| i);
    let shift = match &value[split..] {
        "" | "B" => 0,
        "KB" => 10,
        "MB" => 20,
        "GB" => 30,
        "TB" => 40,
        _ => return Err("the unit must be one of B, KB, MB, GB, TB".into()),
    };
    let number: i64 = value[..split]
        .parse()
        .map_err(|_| "must be a size like 10MB".to_string())?;
    if number < 0 {
        return Ok(None);
    }
    (number as u64)
        .checked_mul(1 << shift)
        .map(Some)
        .ok_or_else(|| "is too large".into())
}

/// `30s`, `PT30S`, or a number of seconds. `None` if negative.
fn parse_duration(value: &str) -> Result<Option<Duration>, String> {
    let invalid = || "must be a duration like 30s, 5m, 1h, or 7d".to_string();
    let too_large = || "is too large".to_string();
    let simple = Regex::new(r"^([+-]?\d+)([a-zA-Z]{0,2})$").map_err(|e| e.to_string())?;
    if let Some(captures) = simple.captures(value) {
        let number: i64 = captures[1].parse().map_err(|_| too_large())?;
        let Ok(number) = u64::try_from(number) else {
            return Ok(None);
        };
        let seconds = |n: u64| number.checked_mul(n).map(Duration::from_secs).ok_or_else(too_large);
        return Ok(Some(match captures[2].to_lowercase().as_str() {
            "ns" => Duration::from_nanos(number),
            "us" => Duration::from_micros(number),
            "ms" => Duration::from_millis(number),
            "" | "s" => seconds(1)?,
            "m" => seconds(60)?,
            "h" => seconds(3600)?,
            "d" => seconds(86400)?,
            _ => return Err(invalid()),
        }));
    }
    let iso = Regex::new(r"(?i)^([+-]?)P(?:(\d+)D)?(?:T(?:(\d+)H)?(?:(\d+)M)?(?:(\d+(?:\.\d{1,9})?)S)?)?$")
        .map_err(|e| e.to_string())?;
    let captures = iso
        .captures(value)
        .filter(|c| (2..6).any(|i| c.get(i).is_some()))
        .ok_or_else(invalid)?;
    let mut total = 0f64;
    for (i, unit) in [(2, 86400.0), (3, 3600.0), (4, 60.0), (5, 1.0)] {
        if let Some(number) = captures.get(i) {
            total += number.as_str().parse::<f64>().map_err(|_| invalid())? * unit;
        }
    }
    if &captures[1] == "-" && total > 0.0 {
        return Ok(None);
    }
    Duration::try_from_secs_f64(total).map(Some).map_err(|_| too_large())
}

fn komga_properties(binder: &Binder) -> Result<KomgaProperties> {
    let schema = binder
        .text("komga.postgresql.schema")?
        .unwrap_or_else(|| "komga".into());
    let valid_schema = Regex::new("^[a-z_][a-z0-9_]{0,50}$").map_err(Error::internal)?;
    if !valid_schema.is_match(&schema) {
        let reason = "only lowercase letters, digits, and underscores are allowed, at most 51";
        return Err(binder.invalid("komga.postgresql.schema", &schema, reason));
    }
    let min_gram = binder.number("komga.lucene.index-analyzer.min-gram", 3, 1)?;
    let max_gram = binder.number("komga.lucene.index-analyzer.max-gram", 10, 1)?;
    if min_gram > max_gram {
        let name = "komga.lucene.index-analyzer.min-gram";
        return Err(binder.invalid(name, &min_gram.to_string(), "must not be greater than max-gram"));
    }
    Ok(KomgaProperties {
        page_hashing: binder.number("komga.page-hashing", 3, 1)?,
        epub_divina_letter_count_threshold: binder.number("komga.epub-divina-letter-count-threshold", 15, 1)?,
        oauth2_account_creation: binder.bool("komga.oauth2-account-creation", false)?,
        oidc_email_verification: binder.bool("komga.oidc-email-verification", true)?,
        jdbc_session_enabled: binder.bool("komga.jdbc-session-enabled", true)?,
        database: database(binder, "komga.database")?,
        tasks_db: database(binder, "komga.tasks-db")?,
        sessions_db: database(binder, "komga.sessions-db")?,
        postgresql: Postgresql {
            url: binder.not_blank("komga.postgresql.url")?,
            username: binder.text("komga.postgresql.username")?,
            password: binder.text("komga.postgresql.password")?,
            schema,
            pool_size: binder.number("komga.postgresql.pool-size", 10, 1)?,
            write_pool_size: binder.number("komga.postgresql.write-pool-size", 1, 1)?,
        },
        cors_allowed_origins: binder.0.list("komga.cors.allowed-origins")?.unwrap_or_default(),
        lucene: Lucene {
            data_directory: binder.text("komga.lucene.data-directory")?.unwrap_or_default(),
            commit_delay: binder
                .positive_seconds("komga.lucene.commit-delay")?
                .unwrap_or(Duration::from_secs(2)),
            min_gram: min_gram as usize,
            max_gram: max_gram as usize,
            preserve_original: binder.bool("komga.lucene.index-analyzer.preserve-original", true)?,
        },
        config_dir: binder.text("komga.config-dir")?,
        kobo: Kobo {
            sync_item_limit: binder.number("komga.kobo.sync-item-limit", 100, 0)? as usize,
            kepubify_path: binder.not_blank("komga.kobo.kepubify-path")?,
        },
        fonts_data_directory: binder.text("komga.fonts.data-directory")?.unwrap_or_default(),
    })
}

fn database(binder: &Binder, prefix: &str) -> Result<Database> {
    let name = |name: &str| format!("{prefix}.{name}");
    // no value at all is different from an empty one, which removes the default
    let journal_mode = match binder.text(&name("journal-mode"))? {
        None => Some(JournalMode::Wal),
        Some(_) => binder.optional(&name("journal-mode"), |v| {
            use JournalMode::*;
            [Delete, Truncate, Persist, Memory, Wal, Off]
                .into_iter()
                .find(|mode| mode.as_str().eq_ignore_ascii_case(v))
                .ok_or_else(|| "must be one of DELETE, TRUNCATE, PERSIST, MEMORY, WAL, OFF".to_string())
        })?,
    };
    Ok(Database {
        file: binder.text(&name("file"))?.unwrap_or_default(),
        batch_chunk_size: binder.number(&name("batch-chunk-size"), 1000, 1)? as usize,
        pool_size: binder.optional(&name("pool-size"), |v| parse_number(v, 1))?,
        max_pool_size: binder.optional(&name("max-pool-size"), |v| parse_number(v, 1))?,
        journal_mode,
        busy_timeout: binder.positive_seconds(&name("busy-timeout"))?,
        pragmas: binder.0.map(&name("pragmas"))?,
        check_local_filesystem: binder.bool(&name("check-local-filesystem"), true)?,
    })
}

fn server(binder: &Binder) -> Result<Server> {
    let context_path = binder
        .not_blank("server.servlet.context-path")?
        .map(|path| path.trim().trim_end_matches('/').to_string())
        .filter(|path| !path.is_empty());
    if let Some(path) = context_path.as_ref().filter(|p| !p.starts_with('/')) {
        return Err(binder.invalid("server.servlet.context-path", path, "must start with /"));
    }
    let cookie = |name: &str| format!("server.servlet.session.cookie.{name}");
    let same_site = binder.optional(&cookie("same-site"), |v| {
        let value = v.to_lowercase();
        ["none", "lax", "strict", "omitted"]
            .contains(&value.as_str())
            .then_some(value)
            .ok_or_else(|| "must be one of none, lax, strict, omitted".to_string())
    })?;
    Ok(Server {
        port: binder.required("server.port", 8080, |v| {
            u16::try_from(parse_number(v, 0)?).map_err(|_| "must be at most 65535".to_string())
        })?,
        address: binder.optional("server.address", |v| {
            v.parse().map_err(|_| "must be an IP address".to_string())
        })?,
        context_path,
        forward_headers: binder.optional("server.forward-headers-strategy", |v| match v.to_lowercase().as_str() {
            "none" => Ok(false),
            "native" | "framework" => Ok(true),
            _ => Err("must be one of none, native, framework".to_string()),
        })? == Some(true),
        ssl: ssl(binder)?,
        session_timeout: binder
            .seconds("spring.session.timeout")?
            .flatten()
            .filter(|t| !t.is_zero()),
        session_cookie: SessionCookie {
            name: binder
                .not_blank(&cookie("name"))?
                .unwrap_or_else(|| "KOMGA-SESSION".into()),
            max_age: binder.seconds(&cookie("max-age"))?.flatten(),
            path: binder.not_blank(&cookie("path"))?,
            domain: binder.not_blank(&cookie("domain"))?,
            secure: binder.optional(&cookie("secure"), parse_bool)?,
            http_only: binder.optional(&cookie("http-only"), parse_bool)?,
            same_site,
        },
    })
}

fn ssl(binder: &Binder) -> Result<Option<Ssl>> {
    let certificate = binder.not_blank("server.ssl.certificate")?;
    let key = binder.not_blank("server.ssl.certificate-private-key")?;
    let key_store = binder.not_blank("server.ssl.key-store")?;
    let bundle = binder.not_blank("server.ssl.bundle")?;
    let configured = [&certificate, &key, &key_store, &bundle].iter().any(|v| v.is_some());
    if !configured || !binder.bool("server.ssl.enabled", true)? {
        return Ok(None);
    }
    let path = |value: String| value.strip_prefix("file:").map(String::from).unwrap_or(value);
    match (certificate, key) {
        (Some(certificate), Some(key)) => Ok(Some(Ssl {
            certificate: path(certificate),
            certificate_private_key: path(key),
        })),
        // never falls back to a server without encryption
        _ => Err(Error::Configuration(
            "Only PEM files are supported for server.ssl: set server.ssl.certificate and \
             server.ssl.certificate-private-key"
                .into(),
        )),
    }
}

fn logging(binder: &Binder) -> Result<Logging> {
    let mut levels = IndexMap::new();
    for (logger, level) in binder.0.map("logging.level")? {
        let level = match level.trim().to_lowercase().as_str() {
            "" => continue,
            "trace" => LogLevel::Trace,
            "debug" => LogLevel::Debug,
            "info" => LogLevel::Info,
            "warn" => LogLevel::Warn,
            "error" | "fatal" => LogLevel::Error,
            // `off` is a boolean in YAML
            "off" | "false" => LogLevel::Off,
            _ => {
                let reason = "must be one of trace, debug, info, warn, error, off";
                return Err(binder.invalid(&format!("logging.level.{logger}"), &level, reason));
            }
        };
        levels.insert(logger, level);
    }
    let policy = |name: &str| format!("logging.logback.rollingpolicy.{name}");
    Ok(Logging {
        levels,
        file: binder.not_blank("logging.file.name")?.map(PathBuf::from),
        max_history: binder.number(&policy("max-history"), 7, 0)?,
        max_file_size: binder.size(&policy("max-file-size"), None)?.unwrap_or(0),
        total_size_cap: binder.size(&policy("total-size-cap"), None)?.unwrap_or(0),
        clean_history_on_start: binder.bool(&policy("clean-history-on-start"), true)?,
    })
}

fn oauth2_client(binder: &Binder) -> Result<OAuth2Client> {
    const REGISTRATION: &str = "spring.security.oauth2.client.registration";
    const PROVIDER: &str = "spring.security.oauth2.client.provider";
    let mut client = OAuth2Client::default();
    for id in binder.0.children(REGISTRATION) {
        let get = |name: &str| binder.not_blank(&format!("{REGISTRATION}.{id}.{name}"));
        let registration = OAuth2Registration {
            client_id: get("client-id")?
                .ok_or_else(|| Error::Configuration(format!("Client id of registration '{id}' must not be empty.")))?,
            client_secret: get("client-secret")?,
            client_name: get("client-name")?,
            client_authentication_method: get("client-authentication-method")?,
            authorization_grant_type: get("authorization-grant-type")?,
            redirect_uri: get("redirect-uri")?,
            scope: binder.0.list(&format!("{REGISTRATION}.{id}.scope"))?,
            provider: get("provider")?,
        };
        client.registration.insert(id, registration);
    }
    for id in binder.0.children(PROVIDER) {
        let get = |name: &str| binder.not_blank(&format!("{PROVIDER}.{id}.{name}"));
        let provider = OAuth2Provider {
            authorization_uri: get("authorization-uri")?,
            token_uri: get("token-uri")?,
            user_info_uri: get("user-info-uri")?,
            user_info_authentication_method: get("user-info-authentication-method")?,
            user_name_attribute: get("user-name-attribute")?,
            jwk_set_uri: get("jwk-set-uri")?,
            issuer_uri: get("issuer-uri")?,
        };
        client.provider.insert(id, provider);
    }
    Ok(client)
}

fn management(binder: &Binder) -> Result<Management> {
    let access = |v: &str| match v.to_lowercase().as_str() {
        "none" => Ok(false),
        "read-only" | "read_only" | "readonly" | "unrestricted" => Ok(true),
        _ => Err("must be one of none, read-only, unrestricted".to_string()),
    };
    let read_only = |v: &str| {
        Ok::<_, String>(matches!(
            v.to_lowercase().as_str(),
            "read-only" | "read_only" | "readonly"
        ))
    };
    let is_enabled = |enabled: &str, access_name: &str| -> Result<Option<bool>> {
        Ok(match binder.optional(access_name, access)? {
            Some(enabled) => Some(enabled),
            None => binder.optional(enabled, parse_bool)?,
        })
    };
    let mut enabled = IndexMap::new();
    for id in binder.0.children("management.endpoint") {
        let prefix = format!("management.endpoint.{id}");
        if let Some(mut value) = is_enabled(&format!("{prefix}.enabled"), &format!("{prefix}.access"))? {
            // the only operation of this one is a write
            if id == "shutdown" && binder.optional(&format!("{prefix}.access"), read_only)? == Some(true) {
                value = false;
            }
            enabled.insert(id, value);
        }
    }
    let list = |name: &str| binder.0.list(&format!("management.endpoints.web.exposure.{name}"));
    let base_path = binder
        .text("management.endpoints.web.base-path")?
        .unwrap_or_else(|| "/actuator".into());
    if !base_path.is_empty() && !base_path.starts_with('/') {
        return Err(Error::Configuration(format!(
            "management.endpoints.web.base-path must start with a '/': {base_path}"
        )));
    }
    Ok(Management {
        base_path: base_path.trim_end_matches('/').to_string(),
        include: list("include")?.unwrap_or_default(),
        exclude: list("exclude")?.unwrap_or_default(),
        enabled,
        enabled_by_default: is_enabled(
            "management.endpoints.enabled-by-default",
            "management.endpoints.access.default",
        )?
        .unwrap_or(true),
        health_show_details: binder
            .optional("management.endpoint.health.show-details", |v| {
                let value = v.to_lowercase().replace('_', "-");
                ["never", "when-authorized", "always"]
                    .contains(&value.as_str())
                    .then_some(value)
                    .ok_or_else(|| "must be one of never, when-authorized, always".to_string())
            })?
            .unwrap_or_else(|| "never".into()),
    })
}

impl KomgaProperties {
    /// Creates the directories of the databases. Errors are ignored, because opening the databases fails after that.
    pub fn make_dirs(&self) {
        for database in [&self.database, &self.tasks_db] {
            if let Some(parent) = Path::new(&database.file).parent().filter(|_| !database.is_memory()) {
                let _ = std::fs::create_dir_all(parent);
            }
        }
    }

    /// Databases don't work reliably on a network filesystem. Ports `ConfigurationChecker`.
    pub fn check_databases_path(&self) -> Result<()> {
        if self.postgresql.enabled() {
            return Ok(());
        }
        let mounts = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        for (database, name) in [(&self.database, "database"), (&self.tasks_db, "tasks-db")] {
            if !database.check_local_filesystem {
                continue;
            }
            let path = Path::new(&database.file);
            for path in [Some(path), path.parent().filter(|_| !path.exists())]
                .into_iter()
                .flatten()
            {
                check_if_remote(path, &mounts, &format!("komga.{name}.check-local-filesystem: false"))?;
            }
        }
        Ok(())
    }
}

fn check_if_remote(path: &Path, mounts: &str, ignore_property: &str) -> Result<()> {
    let Ok(real_path) = path.canonicalize() else {
        return Ok(());
    };
    let Some(kind) = filesystem_type(&real_path, mounts) else {
        return Ok(());
    };
    let kind = kind.to_lowercase();
    if ["cifs", "nfs"].iter().any(|blocked| kind.starts_with(blocked)) {
        return Err(Error::Configuration(format!(
            "The path '{}' should be on a local filesystem, but was detected to be on a remote filesystem ({kind}). \
             If this is inaccurate you can set '{ignore_property}' to ignore this check.",
            path.display()
        )));
    }
    Ok(())
}

/// `mounts` has the format of `/proc/self/mountinfo`.
fn filesystem_type<'a>(path: &Path, mounts: &'a str) -> Option<&'a str> {
    let mut found: Option<(PathBuf, &str)> = None;
    for line in mounts.lines() {
        let Some((mount, filesystem)) = line.split_once(" - ") else {
            continue;
        };
        let (Some(point), Some(kind)) = (mount.split(' ').nth(4), filesystem.split(' ').next()) else {
            continue;
        };
        let point = PathBuf::from(
            point
                .replace("\\040", " ")
                .replace("\\011", "\t")
                .replace("\\134", "\\"),
        );
        // the last one hides the others when they are at the same place
        if path.starts_with(&point) && found.as_ref().is_none_or(|(longest, _)| point.starts_with(longest)) {
            found = Some((point, kind));
        }
    }
    found.map(|(_, kind)| kind)
}

impl Database {
    pub fn is_memory(&self) -> bool {
        self.file.contains(":memory:") || self.file.contains("mode=memory")
    }

    pub fn should_separate_read_from_writes(&self) -> bool {
        !self.is_memory() && self.journal_mode == Some(JournalMode::Wal)
    }

    /// How many connections to use for reads.
    pub fn read_pool_size(&self) -> u32 {
        if self.is_memory() {
            return 1;
        }
        self.pool_size.unwrap_or_else(|| match self.max_pool_size {
            Some(max) => std::thread::available_parallelism()
                .map_or(1, |n| n.get() as u32)
                .min(max),
            None => DEFAULT_READ_POOL_SIZE,
        })
    }

    /// The path of the file without its parameters, or `None` for a database in memory.
    pub fn path(&self) -> Option<&str> {
        let path = self.file.split('?').next().unwrap_or_default();
        (!self.is_memory()).then(|| path.strip_prefix("file:").unwrap_or(path))
    }

    /// The configured pragmas, and those in the parameters of the file.
    pub fn all_pragmas(&self) -> Vec<(String, String)> {
        let parameters = self.file.split_once('?').map_or("", |(_, p)| p);
        parameters
            .split('&')
            .filter_map(|p| p.split_once('='))
            .filter(|(name, _)| !matches!(*name, "mode" | "cache"))
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .chain(self.pragmas.iter().map(|(name, value)| (name.clone(), value.clone())))
            .collect()
    }
}

impl Postgresql {
    pub fn enabled(&self) -> bool {
        self.url.is_some()
    }

    pub fn tasks_schema(&self) -> String {
        format!("{}_tasks", self.schema)
    }

    pub fn sessions_schema(&self) -> String {
        format!("{}_sessions", self.schema)
    }

    /// Converts the JDBC URL. `None` if PostgreSQL is not used.
    pub fn connection(&self) -> Result<Option<PostgresConnection>> {
        let Some(url) = &self.url else {
            return Ok(None);
        };
        // the URL is not in the messages because it can have a password
        let invalid = |reason: &str| Error::Configuration(format!("Invalid value for komga.postgresql.url: {reason}"));
        let expected = "must be like jdbc:postgresql://host:5432/database";
        let rest = url
            .trim()
            .strip_prefix("jdbc:postgresql:")
            .ok_or_else(|| invalid(expected))?;
        let (location, parameters) = rest.split_once('?').unwrap_or((rest, ""));
        let decode = |text: &str| {
            percent_encoding::percent_decode_str(&text.replace('+', " "))
                .decode_utf8()
                .map(|s| s.into_owned())
                .map_err(|_| invalid("has invalid characters"))
        };
        let (host, database) = match location.strip_prefix("//") {
            Some(location) => location.split_once('/').unwrap_or((location, "")),
            None => ("", location),
        };
        if host.contains(',') {
            return Err(invalid("multiple hosts are not supported"));
        }
        if host.contains('@') {
            return Err(invalid("use komga.postgresql.username and komga.postgresql.password"));
        }
        // the host can be an IPv6 address like [::1]
        let (host, port) = match host.rsplit_once(':') {
            Some((host, port)) if !port.ends_with(']') => {
                (host, port.parse().map_err(|_| invalid("the port is not a number"))?)
            }
            _ => (host, 5432),
        };
        let mut connection = PostgresConnection {
            host: if host.is_empty() {
                "localhost".into()
            } else {
                host.to_string()
            },
            port,
            database: decode(database)?,
            username: self.username.clone(),
            password: self.password.clone(),
            ssl_mode: None,
            ssl_root_cert: None,
            ssl_cert: None,
            ssl_key: None,
            application_name: None,
            ignored: vec![],
        };
        let mut ssl = false;
        for parameter in parameters.split('&').filter(|p| !p.is_empty()) {
            let (name, value) = parameter.split_once('=').unwrap_or((parameter, ""));
            let value = decode(value)?;
            match name {
                "user" => connection.username = Some(value),
                "password" => connection.password = Some(value),
                "ssl" => ssl = value.is_empty() || value == "true",
                "sslmode" => {
                    let modes = ["disable", "allow", "prefer", "require", "verify-ca", "verify-full"];
                    if !modes.contains(&value.as_str()) {
                        return Err(invalid(&format!("sslmode must be one of {}", modes.join(", "))));
                    }
                    connection.ssl_mode = Some(value);
                }
                "sslrootcert" => connection.ssl_root_cert = Some(value),
                "sslcert" => connection.ssl_cert = Some(value),
                "sslkey" => connection.ssl_key = Some(value),
                "ApplicationName" => connection.application_name = Some(value),
                _ => connection.ignored.push(name.to_string()),
            }
        }
        if ssl && connection.ssl_mode.is_none() {
            connection.ssl_mode = Some("verify-full".into());
        }
        if connection.database.is_empty() {
            connection.database = connection
                .username
                .clone()
                .ok_or_else(|| invalid("the name of the database is missing"))?;
        }
        Ok(Some(connection))
    }
}

#[cfg(test)]
mod tests;
