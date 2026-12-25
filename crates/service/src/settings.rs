//! Settings which users change in the web interface. Ports `KomgaSettingsProvider.kt` and `SettingChangedEvent.kt`.
use komga_core::model::ThumbnailSize;
use komga_db::dao::server_settings as dao;
use komga_db::{Conn, Db, Result};
use rand::distr::{Alphanumeric, SampleString};
use std::sync::Arc;
use tokio::sync::{Mutex, watch};

#[derive(Clone, PartialEq, Eq)]
pub struct Settings {
    pub delete_empty_collections: bool,
    pub delete_empty_read_lists: bool,
    /// Secret, signs the remember-me cookies.
    pub remember_me_key: String,
    pub remember_me_duration_days: i32,
    pub thumbnail_size: ThumbnailSize,
    pub task_pool_size: i32,
    pub server_port: Option<i32>,
    pub server_context_path: Option<String>,
    pub kobo_proxy: bool,
    pub kobo_port: Option<i32>,
    pub kepubify_path: Option<String>,
    pub next_ui_as_default: bool,
}

/// Cheap to clone.
#[derive(Clone)]
pub struct SettingsProvider(Arc<Inner>);

struct Inner {
    db: Db,
    current: watch::Sender<Arc<Settings>>,
    /// Held while saving.
    updating: Mutex<()>,
}

pub fn random_remember_me_key() -> String {
    Alphanumeric.sample_string(&mut rand::rng(), 32)
}

impl SettingsProvider {
    /// Reads the settings from the main database, which must be migrated.
    pub async fn load(db: Db) -> Result<Self> {
        let mut c = db.begin().await?;
        let settings = read(&mut c).await?;
        c.commit().await?;
        Ok(SettingsProvider(Arc::new(Inner {
            db,
            current: watch::Sender::new(Arc::new(settings)),
            updating: Mutex::new(()),
        })))
    }

    pub fn get(&self) -> Arc<Settings> {
        self.0.current.borrow().clone()
    }

    /// Notified after each change, to compare the values which matter.
    pub fn subscribe(&self) -> watch::Receiver<Arc<Settings>> {
        self.0.current.subscribe()
    }

    /// Saves the values which are different after `change`, all or none of them.
    pub async fn update(&self, change: impl FnOnce(&mut Settings)) -> Result<Arc<Settings>> {
        let _updating = self.0.updating.lock().await;
        let old = self.get();
        let mut new = Settings::clone(&old);
        change(&mut new);
        if new == *old {
            return Ok(old);
        }
        let mut c = self.0.db.begin().await?;
        write(&mut c, &old, &new).await?;
        c.commit().await?;
        let new = Arc::new(new);
        self.0.current.send_replace(new.clone());
        Ok(new)
    }
}

async fn read(c: &mut Conn) -> Result<Settings> {
    let remember_me_key = match dao::get_setting_by_key(c, "REMEMBER_ME_KEY").await? {
        Some(key) => key,
        None => {
            let key = random_remember_me_key();
            dao::save_setting(c, "REMEMBER_ME_KEY", &key).await?;
            key
        }
    };
    let thumbnail_size = dao::get_setting_by_key(c, "THUMBNAIL_SIZE").await?;
    let kepubify_path = dao::get_setting_by_key(c, "KEPUBIFY_PATH").await?;
    Ok(Settings {
        delete_empty_collections: bool(c, "DELETE_EMPTY_COLLECTIONS").await?,
        delete_empty_read_lists: bool(c, "DELETE_EMPTY_READLISTS").await?,
        remember_me_key,
        remember_me_duration_days: dao::get_int_by_key(c, "REMEMBER_ME_DURATION").await?.unwrap_or(365),
        thumbnail_size: thumbnail_size
            .and_then(|s| s.parse().ok())
            .unwrap_or(ThumbnailSize::Default),
        task_pool_size: dao::get_int_by_key(c, "TASK_POOL_SIZE").await?.unwrap_or(1),
        server_port: dao::get_int_by_key(c, "SERVER_PORT").await?,
        server_context_path: dao::get_setting_by_key(c, "SERVER_CONTEXT_PATH").await?,
        kobo_proxy: bool(c, "KOBO_PROXY").await?,
        kobo_port: dao::get_int_by_key(c, "KOBO_PORT").await?,
        kepubify_path: kepubify_path.filter(|p| !p.trim().is_empty()),
        next_ui_as_default: bool(c, "NEXTUI_AS_DEFAULT").await?,
    })
}

async fn bool(c: &mut Conn, key: &str) -> Result<bool> {
    Ok(dao::get_boolean_by_key(c, key).await?.unwrap_or(false))
}

async fn write(c: &mut Conn, old: &Settings, new: &Settings) -> Result<()> {
    let text = |v: &Option<String>| v.clone();
    let number = |v: Option<i32>| v.map(|v| v.to_string());
    // `None` deletes the setting
    let values = |s: &Settings| {
        [
            ("DELETE_EMPTY_COLLECTIONS", Some(s.delete_empty_collections.to_string())),
            ("DELETE_EMPTY_READLISTS", Some(s.delete_empty_read_lists.to_string())),
            ("REMEMBER_ME_KEY", Some(s.remember_me_key.clone())),
            ("REMEMBER_ME_DURATION", number(Some(s.remember_me_duration_days))),
            ("THUMBNAIL_SIZE", Some(s.thumbnail_size.to_string())),
            ("TASK_POOL_SIZE", number(Some(s.task_pool_size))),
            ("SERVER_PORT", number(s.server_port)),
            ("SERVER_CONTEXT_PATH", text(&s.server_context_path)),
            ("KOBO_PROXY", Some(s.kobo_proxy.to_string())),
            ("KOBO_PORT", number(s.kobo_port)),
            ("KEPUBIFY_PATH", text(&s.kepubify_path)),
            ("NEXTUI_AS_DEFAULT", Some(s.next_ui_as_default.to_string())),
        ]
    };
    for ((key, old), (_, new)) in values(old).into_iter().zip(values(new)) {
        match new {
            _ if old == new => {}
            Some(value) => dao::save_setting(c, key, value).await?,
            None => dao::delete_setting(c, key).await?,
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use komga_db::SqliteOptions;
    use komga_db::migrate::{Placeholders, migrate_main};

    #[tokio::test]
    async fn settings_are_saved_and_subscribers_notified() {
        let db = Db::sqlite(SqliteOptions::default()).await.unwrap();
        migrate_main(&db, &Placeholders::default()).await.unwrap();
        let provider = SettingsProvider::load(db.clone()).await.unwrap();
        let initial = provider.get();
        assert!(initial.delete_empty_collections);
        // created by the migrations
        assert_eq!(initial.remember_me_key.len(), 64);
        assert_eq!((initial.task_pool_size, initial.server_port), (1, None));

        let mut changes = provider.subscribe();
        let update = |s: &mut Settings| {
            s.server_port = Some(8080);
            s.delete_empty_collections = false;
            s.thumbnail_size = ThumbnailSize::Xlarge;
        };
        provider.update(update).await.unwrap();
        assert!(changes.has_changed().unwrap());
        assert_eq!(changes.borrow_and_update().server_port, Some(8080));
        // nothing is different
        provider.update(update).await.unwrap();
        assert!(!changes.has_changed().unwrap());

        let reloaded = SettingsProvider::load(db.clone()).await.unwrap();
        assert!(reloaded.get() == provider.get());
        provider.update(|s| s.server_port = None).await.unwrap();
        let reloaded = SettingsProvider::load(db.clone()).await.unwrap().get();
        assert_eq!(reloaded.server_port, None);
        assert_eq!(reloaded.remember_me_key, initial.remember_me_key);

        dao::delete_setting(&mut db.write().await.unwrap(), "REMEMBER_ME_KEY")
            .await
            .unwrap();
        let key = SettingsProvider::load(db.clone())
            .await
            .unwrap()
            .get()
            .remember_me_key
            .clone();
        assert_eq!(key.len(), 32);
        let reloaded = SettingsProvider::load(db).await.unwrap().get();
        assert_eq!(reloaded.remember_me_key, key);
    }
}
