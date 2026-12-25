//! Constraints on values sent by users. Ports `infrastructure/validation`. Messages are part of the API.
use crate::text::java_trim;
use crate::{bcp47, isbn};

pub const BLANK_MESSAGE: &str = "Must be blank";
pub const BCP47_MESSAGE: &str = "Must be a valid BCP 47 language tag";
pub const NULL_OR_BLANK_OR_BCP47_MESSAGE: &str = "Must be null or blank or valid BCP 47 language tag";
pub const NULL_OR_BLANK_OR_ISBN_MESSAGE: &str = "Must be null or blank or valid ISBN-13";
pub const NULL_OR_NOT_BLANK_MESSAGE: &str = "Must be null or not blank";
pub const NULL_OR_NOT_EMPTY_MESSAGE: &str = "Must be null or not empty";

pub fn is_null_or_blank_or_bcp47(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim().is_empty() || bcp47::is_valid(v))
}

pub fn is_null_or_blank_or_isbn(value: Option<&str>) -> bool {
    value.is_none_or(|v| v.trim().is_empty() || isbn::is_valid_isbn_13(v))
}

/// Unicode spaces are not blank for this constraint, unlike for the others.
pub fn is_null_or_not_blank(value: Option<&str>) -> bool {
    value.is_none_or(|v| !java_trim(v).is_empty())
}

pub fn is_null_or_not_empty<T>(value: Option<&[T]>) -> bool {
    value.is_none_or(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constraints() {
        assert!(
            [None, Some(" "), Some("en-us")]
                .into_iter()
                .all(is_null_or_blank_or_bcp47)
        );
        assert!(!is_null_or_blank_or_bcp47(Some("japanese")));
        assert!(
            [None, Some(""), Some("978-3-440-07789-4")]
                .into_iter()
                .all(is_null_or_blank_or_isbn)
        );
        assert!(!is_null_or_blank_or_isbn(Some("3440077896")));
        assert!([None, Some("a"), Some("\u{a0}")].into_iter().all(is_null_or_not_blank));
        assert!(!is_null_or_not_blank(Some(" ")));
        assert!(is_null_or_not_empty::<i32>(None));
        assert!(!is_null_or_not_empty::<i32>(Some(&[])));
        assert!(is_null_or_not_empty(Some(&[1])));
    }
}
