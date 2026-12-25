//! Who logged in, or tried to. Ports `AuthenticationActivityCleanupController.kt`, and the part of `LoginListener.kt`
//! which writes in the database.
use chrono::Months;
use komga_core::Result;
use komga_core::model::{AuthenticationActivity, now};
use komga_db::Db;
use komga_db::dao::{authentication_activity as dao, komga_user};
use tokio::sync::mpsc::{Receiver, Sender, channel};

/// Requests wait when this many activities are not written yet.
const QUEUE_SIZE: usize = 1024;

/// Writes in the background, because each request with an API key is an activity. Cheap to clone.
#[derive(Clone)]
pub struct AuthenticationActivityRecorder(Sender<AuthenticationActivity>);

impl AuthenticationActivityRecorder {
    pub fn start(db: Db) -> Self {
        let (sender, receiver) = channel(QUEUE_SIZE);
        tokio::spawn(write(db, receiver));
        AuthenticationActivityRecorder(sender)
    }

    /// The user of a failed login is found from the email.
    pub async fn record(&self, activity: AuthenticationActivity) {
        tracing::debug!("{activity:?}");
        // only fails when the server stops
        let _ = self.0.send(activity).await;
    }
}

async fn write(db: Db, mut receiver: Receiver<AuthenticationActivity>) {
    let mut activities = vec![];
    while receiver.recv_many(&mut activities, QUEUE_SIZE).await > 0 {
        if let Err(e) = insert_all(&db, &mut activities).await {
            tracing::error!("Could not save authentication activity: {e}");
        }
        activities.clear();
    }
}

async fn insert_all(db: &Db, activities: &mut [AuthenticationActivity]) -> Result<()> {
    let mut c = db.begin().await?;
    for activity in activities {
        if let (None, Some(email)) = (&activity.user_id, &activity.email) {
            let user = komga_user::find_by_email_ignore_case_or_null(&mut c, email).await?;
            activity.user_id = user.map(|u| u.id);
        }
        dao::insert(&mut c, activity).await?;
    }
    c.commit().await?;
    Ok(())
}

/// Has to be called every day.
pub async fn cleanup(db: &Db) -> Result<()> {
    let older_than = now() - Months::new(1);
    tracing::info!("Remove authentication activity older than {older_than} (UTC)");
    dao::delete_older_than(&mut db.write().await?, older_than).await?;
    Ok(())
}
