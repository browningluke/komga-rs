//! Finds kepubify. Ports the configuration part of `KepubConverter.kt`, the conversion is in
//! [`komga_media::kepub_converter`].
use crate::settings::SettingsProvider;
use komga_media::kepub_converter::is_executable;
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
    is_available: bool,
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
        self.state().is_available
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
/// Like the original, an invalid setting is still shown as the current path, even if the configuration is valid.
fn find(setting: Option<&str>, configuration: Option<&str>) -> State {
    let not_blank = |path: &&str| !path.trim().is_empty();
    let configuration = configuration.filter(not_blank);
    let Some(path) = setting.filter(not_blank) else {
        return configuration.map_or_else(State::default, |c| find(Some(c), None));
    };
    let is_available = if is_executable(Path::new(path)) {
        tracing::info!("Kepub conversion available. kepubify path: {path}");
        true
    } else {
        tracing::warn!("kepubify path is not executable, not found or not valid: {path}");
        configuration.is_some_and(|c| find(Some(c), None).is_available)
    };
    State {
        kepubify_path: Some(path.into()),
        is_available,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::databases;
    use std::time::Duration;

    #[test]
    fn the_setting_is_used_before_the_configuration() {
        for (setting, configuration, path, is_available) in [
            (None, None, None, false),
            (Some(" "), None, None, false),
            (None, Some("true"), Some("true"), true),
            (Some("/nope"), None, Some("/nope"), false),
            (Some("/nope"), Some("true"), Some("/nope"), true),
            (Some("true"), Some("/nope"), Some("true"), true),
        ] {
            let expected = State {
                kepubify_path: path.map(PathBuf::from),
                is_available,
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
