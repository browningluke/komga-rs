//! Work which is done at startup and then regularly, for users and sessions.
//! Ports `ListUsersRunner.kt`, `PasswordResetRunner.kt`, and the schedule of the cleanups.
use crate::state::AppState;
use komga_core::Result;
use komga_db::dao::komga_user;
use komga_service::{authentication_activity, initial_users};
use std::collections::BTreeSet;
use std::time::Duration;

/// Has to be done before requests are accepted. `arguments` are the ones of the process.
pub async fn on_startup(state: &AppState, arguments: &[String]) -> Result<()> {
    list_users(state, arguments).await?;
    reset_passwords(state, arguments).await?;
    initial_users::create_initial_user_on_startup_if_none_exist(&state.user_lifecycle, &state.config.profiles).await
}

pub fn start(state: &AppState) {
    repeat(state, Duration::from_secs(24 * 3600), async |state| {
        authentication_activity::cleanup(&state.db).await
    });
    repeat(state, Duration::from_secs(3600), async |state| {
        state.sessions.clean_up_expired_sessions().await
    });
}

/// The first time is now.
fn repeat<F>(state: &AppState, period: Duration, task: impl Fn(AppState) -> F + Send + 'static)
where
    F: Future<Output = Result<()>> + Send,
{
    let state = state.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(period);
        loop {
            tokio::select! {
                _ = interval.tick() => {}
                _ = state.shutdown.cancelled() => return,
            }
            if let Err(e) = task(state.clone()).await {
                tracing::error!("Unexpected error in a scheduled task: {e}");
            }
        }
    });
}

/// Same as `ApplicationArguments.getOptionValues`: all the values of `--name=value`. `None` if it's not there.
fn option_values<'a>(arguments: &'a [String], name: &str) -> Option<Vec<&'a str>> {
    let mut found = None;
    for argument in arguments.iter().filter_map(|a| a.strip_prefix("--")) {
        let (key, value) = argument.split_once('=').map_or((argument, None), |(k, v)| (k, Some(v)));
        if key == name {
            found.get_or_insert_with(Vec::new).extend(value);
        }
    }
    found
}

async fn list_users(state: &AppState, arguments: &[String]) -> Result<()> {
    if option_values(arguments, "list-users").is_none() {
        return Ok(());
    }
    let users = komga_user::find_all(&mut state.db.read().await?).await?;
    let emails: Vec<_> = users.into_iter().map(|u| u.email).collect();
    match emails[..] {
        [] => tracing::info!("No users exist yet"),
        _ => tracing::info!("Here is a list of all users: [{}]", emails.join(", ")),
    }
    Ok(())
}

async fn reset_passwords(state: &AppState, arguments: &[String]) -> Result<()> {
    let new_password = option_values(arguments, "newpassword").and_then(|v| v.first().copied());
    let reset_for: BTreeSet<&str> = option_values(arguments, "reset")
        .unwrap_or_default()
        .into_iter()
        .collect();
    let new_password = match (reset_for.is_empty(), new_password) {
        (true, None) => return Ok(()),
        (false, Some(password)) => password,
        _ => {
            tracing::warn!(
                "You need to specify both '--reset=user@domain.com' and '--newpassword=YourNewPassword'"
            );
            return Ok(());
        }
    };
    if new_password.trim().is_empty() {
        tracing::warn!("The new password must not be blank");
        return Ok(());
    }
    for email in reset_for {
        let user = komga_user::find_by_email_ignore_case_or_null(&mut state.db.read().await?, email).await?;
        match user {
            Some(user) => {
                tracing::info!("Reset password for user: {}", user.email);
                state.user_lifecycle.update_password(&user, new_password, true).await?;
            }
            None => tracing::warn!("User does not exist: {email}"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_like_spring() {
        let arguments = ["--reset=a", "reset=b", "--reset=c=d", "--list-users", "--newpassword="].map(String::from);
        assert_eq!(option_values(&arguments, "reset"), Some(vec!["a", "c=d"]));
        assert_eq!(option_values(&arguments, "list-users"), Some(vec![]));
        assert_eq!(option_values(&arguments, "newpassword"), Some(vec![""]));
        assert_eq!(option_values(&arguments, "other"), None);
    }
}
