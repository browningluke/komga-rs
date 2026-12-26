//! Sessions of users who logged in. Ports the package `infrastructure.session`, which uses Spring Session.
use chrono::TimeDelta;
use komga_core::Result;
use komga_core::model::now;
use komga_db::dao::session as dao;
use komga_db::{Conn, Db};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Duration;
use uuid::Uuid;

/// For sessions without a user, which only have to last until the end of the login. Anyone can create them.
const ANONYMOUS_TIMEOUT: TimeDelta = TimeDelta::hours(1);
/// For sessions which don't expire.
const FOREVER: TimeDelta = TimeDelta::days(100 * 365);

pub struct SessionRepository {
    db: Db,
    timeout: TimeDelta,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    /// What the client sends. It is a secret, only its hash is stored.
    pub id: String,
    pub user_id: Option<String>,
    pub attributes: SessionAttributes,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionAttributes {
    /// The user was changed since the login. Like in the original server, the next request is told about it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub expired: bool,
    /// A login with OAuth2 which is not finished.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authorization_request: Option<AuthorizationRequest>,
}

/// Ports `OAuth2AuthorizationRequest` of Spring Security.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuthorizationRequest {
    pub registration_id: String,
    pub redirect_uri: String,
    pub state: String,
    pub nonce: Option<String>,
    pub code_verifier: Option<String>,
}

impl SessionRepository {
    /// Without a timeout, sessions don't expire.
    pub fn new(db: Db, timeout: Option<Duration>) -> Self {
        let timeout = timeout.and_then(|t| TimeDelta::from_std(t).ok());
        SessionRepository {
            db,
            timeout: timeout.map_or(FOREVER, |t| t.min(FOREVER)),
        }
    }

    pub fn new_id() -> String {
        Uuid::new_v4().to_string()
    }

    /// Finds a session which is still valid, and keeps it alive.
    pub async fn find_by_id_or_null(&self, id: &str) -> Result<Option<Session>> {
        let key = hash(id);
        let session = dao::find_by_id_or_null(&mut self.db.read().await?, &key).await?;
        let now = now();
        let Some(session) = session.filter(|s| s.expiry_date > now) else {
            return Ok(None);
        };
        // not at each request, because writes are slow. The session can expire a bit earlier than it should
        let precision = (self.timeout / 20).min(TimeDelta::hours(1));
        if session.user_id.is_some() && now - session.last_access_date > precision {
            let expiry = now + self.timeout;
            dao::update_last_access(&mut self.db.write().await?, &key, now, expiry).await?;
        }
        Ok(Some(Session {
            id: id.to_string(),
            user_id: session.user_id,
            // unknown attributes are not a reason to fail, but then the user has to log in again
            attributes: serde_json::from_str(&session.attributes).unwrap_or(SessionAttributes {
                expired: true,
                ..SessionAttributes::default()
            }),
        }))
    }

    pub async fn create(&self, user_id: Option<&str>, attributes: SessionAttributes) -> Result<Session> {
        self.replace(None, user_id, attributes).await
    }

    /// Starts a new session instead of `old`. The id must change at login, because someone else could have chosen it.
    pub async fn replace(
        &self,
        old: Option<&Session>,
        user_id: Option<&str>,
        attributes: SessionAttributes,
    ) -> Result<Session> {
        let session = Session {
            id: Self::new_id(),
            user_id: user_id.map(String::from),
            attributes,
        };
        let now = now();
        let timeout = match user_id {
            Some(_) => self.timeout,
            None => self.timeout.min(ANONYMOUS_TIMEOUT),
        };
        let row = dao::Session {
            id: hash(&session.id),
            user_id: session.user_id.clone(),
            created_date: now,
            last_access_date: now,
            expiry_date: now + timeout,
            attributes: to_json(&session.attributes)?,
        };
        let mut c = self.db.begin().await?;
        if let Some(old) = old {
            dao::delete(&mut c, &hash(&old.id)).await?;
        }
        dao::insert(&mut c, &row).await?;
        c.commit().await?;
        Ok(session)
    }

    /// Returns false when another request changed the session in the meantime, then nothing is written.
    pub async fn update_attributes(&self, session: &Session, attributes: &SessionAttributes) -> Result<bool> {
        let (expected, attributes) = (to_json(&session.attributes)?, to_json(attributes)?);
        let mut c = self.db.write().await?;
        Ok(dao::update_attributes(&mut c, &hash(&session.id), &expected, &attributes).await?)
    }

    pub async fn delete_by_id(&self, id: &str) -> Result<()> {
        Ok(dao::delete(&mut self.db.write().await?, &hash(id)).await?)
    }

    /// Returns the number of sessions.
    pub async fn expire_by_user_id(&self, user_id: &str) -> Result<u64> {
        let attributes = to_json(&SessionAttributes {
            expired: true,
            ..SessionAttributes::default()
        })?;
        let mut c: Conn = self.db.write().await?;
        Ok(dao::update_attributes_by_user_id(&mut c, user_id, &attributes).await?)
    }

    /// `kept_id` is the session which stays, if there is one. Returns the number of deleted sessions.
    pub async fn delete_others_by_user_id(&self, user_id: &str, kept_id: Option<&str>) -> Result<u64> {
        let kept_id = kept_id.map(hash);
        let mut c = self.db.write().await?;
        Ok(dao::delete_others_by_user_id(&mut c, user_id, kept_id.as_deref()).await?)
    }

    /// Has to be called regularly.
    pub async fn clean_up_expired_sessions(&self) -> Result<()> {
        let count = dao::delete_expired(&mut self.db.write().await?, now()).await?;
        tracing::debug!("Cleaned up {count} expired sessions");
        Ok(())
    }
}

fn to_json(attributes: &SessionAttributes) -> Result<String> {
    serde_json::to_string(attributes).map_err(komga_core::Error::internal)
}

/// Someone who can read the database can't use the sessions.
fn hash(id: &str) -> String {
    hex::encode(Sha256::digest(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDateTime;
    use komga_db::migrate::migrate_sessions;
    use komga_db::{SqliteOptions, dao::session::Session as Row};

    async fn repository(timeout: Option<Duration>) -> SessionRepository {
        let db = Db::sqlite(SqliteOptions::default()).await.unwrap();
        migrate_sessions(&db).await.unwrap();
        SessionRepository::new(db, timeout)
    }

    async fn row(repository: &SessionRepository, id: &str) -> Row {
        let mut c = repository.db.read().await.unwrap();
        dao::find_by_id_or_null(&mut c, &hash(id)).await.unwrap().unwrap()
    }

    async fn set_dates(repository: &SessionRepository, id: &str, last_access: NaiveDateTime, expiry: NaiveDateTime) {
        let mut c = repository.db.write().await.unwrap();
        dao::update_last_access(&mut c, &hash(id), last_access, expiry)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn sessions_are_kept_alive_while_they_are_used() {
        let week = TimeDelta::days(7);
        let repository = repository(Some(Duration::from_secs(7 * 86400))).await;
        let session = repository
            .create(Some("user"), SessionAttributes::default())
            .await
            .unwrap();
        assert_eq!(session.id.len(), 36);
        let first = row(&repository, &session.id).await;
        assert_eq!(first.expiry_date - first.last_access_date, week);
        assert_eq!(first.attributes, "{}");

        // too soon to write
        let found = repository.find_by_id_or_null(&session.id).await.unwrap();
        assert_eq!(found, Some(session.clone()));
        assert_eq!(row(&repository, &session.id).await, first);

        let now = now();
        set_dates(
            &repository,
            &session.id,
            now - TimeDelta::hours(2),
            now + TimeDelta::hours(1),
        )
        .await;
        assert!(repository.find_by_id_or_null(&session.id).await.unwrap().is_some());
        assert!(row(&repository, &session.id).await.expiry_date >= now + week);

        set_dates(&repository, &session.id, now - week, now).await;
        assert_eq!(repository.find_by_id_or_null(&session.id).await.unwrap(), None);
        repository.clean_up_expired_sessions().await.unwrap();
        let mut c = repository.db.read().await.unwrap();
        assert_eq!(dao::find_by_id_or_null(&mut c, &hash(&session.id)).await.unwrap(), None);
    }

    #[tokio::test]
    async fn sessions_without_a_user_are_short() {
        for (timeout, expected) in [
            (None, ANONYMOUS_TIMEOUT),
            (Some(Duration::from_secs(60)), TimeDelta::seconds(60)),
        ] {
            let repository = repository(timeout).await;
            let session = repository.create(None, SessionAttributes::default()).await.unwrap();
            let row = row(&repository, &session.id).await;
            assert_eq!(row.expiry_date - row.created_date, expected);
        }
    }

    #[tokio::test]
    async fn sessions_of_a_user_can_be_expired() {
        let repository = repository(None).await;
        let new = |user: &'static str| repository.create(Some(user), SessionAttributes::default());
        let (a, b, other) = (
            new("a").await.unwrap(),
            new("a").await.unwrap(),
            new("b").await.unwrap(),
        );
        assert_eq!(repository.expire_by_user_id("a").await.unwrap(), 2);
        for (session, expired) in [(a, true), (b, true), (other, false)] {
            let found = repository.find_by_id_or_null(&session.id).await.unwrap().unwrap();
            assert_eq!(found.attributes.expired, expired);
        }
    }

    #[tokio::test]
    async fn other_sessions_of_a_user_can_be_deleted() {
        let repository = repository(None).await;
        let new = async |user| {
            let session = repository.create(Some(user), SessionAttributes::default()).await;
            session.unwrap().id
        };
        let (a, b, other) = (new("a").await, new("a").await, new("b").await);
        let exists = async |id| repository.find_by_id_or_null(id).await.unwrap().is_some();
        assert_eq!(repository.delete_others_by_user_id("a", Some(&a)).await.unwrap(), 1);
        assert!(exists(&a).await && !exists(&b).await && exists(&other).await);
        assert_eq!(repository.delete_others_by_user_id("a", None).await.unwrap(), 1);
        assert!(!exists(&a).await && exists(&other).await);
    }

    #[tokio::test]
    async fn old_sessions_are_replaced_and_attributes_are_used_once() {
        let repository = repository(None).await;
        let attributes = SessionAttributes {
            authorization_request: Some(AuthorizationRequest {
                registration_id: "a".into(),
                redirect_uri: "b".into(),
                state: "c".into(),
                nonce: None,
                code_verifier: None,
            }),
            ..SessionAttributes::default()
        };
        let old = repository.create(None, attributes).await.unwrap();
        assert_eq!(
            repository.find_by_id_or_null(&old.id).await.unwrap().as_ref(),
            Some(&old)
        );
        let empty = SessionAttributes::default();
        assert!(repository.update_attributes(&old, &empty).await.unwrap());
        assert!(!repository.update_attributes(&old, &empty).await.unwrap());

        let new = repository.replace(Some(&old), Some("user"), empty).await.unwrap();
        assert_ne!(new.id, old.id);
        assert_eq!(repository.find_by_id_or_null(&old.id).await.unwrap(), None);
        assert_eq!(
            repository.find_by_id_or_null(&new.id).await.unwrap().unwrap().user_id,
            Some("user".into())
        );
        repository.delete_by_id(&new.id).await.unwrap();
        assert_eq!(repository.find_by_id_or_null(&new.id).await.unwrap(), None);
    }
}
