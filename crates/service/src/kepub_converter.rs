//! Ports `KepubConverter.kt`. The program is started by [`komga_media::kepub_converter`].
use crate::book_lifecycle::save_kepub_size;
use crate::services::{Services, blocking};
use crate::settings::SettingsProvider;
use komga_core::model::{BookWithMedia, MediaType};
use komga_core::{Error, Result};
use komga_media::kepub_converter::{convert_epub_to_kepub as convert, is_executable};
use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError, RwLock};
use tokio::task::spawn_blocking;

/// Cheap to clone.
#[derive(Clone)]
pub struct KepubConverter(Arc<Inner>);

struct Inner {
    configuration_path: Option<String>,
    state: RwLock<State>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct State {
    kepubify_path: Option<PathBuf>,
    /// The one which is used, if there is any.
    program: Option<PathBuf>,
}

impl KepubConverter {
    /// Returns once the converter is ready, and then follows the changes of the setting.
    pub async fn start(settings: &SettingsProvider, configuration_path: Option<String>) -> Self {
        let converter = KepubConverter(Arc::new(Inner {
            configuration_path,
            state: RwLock::default(),
        }));
        let mut changes = settings.subscribe();
        let mut path = changes.borrow_and_update().kepubify_path.clone();
        if path.is_none() && converter.0.configuration_path.is_none() {
            tracing::info!("Kepub conversion unavailable. kepubify path is not set");
        }
        converter.configure_kepubify(path.clone()).await;
        let background = converter.clone();
        tokio::spawn(async move {
            while changes.changed().await.is_ok() {
                let new = changes.borrow_and_update().kepubify_path.clone();
                if new != path {
                    path = new;
                    background.configure_kepubify(path.clone()).await;
                }
            }
        });
        converter
    }

    /// `komga.kobo.kepubify-path`
    pub fn kepubify_configuration_path(&self) -> Option<&str> {
        self.0.configuration_path.as_deref()
    }

    pub fn kepubify_path(&self) -> Option<PathBuf> {
        self.state().kepubify_path
    }

    pub fn is_available(&self) -> bool {
        self.state().program.is_some()
    }

    /// The program, if conversion is available.
    pub fn program(&self) -> Option<PathBuf> {
        self.state().program
    }

    fn state(&self) -> State {
        self.0.state.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    async fn configure_kepubify(&self, setting: Option<String>) {
        let configuration = self.0.configuration_path.clone();
        // may run the program
        match spawn_blocking(move || find(setting.as_deref(), configuration.as_deref())).await {
            Ok(state) => *self.0.state.write().unwrap_or_else(PoisonError::into_inner) = state,
            Err(e) => tracing::error!("Could not configure kepubify: {e}"),
        }
    }
}

/// The setting is used first, then the configuration.
///
/// Like the original, an invalid setting is still shown as the current path, even if the program of the configuration is used.
fn find(setting: Option<&str>, configuration: Option<&str>) -> State {
    let not_blank = |path: &&str| !path.trim().is_empty();
    let configuration = configuration.filter(not_blank);
    let Some(path) = setting.filter(not_blank) else {
        return configuration.map_or_else(State::default, |c| find(Some(c), None));
    };
    let program = if is_executable(Path::new(path)) {
        tracing::info!("Kepub conversion available. kepubify path: {path}");
        Some(path.into())
    } else {
        tracing::warn!("kepubify path is not executable, not found or not valid: {path}");
        configuration.and_then(|c| find(Some(c), None).program)
    };
    State {
        kepubify_path: Some(path.into()),
        program,
    }
}

/// Converts a book, and saves its new size for the synchronization with Kobo devices. The name of the file is made from
/// the one of the book. Returns None if the conversion failed, and [`Error::InvalidArgument`] if the book can't be
/// converted.
pub async fn convert_epub_to_kepub(
    s: &Services,
    book: &BookWithMedia,
    destination_dir: &Path,
) -> Result<Option<PathBuf>> {
    let path = book.book.path();
    let refuse = |reason: &str| Err(Error::InvalidArgument(format!("{reason}: {}", path.display())));
    if book.media.media_type.as_deref() != Some(MediaType::Epub.as_str()) {
        return refuse("Cannot convert, not an EPUB");
    }
    if book.media.epub_is_kepub {
        return refuse("Cannot convert, EPUB is already a KEPUB");
    }
    let Some(kepubify) = s.kepub_converter.program() else {
        let message = "Kepub conversion is not available, kepubify path may not be set, or may be invalid";
        return Err(Error::IllegalState(message.to_owned()));
    };
    let destination_dir = destination_dir.to_owned();
    let converted = blocking(move || {
        if !path.exists() {
            let message = format!("Source file does not exist: {}", path.display());
            return Err(Error::InvalidArgument(message));
        }
        let converted = convert(&kepubify, &path, &destination_dir)?;
        let size = converted.metadata()?.len();
        Ok((converted, size))
    });
    let (converted, size) = match converted.await {
        Ok(converted) => converted,
        Err(e @ Error::InvalidArgument(_)) => return Err(e),
        Err(e) => {
            tracing::error!("Could not convert {}: {e}", book.book.url);
            return Ok(None);
        }
    };
    let mut c = s.begin().await?;
    save_kepub_size(&mut c, &book.book.id, size).await?;
    c.commit().await?;
    Ok(Some(converted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::databases;
    use std::time::Duration;

    #[test]
    fn the_setting_is_used_before_the_configuration() {
        for (setting, configuration, path, program) in [
            (None, None, None, None),
            (Some(" "), None, None, None),
            (None, Some("true"), Some("true"), Some("true")),
            (Some("/nope"), None, Some("/nope"), None),
            (Some("/nope"), Some("true"), Some("/nope"), Some("true")),
            (Some("true"), Some("/nope"), Some("true"), Some("true")),
        ] {
            let expected = State {
                kepubify_path: path.map(PathBuf::from),
                program: program.map(PathBuf::from),
            };
            assert_eq!(find(setting, configuration), expected, "{setting:?} {configuration:?}");
        }
    }

    #[tokio::test]
    async fn follows_the_setting() {
        let settings = SettingsProvider::load(databases().await.main).await.unwrap();
        let converter = KepubConverter::start(&settings, None).await;
        assert!(!converter.is_available());
        let change = settings.update(|s| s.kepubify_path = Some("true".into()));
        change.await.unwrap();
        let wait = async {
            while !converter.is_available() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(10), wait).await.unwrap();
    }
}
