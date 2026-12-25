use super::{Library, now};
use crate::language::lower_not_blank;
use crate::{named_enum, tsid};
use chrono::NaiveDateTime;
use indexmap::IndexSet;

named_enum!(UserRole {
    Admin = "ADMIN",
    FileDownload = "FILE_DOWNLOAD",
    PageStreaming = "PAGE_STREAMING",
    KoboSync = "KOBO_SYNC",
    KoreaderSync = "KOREADER_SYNC",
});

named_enum!(AllowExclude { AllowOnly = "ALLOW_ONLY", Exclude = "EXCLUDE" });

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgeRestriction {
    pub age: i32,
    pub restriction: AllowExclude,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContentRestrictions {
    pub age_restriction: Option<AgeRestriction>,
    pub labels_allow: IndexSet<String>,
    pub labels_exclude: IndexSet<String>,
}

impl ContentRestrictions {
    /// Labels are normalized, and exclusions win.
    pub fn new<A, E>(age_restriction: Option<AgeRestriction>, labels_allow: A, labels_exclude: E) -> Self
    where
        A: IntoIterator<Item: AsRef<str>>,
        E: IntoIterator<Item: AsRef<str>>,
    {
        let labels_exclude: IndexSet<String> = lower_not_blank(labels_exclude).collect();
        let labels_allow = lower_not_blank(labels_allow)
            .filter(|l| !labels_exclude.contains(l))
            .collect();
        ContentRestrictions {
            age_restriction,
            labels_allow,
            labels_exclude,
        }
    }

    pub fn is_restricted(&self) -> bool {
        self.age_restriction.is_some() || !self.labels_allow.is_empty() || !self.labels_exclude.is_empty()
    }
}

#[derive(Clone, PartialEq)]
pub struct KomgaUser {
    pub id: String,
    pub email: String,
    /// Hash of the password.
    pub password: String,
    pub roles: IndexSet<UserRole>,
    pub shared_libraries_ids: IndexSet<String>,
    pub shared_all_libraries: bool,
    pub restrictions: ContentRestrictions,
    pub created_date: NaiveDateTime,
    pub last_modified_date: NaiveDateTime,
}

impl KomgaUser {
    pub fn new(email: impl Into<String>, password: impl Into<String>) -> Self {
        let now = now();
        KomgaUser {
            id: tsid::new_id(),
            email: email.into(),
            password: password.into(),
            roles: [UserRole::FileDownload, UserRole::PageStreaming].into(),
            shared_libraries_ids: IndexSet::new(),
            shared_all_libraries: true,
            restrictions: ContentRestrictions::default(),
            created_date: now,
            last_modified_date: now,
        }
    }

    pub fn is_admin(&self) -> bool {
        self.roles.contains(&UserRole::Admin)
    }

    pub fn can_access_all_libraries(&self) -> bool {
        self.shared_all_libraries || self.is_admin()
    }

    pub fn can_access_library_id(&self, library_id: &str) -> bool {
        self.can_access_all_libraries() || self.shared_libraries_ids.contains(library_id)
    }

    pub fn can_access_library(&self, library: &Library) -> bool {
        self.can_access_library_id(&library.id)
    }

    /// Libraries the user can view among the requested ones. `None` means no filtering.
    pub fn authorized_library_ids(&self, requested: Option<&[String]>) -> Option<Vec<String>> {
        match (self.can_access_all_libraries(), requested) {
            (true, None) => None,
            (true, Some(ids)) => Some(ids.to_vec()),
            (false, None) => Some(self.shared_libraries_ids.iter().cloned().collect()),
            (false, Some(ids)) => {
                let ids: IndexSet<&String> = ids.iter().filter(|i| self.shared_libraries_ids.contains(*i)).collect();
                Some(ids.into_iter().cloned().collect())
            }
        }
    }

    pub fn is_content_allowed<S: AsRef<str>>(&self, age_rating: Option<i32>, sharing_labels: &[S]) -> bool {
        let labels: IndexSet<String> = lower_not_blank(sharing_labels).collect();
        let r = &self.restrictions;
        let allow_age = r.age_restriction.filter(|a| a.restriction == AllowExclude::AllowOnly);
        let deny_age = r.age_restriction.filter(|a| a.restriction == AllowExclude::Exclude);

        let age_allowed = allow_age.map(|a| age_rating.is_some_and(|r| r <= a.age));
        let label_allowed = (!r.labels_allow.is_empty()).then(|| !r.labels_allow.is_disjoint(&labels));
        let allowed = match (age_allowed, label_allowed) {
            (None, None) => true,
            (Some(a), None) | (None, Some(a)) => a,
            (Some(a), Some(l)) => a || l,
        };

        let age_denied = deny_age.is_some_and(|a| age_rating.is_some_and(|r| r >= a.age));
        allowed && !age_denied && r.labels_exclude.is_disjoint(&labels)
    }
}

#[derive(Clone, PartialEq)]
pub struct ApiKey {
    pub id: String,
    pub user_id: String,
    /// Hash of the key.
    pub key: String,
    pub comment: String,
    pub created_date: NaiveDateTime,
    pub last_modified_date: NaiveDateTime,
}

/// Without the hash of the password, because users are in logs.
impl std::fmt::Debug for KomgaUser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KomgaUser")
            .field("id", &self.id)
            .field("email", &self.email)
            .field("roles", &self.roles)
            .field("shared_all_libraries", &self.shared_all_libraries)
            .field("shared_libraries_ids", &self.shared_libraries_ids)
            .field("restrictions", &self.restrictions)
            .finish_non_exhaustive()
    }
}

/// Without the key.
impl std::fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiKey")
            .field("id", &self.id)
            .field("user_id", &self.user_id)
            .field("comment", &self.comment)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct AuthenticationActivity {
    pub user_id: Option<String>,
    pub email: Option<String>,
    pub api_key_id: Option<String>,
    pub api_key_comment: Option<String>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
    pub success: bool,
    pub error: Option<String>,
    pub date_time: NaiveDateTime,
    pub source: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(age: Option<(i32, AllowExclude)>, allow: &[&str], exclude: &[&str]) -> KomgaUser {
        let age = age.map(|(age, restriction)| AgeRestriction { age, restriction });
        KomgaUser {
            restrictions: ContentRestrictions::new(age, allow, exclude),
            ..KomgaUser::new("a@b.c", "")
        }
    }

    #[test]
    fn content_restrictions() {
        let none: [&str; 0] = [];
        assert!(user(None, &[], &[]).is_content_allowed(None, &none));

        let allow_10 = user(Some((10, AllowExclude::AllowOnly)), &[], &[]);
        assert!(allow_10.is_content_allowed(Some(10), &none));
        assert!(!allow_10.is_content_allowed(Some(11), &none));
        assert!(!allow_10.is_content_allowed(None, &none));

        let exclude_16 = user(Some((16, AllowExclude::Exclude)), &[], &[]);
        assert!(exclude_16.is_content_allowed(None, &none));
        assert!(!exclude_16.is_content_allowed(Some(16), &none));

        let either = user(Some((10, AllowExclude::AllowOnly)), &["Kids"], &["adult"]);
        assert!(either.is_content_allowed(Some(18), &["kids"]));
        assert!(!either.is_content_allowed(Some(18), &["teens"]));
        assert!(!either.is_content_allowed(Some(5), &["Adult"]));
    }

    #[test]
    fn excluded_labels_win() {
        assert!(
            ContentRestrictions::new(None, ["a", "B "], ["b"])
                .labels_allow
                .iter()
                .eq(["a"])
        );
    }
}
