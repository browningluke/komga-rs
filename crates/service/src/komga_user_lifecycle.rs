//! Ports `KomgaUserLifecycle.kt` and `ApiKeyGenerator.kt`.
use crate::events::EventPublisher;
use crate::password_encoder::{PasswordEncoder, encode_token};
use crate::session_repository::SessionRepository;
use komga_core::event::DomainEvent;
use komga_core::model::{ApiKey, KomgaUser, now};
use komga_core::{Error, Result, tsid};
use komga_db::Db;
use komga_db::dao::{authentication_activity, client_settings, komga_user, read_progress, sync_point};
use std::sync::Arc;
use uuid::Uuid;

pub struct KomgaUserLifecycle {
    db: Db,
    sessions: Arc<SessionRepository>,
    password_encoder: PasswordEncoder,
    events: EventPublisher,
}

impl KomgaUserLifecycle {
    pub fn new(
        db: Db,
        sessions: Arc<SessionRepository>,
        password_encoder: PasswordEncoder,
        events: EventPublisher,
    ) -> Self {
        KomgaUserLifecycle {
            db,
            sessions,
            password_encoder,
            events,
        }
    }

    pub async fn update_password(&self, user: &KomgaUser, new_password: &str, expire_sessions: bool) -> Result<()> {
        tracing::info!("Changing password for user {}", user.email);
        let updated_user = KomgaUser {
            password: self.password_encoder.encode(new_password).await?,
            ..user.clone()
        };
        let mut c = self.db.begin().await?;
        komga_user::update(&mut c, &updated_user).await?;
        c.commit().await?;
        self.updated(updated_user, expire_sessions).await
    }

    /// The password is not changed.
    pub async fn update_user(&self, user: KomgaUser) -> Result<()> {
        let mut c = self.db.begin().await?;
        let Some(existing) = komga_user::find_by_id_or_null(&mut c, &user.id).await? else {
            let message = format!("User doesn't exist, cannot update: {user:?}");
            return Err(Error::InvalidArgument(message));
        };
        // sets are equal in any order
        let expire_sessions = existing.roles != user.roles
            || existing.restrictions != user.restrictions
            || existing.shared_all_libraries != user.shared_all_libraries
            || existing.shared_libraries_ids != user.shared_libraries_ids;
        let to_update = KomgaUser {
            password: existing.password,
            ..user
        };
        tracing::info!("Update user: {to_update:?}");
        komga_user::update(&mut c, &to_update).await?;
        c.commit().await?;
        self.updated(to_update, expire_sessions).await
    }

    async fn updated(&self, user: KomgaUser, expire_session: bool) -> Result<()> {
        if expire_session {
            self.expire_sessions(&user).await?;
        }
        self.events.publish(DomainEvent::UserUpdated { user, expire_session });
        Ok(())
    }

    pub async fn count_users(&self) -> Result<i64> {
        Ok(komga_user::count(&mut self.db.read().await?).await?)
    }

    /// `password` of the user is in plain text.
    pub async fn create_user(&self, user: KomgaUser) -> Result<KomgaUser> {
        let user = KomgaUser {
            password: self.password_encoder.encode(&user.password).await?,
            ..user
        };
        let mut c = self.db.begin().await?;
        if komga_user::exists_by_email_ignore_case(&mut c, &user.email).await? {
            return Err(Error::UserEmailAlreadyExists {
                message: format!("A user with the same email already exists: {}", user.email),
                code: String::new(),
            });
        }
        komga_user::insert(&mut c, &user).await?;
        let created_user = komga_user::find_by_id_or_null(&mut c, &user.id).await?;
        let created_user = created_user.ok_or_else(|| Error::internal("the new user was not found"))?;
        c.commit().await?;
        tracing::info!("User created: {created_user:?}");
        Ok(created_user)
    }

    pub async fn delete_user(&self, user: &KomgaUser) -> Result<()> {
        tracing::info!("Deleting user: {user:?}");
        let mut c = self.db.begin().await?;
        client_settings::delete_by_user_id(&mut c, &user.id).await?;
        read_progress::delete_by_user_id(&mut c, &user.id).await?;
        authentication_activity::delete_by_user(&mut c, user).await?;
        sync_point::delete_by_user_id(&mut c, &user.id).await?;
        komga_user::delete(&mut c, &user.id).await?;
        c.commit().await?;
        // the original doesn't use `UserDeleted`
        self.updated(user.clone(), true).await
    }

    pub async fn expire_sessions(&self, user: &KomgaUser) -> Result<()> {
        let count = self.sessions.expire_by_user_id(&user.id).await?;
        tracing::info!("Expired {count} sessions of user: {}", user.email);
        Ok(())
    }

    /// Returns the key in plain text, which is not stored, or `None` if a unique one could not be generated.
    pub async fn create_api_key(&self, user: &KomgaUser, comment: &str) -> Result<Option<ApiKey>> {
        // the format of `ApiKeyGenerator`
        let generate = || Uuid::new_v4().simple().to_string();
        self.create_generated_api_key(user, comment, generate).await
    }

    async fn create_generated_api_key(
        &self,
        user: &KomgaUser,
        comment: &str,
        generate: impl Fn() -> String,
    ) -> Result<Option<ApiKey>> {
        let comment = comment.trim();
        for attempt in 1..=10 {
            let now = now();
            let plain_text_key = ApiKey {
                id: tsid::new_id(),
                user_id: user.id.clone(),
                key: generate(),
                comment: comment.to_string(),
                created_date: now,
                last_modified_date: now,
            };
            let encoded = ApiKey {
                key: encode_token(&plain_text_key.key),
                ..plain_text_key.clone()
            };
            let mut c = self.db.begin().await?;
            if komga_user::exists_api_key_by_comment_and_user_id(&mut c, comment, &user.id).await? {
                return Err(Error::DuplicateName {
                    message: "api key comment already exists for this user".into(),
                    code: "ERR_1034".into(),
                });
            }
            match komga_user::insert_api_key(&mut c, &encoded).await {
                Ok(()) => {
                    c.commit().await?;
                    return Ok(Some(plain_text_key));
                }
                Err(e) if e.is_unique_violation() => {
                    tracing::debug!("Failed to generate unique api key, attempt #{attempt}");
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_repository::SessionAttributes;
    use crate::tests::databases;
    use komga_core::model::{AuthenticationActivity, ContentRestrictions, UserRole};
    use komga_core::page::Pageable;

    struct Fixture {
        db: Db,
        sessions: Arc<SessionRepository>,
        lifecycle: KomgaUserLifecycle,
        events: EventPublisher,
    }

    async fn fixture() -> Fixture {
        let databases = databases().await;
        let sessions = Arc::new(SessionRepository::new(databases.sessions, None));
        let events = EventPublisher::default();
        let encoder = PasswordEncoder::default();
        Fixture {
            lifecycle: KomgaUserLifecycle::new(databases.main.clone(), sessions.clone(), encoder, events.clone()),
            db: databases.main,
            sessions,
            events,
        }
    }

    impl Fixture {
        async fn user(&self, email: &str) -> KomgaUser {
            let user = KomgaUser::new(email, "password");
            self.lifecycle.create_user(user).await.unwrap()
        }

        async fn find(&self, user: &KomgaUser) -> Option<KomgaUser> {
            let mut c = self.db.read().await.unwrap();
            komga_user::find_by_id_or_null(&mut c, &user.id).await.unwrap()
        }

        /// Whether the change of the user expires sessions, which is also in the event.
        async fn expires(&self, user: &KomgaUser, change: impl AsyncFnOnce()) -> bool {
            let session = self.sessions.create(Some(&user.id), SessionAttributes::default());
            let session = session.await.unwrap();
            let mut events = self.events.subscribe();
            change().await;
            let event = events.try_recv().unwrap();
            let DomainEvent::UserUpdated { expire_session, .. } = *event else {
                panic!("{event:?}");
            };
            let session = self.sessions.find_by_id_or_null(&session.id).await.unwrap().unwrap();
            assert_eq!(session.attributes.expired, expire_session);
            expire_session
        }
    }

    #[tokio::test]
    async fn given_existing_api_key_when_api_key_cannot_be_uniquely_generated_then_it_returns_null() {
        let f = fixture().await;
        let (user1, user2) = (f.user("user1@example.org").await, f.user("user2@example.org").await);
        let create = |user, comment| {
            f.lifecycle
                .create_generated_api_key(user, comment, || "same".to_string())
        };
        assert!(create(&user1, "test key").await.unwrap().is_some());
        assert_eq!(create(&user1, "test key 2").await.unwrap(), None);
        assert_eq!(create(&user2, "test key 3").await.unwrap(), None);
    }

    #[tokio::test]
    async fn given_existing_api_key_comment_when_api_key_with_same_comment_is_generated_then_it_throws_exception() {
        let f = fixture().await;
        let (user1, user2) = (f.user("user1@example.org").await, f.user("user2@example.org").await);
        let key = f.lifecycle.create_api_key(&user1, "test").await.unwrap().unwrap();
        assert!(key.key.len() == 32 && key.key.bytes().all(|b| b.is_ascii_hexdigit()));
        for comment in ["test", "TEST", " test "] {
            let error = f.lifecycle.create_api_key(&user1, comment).await.unwrap_err();
            assert_eq!(error.code(), "ERR_1034", "{comment}");
        }
        assert!(f.lifecycle.create_api_key(&user2, "test").await.unwrap().is_some());

        let mut c = f.db.read().await.unwrap();
        let stored = komga_user::find_api_key_by_user_id(&mut c, &user1.id).await.unwrap();
        assert_eq!(stored[0].key, encode_token(&key.key));
        assert!(!format!("{key:?}").contains(&key.key));
    }

    #[tokio::test]
    async fn emails_are_unique_without_case() {
        let f = fixture().await;
        let user = f.user("user@example.org").await;
        assert!(user.password.starts_with("$2a$10$"));
        assert!(!format!("{user:?}").contains(&user.password));
        let same = KomgaUser::new("USER@example.org", "x");
        let error = f.lifecycle.create_user(same).await.unwrap_err();
        assert!(matches!(error, Error::UserEmailAlreadyExists { .. }));
        assert_eq!(f.lifecycle.count_users().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn sessions_expire_when_the_rights_of_a_user_change() {
        let f = fixture().await;
        let user = f.user("user@example.org").await;
        let update = async |change: fn(&mut KomgaUser)| {
            let mut updated = f.find(&user).await.unwrap();
            change(&mut updated);
            updated.password = "ignored".into();
            f.expires(&user, async || f.lifecycle.update_user(updated).await.unwrap())
                .await
        };
        assert!(!update(|_| {}).await);
        assert!(!update(|u| u.roles.reverse()).await);
        assert!(update(|u| u.roles = [UserRole::Admin].into()).await);
        assert!(update(|u| u.restrictions = ContentRestrictions::new(None, ["a"], ["b"])).await);
        assert!(update(|u| u.shared_all_libraries = false).await);
        assert_eq!(f.find(&user).await.unwrap().password, user.password);

        let password = |expire| f.lifecycle.update_password(&user, "new", expire);
        assert!(!f.expires(&user, async || password(false).await.unwrap()).await);
        assert!(f.expires(&user, async || password(true).await.unwrap()).await);
        assert_ne!(f.find(&user).await.unwrap().password, user.password);

        let unknown = KomgaUser::new("unknown@example.org", "");
        assert!(f.lifecycle.update_user(unknown).await.is_err());
    }

    #[tokio::test]
    async fn deleting_a_user_deletes_everything_about_them() {
        let f = fixture().await;
        let user = f.user("user@example.org").await;
        f.lifecycle.create_api_key(&user, "test").await.unwrap();
        let mut c = f.db.begin().await.unwrap();
        client_settings::save_for_user(&mut c, &user.id, "a", "b")
            .await
            .unwrap();
        let activity = AuthenticationActivity {
            user_id: None,
            email: Some(user.email.clone()),
            api_key_id: None,
            api_key_comment: None,
            ip: None,
            user_agent: None,
            success: false,
            error: None,
            date_time: now(),
            source: None,
        };
        authentication_activity::insert(&mut c, &activity).await.unwrap();
        c.commit().await.unwrap();

        let delete = async || f.lifecycle.delete_user(&user).await.unwrap();
        assert!(f.expires(&user, delete).await);
        assert_eq!(f.find(&user).await, None);
        let mut c = f.db.read().await.unwrap();
        let activities = authentication_activity::find_all(&mut c, &Pageable::default()).await;
        assert!(activities.unwrap().content.is_empty());
        let settings = client_settings::find_all_user(&mut c, &user.id).await.unwrap();
        assert!(settings.is_empty());
    }
}
