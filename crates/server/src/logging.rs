//! Logs in the console and in a file, with the settings of Spring Boot.
use chrono::{Local, NaiveDate, Utc};
use flate2::Compression;
use flate2::write::GzEncoder;
use komga_core::config::{LogLevel, Logging};
use std::fs::{self, File, OpenOptions};
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tracing::level_filters::LevelFilter;
use tracing_subscriber::Layer;
use tracing_subscriber::filter::Targets;
use tracing_subscriber::fmt::time::ChronoLocal;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// Where the code of the original packages is now. The first match wins.
const TARGETS: &[(&str, &[&str])] = &[
    ("org.gotson.komga.infrastructure.jooq", &["komga_db"]),
    ("org.gotson.komga.infrastructure.datasource", &["komga_db"]),
    ("org.gotson.komga.infrastructure.search", &["komga_search"]),
    ("org.gotson.komga.infrastructure.mediacontainer", &["komga_media"]),
    ("org.gotson.komga.infrastructure.image", &["komga_media"]),
    ("org.gotson.komga.infrastructure.hash", &["komga_media"]),
    ("org.gotson.komga.infrastructure.security", &["komga_server"]),
    ("org.gotson.komga.infrastructure.web", &["komga_server"]),
    ("org.gotson.komga.infrastructure.kobo", &["komga_server"]),
    ("org.gotson.komga.infrastructure", &["komga_service"]),
    ("org.gotson.komga.interfaces", &["komga_server"]),
    ("org.gotson.komga.application", &["komga_service"]),
    ("org.gotson.komga.domain", &["komga_service"]),
    (
        "org.gotson.komga",
        &[
            "komga_core",
            "komga_db",
            "komga_media",
            "komga_search",
            "komga_service",
            "komga_server",
        ],
    ),
    (
        "org.springframework.web.filter.CommonsRequestLoggingFilter",
        &["requests"],
    ),
    ("org.jooq", &["sqlx"]),
    ("org.springframework.jdbc", &["sqlx"]),
    ("com.zaxxer.hikari", &["sqlx"]),
    ("reactor.netty", &["reqwest", "hyper"]),
];

pub fn init(config: &Logging) -> anyhow::Result<()> {
    let format = || tracing_subscriber::fmt::layer().with_timer(ChronoLocal::new("%Y-%m-%dT%H:%M:%S%.3f%:z".into()));
    let console = format().with_ansi(io::stdout().is_terminal());
    let file = match &config.file {
        Some(path) => match RollingFile::open(path, config) {
            Ok(file) => Some(format().with_ansi(false).with_writer(Mutex::new(file))),
            // the original also continues without the file
            Err(e) => {
                eprintln!("Could not write logs to {}: {e}", path.display());
                None
            }
        },
        None => None,
    };
    let layers = console.and_then(file).with_filter(levels(config));
    tracing_subscriber::registry().with(layers).try_init()?;
    Ok(())
}

/// Names of Java packages are translated, other names are used as they are.
fn levels(config: &Logging) -> Targets {
    let level = |level: &LogLevel| match level {
        LogLevel::Trace => LevelFilter::TRACE,
        LogLevel::Debug => LevelFilter::DEBUG,
        LogLevel::Info => LevelFilter::INFO,
        LogLevel::Warn => LevelFilter::WARN,
        LogLevel::Error => LevelFilter::ERROR,
        LogLevel::Off => LevelFilter::OFF,
    };
    let default = config.levels.iter().find(|(name, _)| name.eq_ignore_ascii_case("root"));
    let mut targets = Targets::new().with_default(default.map_or(LevelFilter::INFO, |(_, l)| level(l)));
    // more precise names replace the others
    let mut loggers: Vec<_> = config.levels.iter().collect();
    loggers.sort_by_key(|(name, _)| name.len());
    for (name, value) in loggers {
        // names from environment variables are in lowercase
        let is_in = |package: &str| {
            let start = name.get(..package.len());
            start.is_some_and(|s| s.eq_ignore_ascii_case(package))
                && matches!(name.as_bytes().get(package.len()), None | Some(b'.'))
        };
        match TARGETS.iter().find(|(package, _)| is_in(package)) {
            Some((_, names)) => targets = targets.with_targets(names.iter().map(|n| (*n, level(value)))),
            None if name.contains('.') || name.eq_ignore_ascii_case("root") => {}
            None => targets = targets.with_target(name.as_str(), level(value)),
        }
    }
    targets
}

/// Same files as the `SizeAndTimeBasedRollingPolicy` of Logback: `komga.log`, then `komga.log.2020-01-31.0.gz`.
struct RollingFile {
    path: PathBuf,
    file: File,
    size: u64,
    date: NaiveDate,
    max_history: u32,
    max_file_size: u64,
    total_size_cap: u64,
}

impl RollingFile {
    fn open(path: &Path, config: &Logging) -> io::Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(path)?;
        let metadata = file.metadata()?;
        let modified = metadata.modified().map(chrono::DateTime::<Local>::from);
        let rolling = RollingFile {
            path: path.to_path_buf(),
            size: metadata.len(),
            // the logs of the last run can be from another day
            date: modified.map_or_else(|_| today(), |m| m.date_naive()),
            file,
            max_history: config.max_history,
            max_file_size: config.max_file_size,
            total_size_cap: config.total_size_cap,
        };
        if config.clean_history_on_start {
            rolling.clean_history();
        }
        Ok(rolling)
    }

    /// The files of the past, with their date and number.
    fn archives(&self) -> Vec<(NaiveDate, u32, PathBuf)> {
        let (Some(parent), Some(name)) = (self.path.parent(), self.path.file_name()) else {
            return vec![];
        };
        let prefix = format!("{}.", name.to_string_lossy());
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        let mut archives: Vec<_> = fs::read_dir(parent)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let (date, number) = name.strip_prefix(&prefix)?.strip_suffix(".gz")?.split_once('.')?;
                Some((date.parse().ok()?, number.parse().ok()?, entry.path()))
            })
            .collect();
        archives.sort();
        archives
    }

    fn roll(&mut self) -> io::Result<()> {
        let last = self
            .archives()
            .into_iter()
            .filter(|a| a.0 == self.date)
            .map(|a| a.1)
            .max();
        let number = last.map_or(0, |n| n + 1);
        let mut name = self.path.clone().into_os_string();
        name.push(format!(".{}.{number}", self.date));
        let rolled = PathBuf::from(name);
        fs::rename(&self.path, &rolled)?;
        self.file = OpenOptions::new().create(true).append(true).open(&self.path)?;
        self.size = 0;
        self.date = today();
        compress(&rolled)?;
        self.clean_history();
        Ok(())
    }

    fn clean_history(&self) {
        let mut total = 0;
        for (date, _, path) in self.archives().into_iter().rev() {
            total += fs::metadata(&path).map_or(0, |m| m.len());
            let is_old = self.max_history > 0 && (today() - date).num_days() > self.max_history as i64;
            if is_old || (self.total_size_cap > 0 && total > self.total_size_cap) {
                let _ = fs::remove_file(path);
            }
        }
    }
}

impl Write for RollingFile {
    fn write(&mut self, line: &[u8]) -> io::Result<usize> {
        let is_full = self.max_file_size > 0 && self.size >= self.max_file_size;
        if self.size > 0 && (is_full || self.date != today()) {
            self.roll()?;
        }
        self.date = today();
        let written = self.file.write(line)?;
        self.size += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

fn today() -> NaiveDate {
    Utc::now().with_timezone(&Local).date_naive()
}

fn compress(path: &Path) -> io::Result<()> {
    let mut name = path.as_os_str().to_owned();
    name.push(".gz");
    let mut encoder = GzEncoder::new(File::create(name)?, Compression::default());
    io::copy(&mut File::open(path)?, &mut encoder)?;
    encoder.finish()?;
    fs::remove_file(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::GzDecoder;
    use std::io::Read;
    use tracing::Level;

    fn config(levels: &[(&str, LogLevel)]) -> Logging {
        Logging {
            levels: levels.iter().map(|(name, level)| (name.to_string(), *level)).collect(),
            file: None,
            max_history: 7,
            max_file_size: 10,
            total_size_cap: 0,
            clean_history_on_start: true,
        }
    }

    #[test]
    fn names_of_java_loggers_are_translated() {
        let targets = levels(&config(&[
            ("org.gotson.komga.infrastructure.jooq.main.BookDao", LogLevel::Trace),
            ("org.gotson.komga", LogLevel::Debug),
            ("org.apache.activemq.audit", LogLevel::Off),
            ("root", LogLevel::Warn),
        ]));
        assert!(targets.would_enable("komga_server::web", &Level::DEBUG));
        assert!(!targets.would_enable("komga_server::web", &Level::TRACE));
        assert!(targets.would_enable("komga_db::dao::book", &Level::TRACE));
        assert!(targets.would_enable("sqlx::query", &Level::WARN));
        assert!(!targets.would_enable("sqlx::query", &Level::INFO));
        assert!(levels(&config(&[])).would_enable("sqlx::query", &Level::INFO));

        let name = "org.springframework.web.filter.commonsrequestloggingfilter";
        let targets = levels(&config(&[(name, LogLevel::Debug)]));
        assert!(
            targets.would_enable("requests", &Level::DEBUG) && !targets.would_enable("komga_server", &Level::DEBUG)
        );
    }

    #[test]
    fn rolls_and_cleans_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("logs/komga.log");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let old = directory.path().join("logs/komga.log.2020-01-31.0.gz");
        let other = directory.path().join("logs/komga.log.txt");
        fs::write(&old, "old").unwrap();
        fs::write(&other, "other").unwrap();
        let mut log = RollingFile::open(&path, &config(&[])).unwrap();
        assert!(!old.exists() && other.exists());

        for line in ["first line\n", "second line\n", "third line\n"] {
            log.write_all(line.as_bytes()).unwrap();
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), "third line\n");
        let archives = log.archives();
        assert_eq!(
            archives.iter().map(|a| (a.0, a.1)).collect::<Vec<_>>(),
            [(today(), 0), (today(), 1)]
        );
        let mut text = String::new();
        GzDecoder::new(File::open(&archives[1].2).unwrap())
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "second line\n");

        // the oldest ones go first
        log.total_size_cap = fs::metadata(&archives[1].2).unwrap().len();
        log.clean_history();
        assert_eq!(log.archives().iter().map(|a| a.1).collect::<Vec<_>>(), [1]);
    }
}
