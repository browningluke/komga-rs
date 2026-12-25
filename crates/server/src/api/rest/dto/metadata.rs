//! What the updates of books and series have in common. Ports parts of `BookMetadataUpdateDto.kt`.
use crate::web::error::ApiError;
use crate::web::json::{HashSetOrder, Patch};
use crate::web::validation::Violations;
use indexmap::IndexSet;
use komga_core::model::WebLink;
use komga_core::uri;
use serde::Deserialize;

/// For `value ?: current`: null is the same as absent.
pub(super) fn set<T>(current: &mut T, new: Option<T>) {
    if let Some(new) = new {
        *current = new;
    }
}

/// For values which become empty with null.
pub(super) fn set_or_clear<T, U: Default>(current: &mut U, new: Patch<T>, convert: impl FnOnce(T) -> U) {
    match new {
        Patch::Absent => {}
        Patch::Null => *current = U::default(),
        Patch::Value(value) => *current = convert(value),
    }
}

pub(super) fn set_or_clear_set(current: &mut IndexSet<String>, new: Patch<HashSetOrder>) {
    set_or_clear(current, new, |HashSetOrder(set)| set);
}

/// For a `@NotBlank` property which can be null in Kotlin.
pub(super) fn not_blank(violations: &mut Violations, field: &str, value: Option<&String>) {
    violations.not_blank(field, value.map_or("", String::as_str));
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WebLinkUpdateDto {
    pub label: Option<String>,
    pub url: Option<String>,
}

impl WebLinkUpdateDto {
    pub(super) fn validate_all(links: &Patch<Vec<Self>>, violations: &mut Violations) {
        for (i, link) in links.as_ref().into_iter().flatten().enumerate() {
            not_blank(violations, &format!("links[{i}].label"), link.label.as_ref());
            if let Some(url) = &link.url {
                violations.url(&format!("links[{i}].url"), url);
            }
        }
    }

    /// Some URLs pass the validation and are not valid URIs. The original fails with the same status.
    fn into_domain(self) -> Result<WebLink, ApiError> {
        let url = self.url.filter(|url| uri::is_valid(url));
        Ok(WebLink {
            label: self.label.unwrap_or_default(),
            url: url.ok_or_else(|| ApiError::internal("The URL of a link is not a valid URI"))?,
        })
    }
}

pub(super) fn set_links(current: &mut Vec<WebLink>, new: Patch<Vec<WebLinkUpdateDto>>) -> Result<(), ApiError> {
    let links = match new {
        Patch::Absent => return Ok(()),
        Patch::Null => vec![],
        Patch::Value(links) => links,
    };
    *current = links
        .into_iter()
        .map(WebLinkUpdateDto::into_domain)
        .collect::<Result<_, _>>()?;
    Ok(())
}
