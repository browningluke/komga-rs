//! ISBN with the rules of `ISBNValidator` from commons-validator. Ports `IsbnConfiguration.kt`.
use crate::text::java_trim;
use regex::Regex;
use std::sync::LazyLock;

/// Digits are either together, or in groups separated by one hyphen or space.
static ISBN_13: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^97[89](?:[0-9]{10}|[-\s][0-9]{1,5}[-\s][0-9]{1,7}[-\s][0-9]{1,6}[-\s][0-9])$").ok());
static ISBN_10: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^(?:[0-9]{9}[0-9X]|[0-9]{1,5}[-\s][0-9]{1,7}[-\s][0-9]{1,6}[-\s][0-9X])$").ok());

/// The digits as ISBN-13, or None if it is not valid. ISBN-10 is converted.
pub fn validate(code: &str) -> Option<String> {
    let code = java_trim(code);
    let matches = |regex: &LazyLock<Option<Regex>>| regex.as_ref().is_some_and(|r| code.is_ascii() && r.is_match(code));
    let digits: String = code.chars().filter(char::is_ascii_alphanumeric).collect();
    if matches(&ISBN_13) {
        return Some(digits).filter(|d| is_checksum_13_valid(d));
    }
    if !matches(&ISBN_10) || digits.len() != 10 {
        return None;
    }
    let value = |c: char| c.to_digit(10).unwrap_or(10);
    let sum: u32 = digits
        .chars()
        .zip((1..=10).rev())
        .map(|(c, weight)| value(c) * weight)
        .sum();
    // the original refuses a sum of zero
    if sum == 0 || !sum.is_multiple_of(11) {
        return None;
    }
    let isbn = format!("978{}", &digits[..9]);
    let check = (10 - weighted_sum(&isbn) % 10) % 10;
    Some(format!("{isbn}{check}"))
}

fn is_checksum_13_valid(digits: &str) -> bool {
    digits.len() == 13 && digits.bytes().all(|b| b.is_ascii_digit()) && weighted_sum(digits).is_multiple_of(10)
}

fn weighted_sum(digits: &str) -> u32 {
    let digits = digits.chars().filter_map(|c| c.to_digit(10));
    digits
        .zip([1, 3].into_iter().cycle())
        .map(|(d, weight)| d * weight)
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Results taken from commons-validator.
    #[test]
    fn same_as_java() {
        for (isbn, expected) in [
            ("9783440077894", Some("9783440077894")),
            ("978-3-440-07789-4", Some("9783440077894")),
            ("978 3-440 07789-4", Some("9783440077894")),
            (" 9783440077894\n", Some("9783440077894")),
            ("3440077896", Some("9783440077894")),
            ("3-440-07789-6", Some("9783440077894")),
            ("344007789X", None),
            ("0-8044-2957-X", Some("9780804429573")),
            ("080442957x", None),
            ("9793440077893", Some("9793440077893")),
            ("9773440077894", None),
            ("9783440077895", None),
            ("978-3440077894", None),
            ("isbn:9783440077894", None),
            ("9-7-8-3-4-4-0-0-7-7-8-9-4", None),
            ("9783440077894X", None),
            ("97834400778944", None),
            ("0000000000", None),
            ("", None),
            ("\u{a0}9783440077894", None),
            ("٩783440077894", None),
        ] {
            assert_eq!(validate(isbn).as_deref(), expected, "{isbn}");
        }
    }
}
