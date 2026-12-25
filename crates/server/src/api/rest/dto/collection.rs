//! Ports `CollectionCreationDto.kt` and `CollectionUpdateDto.kt`.
use crate::web::validation::{Validate, Violations};
use serde::Deserialize;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectionCreationDto {
    pub name: String,
    pub ordered: bool,
    pub series_ids: Vec<String>,
}

impl Validate for CollectionCreationDto {
    fn validate(&self, violations: &mut Violations) {
        violations.not_blank("name", &self.name);
        violations.not_empty("seriesIds", &self.series_ids);
        violations.unique_elements("seriesIds", &self.series_ids);
    }
}

/// Null is the same as absent.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CollectionUpdateDto {
    pub name: Option<String>,
    pub ordered: Option<bool>,
    pub series_ids: Option<Vec<String>>,
}

impl Validate for CollectionUpdateDto {
    fn validate(&self, violations: &mut Violations) {
        violations.null_or_not_blank("name", self.name.as_deref());
        violations.null_or_not_empty("seriesIds", self.series_ids.as_deref());
        violations.unique_elements("seriesIds", self.series_ids.as_deref().unwrap_or_default());
    }
}
