//! Users created without claiming the server. Ports `InitialUserController.kt`.
use crate::komga_user_lifecycle::KomgaUserLifecycle;
use komga_core::Result;
use komga_core::model::{KomgaUser, UserRole};
use rand::distr::{Alphanumeric, SampleString};

/// Only for the profile `noclaim`. The password is in the log, because there is no other way to know it.
pub async fn create_initial_user_on_startup_if_none_exist(
    user_lifecycle: &KomgaUserLifecycle,
    profiles: &[String],
) -> Result<()> {
    let has_profile = |name: &str| profiles.iter().any(|p| p == name);
    if !has_profile("noclaim") || user_lifecycle.count_users().await? > 0 {
        return Ok(());
    }
    tracing::info!("No users exist in database, creating initial users");
    let admin = |password: String| KomgaUser {
        roles: UserRole::ALL.iter().copied().collect(),
        ..KomgaUser::new("admin@example.org", password)
    };
    let users = match has_profile("dev") {
        true => vec![admin("admin".into()), KomgaUser::new("user@example.org", "user")],
        false => vec![admin(Alphanumeric.sample_string(&mut rand::rng(), 12))],
    };
    for user in users {
        let (email, password) = (user.email.clone(), user.password.clone());
        user_lifecycle.create_user(user).await?;
        tracing::info!("Initial user created. Login: {email}, Password: {password}");
    }
    Ok(())
}
