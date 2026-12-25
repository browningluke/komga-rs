//! DTOs which are used by several controllers. Ports parts of the package `interfaces.api.rest.dto`.
use indexmap::IndexSet;
use komga_core::model::{AgeRestriction, AllowExclude, KomgaUser};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UserDto {
    pub id: String,
    pub email: String,
    pub roles: IndexSet<&'static str>,
    pub shared_all_libraries: bool,
    pub shared_libraries_ids: IndexSet<String>,
    pub labels_allow: IndexSet<String>,
    pub labels_exclude: IndexSet<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub age_restriction: Option<AgeRestrictionDto>,
}

#[derive(Clone, Debug, Serialize)]
pub struct AgeRestrictionDto {
    pub age: i32,
    pub restriction: AllowExclude,
}

impl From<AgeRestriction> for AgeRestrictionDto {
    fn from(a: AgeRestriction) -> Self {
        AgeRestrictionDto {
            age: a.age,
            restriction: a.restriction,
        }
    }
}

impl From<&KomgaUser> for UserDto {
    fn from(user: &KomgaUser) -> Self {
        UserDto {
            id: user.id.clone(),
            email: user.email.clone(),
            // not a real role, but clients expect it
            roles: user.roles.iter().map(|r| r.as_str()).chain(["USER"]).collect(),
            shared_all_libraries: user.shared_all_libraries,
            shared_libraries_ids: user.shared_libraries_ids.clone(),
            labels_allow: user.restrictions.labels_allow.clone(),
            labels_exclude: user.restrictions.labels_exclude.clone(),
            age_restriction: user.restrictions.age_restriction.map(AgeRestrictionDto::from),
        }
    }
}
