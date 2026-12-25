//! Validation of bodies and parameters, with the messages of Jakarta Validation and Hibernate Validator.
//! Ports the package `infrastructure.validation`.
//!
//! Annotations made of several others with `CompositionType.OR` report all of them when they fail, and not their own
//! message. That is why the functions named `null_or_...` add more than one violation.
use super::error::{ApiError, Violation};
use komga_core::bcp47;
use regex::Regex;
use std::collections::HashSet;
use std::hash::Hash;
use std::net::Ipv6Addr;
use std::sync::LazyLock;

/// Implemented by DTOs which are used with [`super::json::ValidJson`].
pub trait Validate {
    fn validate(&self, violations: &mut Violations);
}

/// Collects all violations. Hibernate gives them in a random order, here it is the one of the calls.
#[derive(Debug, Default)]
pub struct Violations(Vec<Violation>);

impl Violations {
    pub fn into_result(self) -> Result<(), ApiError> {
        match self.0.is_empty() {
            true => Ok(()),
            false => Err(ApiError::violations(self.0)),
        }
    }

    pub fn add(&mut self, field: impl Into<String>, message: impl Into<String>) {
        self.0.push(Violation {
            field_name: field.into(),
            message: message.into(),
        });
    }

    /// `field` is like `name` or `links[0].url`.
    pub fn not_blank(&mut self, field: &str, value: &str) {
        if value.trim().is_empty() {
            self.add(field, "must not be blank");
        }
    }

    pub fn null_or_not_blank(&mut self, field: &str, value: Option<&str>) {
        if value.is_some_and(|v| v.trim().is_empty()) {
            self.add(field, "must be null");
            self.add(field, "must not be blank");
        }
    }

    pub fn not_empty<T>(&mut self, field: &str, value: &[T]) {
        if value.is_empty() {
            self.add(field, "must not be empty");
        }
    }

    pub fn null_or_not_empty<T>(&mut self, field: &str, value: Option<&[T]>) {
        if value.is_some_and(|v| v.is_empty()) {
            self.add(field, "must be null");
            self.add(field, "must not be empty");
        }
    }

    pub fn unique_elements<T: Eq + Hash>(&mut self, field: &str, value: &[T]) {
        let mut seen = HashSet::new();
        if !value.iter().all(|v| seen.insert(v)) {
            self.add(field, "must only contain unique elements");
        }
    }

    pub fn positive(&mut self, field: &str, value: Option<i64>) {
        if value.is_some_and(|v| v <= 0) {
            self.add(field, "must be greater than 0");
        }
    }

    pub fn positive_or_zero(&mut self, field: &str, value: Option<i64>) {
        if value.is_some_and(|v| v < 0) {
            self.add(field, "must be greater than or equal to 0");
        }
    }

    pub fn max(&mut self, field: &str, value: Option<i64>, max: i64) {
        if value.is_some_and(|v| v > max) {
            self.add(field, format!("must be less than or equal to {max}"));
        }
    }

    /// The whole text must match. `shown` is the expression of the original, for the message: the syntax can differ.
    pub fn pattern(&mut self, field: &str, value: Option<&str>, pattern: &Regex, shown: &str) {
        let is_full_match = |v: &str| pattern.find(v).is_some_and(|m| m.len() == v.len());
        if value.is_some_and(|v| !is_full_match(v)) {
            self.add(field, format!("must match \"{shown}\""));
        }
    }

    /// For `@Email(regexp = ".+@.+\\..+")`.
    pub fn email(&mut self, field: &str, value: &str) {
        if !is_email(value) {
            self.add(field, "must be a well-formed email address");
        }
    }

    pub fn url(&mut self, field: &str, value: &str) {
        if !is_url(value) {
            self.add(field, "must be a valid URL");
        }
    }

    pub fn null_or_blank_or_isbn(&mut self, field: &str, value: Option<&str>) {
        if value.is_some_and(|v| !v.trim().is_empty() && !is_isbn_13(v)) {
            self.add(field, "must be null");
            self.add(field, "Must be blank");
            self.add(field, "invalid ISBN");
        }
    }

    pub fn null_or_blank_or_bcp47(&mut self, field: &str, value: Option<&str>) {
        if value.is_some_and(|v| !v.trim().is_empty() && !is_bcp47(v)) {
            self.add(field, "must be null");
            self.add(field, "Must be blank");
            self.add(field, "Must be a valid BCP 47 language tag");
        }
    }
}

/// Hyphens and spaces are ignored. `X` counts as 40, which is a quirk of Hibernate Validator.
fn is_isbn_13(value: &str) -> bool {
    let digits: Vec<u32> = value
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == 'X')
        .map(|c| c as u32 - '0' as u32)
        .collect();
    let sum: u32 = digits
        .iter()
        .zip([1, 3].iter().cycle())
        .map(|(d, weight)| d * weight)
        .sum();
    digits.len() == 13 && sum.is_multiple_of(10)
}

fn is_email(value: &str) -> bool {
    static LOCAL: LazyLock<Option<Regex>> = LazyLock::new(|| {
        let atom = r"[a-z0-9!#$%&'*+/=?^_`{|}~\u{80}-\u{FFFF}-]+";
        let quoted = r#""(?:[a-z0-9!#$%&'*.(),<>\[\]:;  @+/=?^_`{|}~\u{80}-\u{FFFF}-]|\\\\|\\")+""#;
        Regex::new(&format!(r"(?i)^(?:{atom}|{quoted})(?:\.(?:{atom}|{quoted}))*$")).ok()
    });
    static DOMAIN: LazyLock<Option<Regex>> = LazyLock::new(|| {
        let character = r"[a-z0-9\u{80}-\u{FFFF}]";
        let inner = r"[a-z0-9\u{80}-\u{FFFF}_-]";
        let label = format!("{character}(?:{inner}*{character})?");
        Regex::new(&format!(
            r"(?i)^(?:{label}(?:\.{label})+|\[[0-9]{{1,3}}(?:\.[0-9]{{1,3}}){{3}}\])$"
        ))
        .ok()
    });
    let Some((local, domain)) = value.rsplit_once('@') else {
        return false;
    };
    let matches = |regex: &Option<Regex>, text: &str| regex.as_ref().is_some_and(|r| r.is_match(text));
    local.chars().count() <= 64
        && domain.chars().count() <= 255
        && domain.split('.').all(|label| label.chars().count() <= 63)
        && matches(&LOCAL, local)
        && matches(&DOMAIN, domain)
}

/// Same as creating a `java.net.URL`. An empty value is valid.
fn is_url(value: &str) -> bool {
    let value = value.trim();
    if value.is_empty() {
        return true;
    }
    let Some((scheme, rest)) = value.split_once(':') else {
        return false;
    };
    match scheme.to_ascii_lowercase().as_str() {
        "http" | "https" | "ftp" | "file" => {}
        "mailto" => return !rest.is_empty(),
        "jar" => return rest.rsplit_once("!/").is_some_and(|(url, _)| is_url(url)),
        _ => return false,
    }
    let Some(authority) = rest.strip_prefix("//").and_then(|r| r.split(['/', '?', '#']).next()) else {
        return true;
    };
    let host_and_port = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    let (host, port) = match host_and_port.rsplit_once(':') {
        Some((host, port)) if !port.contains(']') => (host, port),
        _ => (host_and_port, ""),
    };
    let is_host = match host.strip_prefix('[') {
        Some(address) => address.strip_suffix(']').is_some_and(|a| a.parse::<Ipv6Addr>().is_ok()),
        None => !host.contains(|c: char| c.is_whitespace() || c.is_control() || "<>\"\\^`{|}[]:".contains(c)),
    };
    is_host && (port.is_empty() || port.parse::<i32>().is_ok_and(|p| p >= -1))
}

/// Ports `BCP47TagValidator.isValid`, for the languages known by ICU.
fn is_bcp47(value: &str) -> bool {
    let tag = bcp47::normalize(value);
    let language = tag.split('-').next().unwrap_or_default();
    // `und` is in the list, but ICU gives an empty language for it
    language != "und" && ISO_LANGUAGES.split_ascii_whitespace().any(|l| l == language)
}

/// `ULocale.getISOLanguages()`
const ISO_LANGUAGES: &str = include_str!("iso_languages.txt");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emails() {
        for valid in [
            "a@b.c",
            "\"a b\"@c.d",
            "a@[1.2.3.4]",
            "é@é.fr",
            "a@b_c.d",
            "a+b@c.d",
            "a@xn--a.b",
            "a'b@c.d",
            "a@1.2",
        ] {
            assert!(is_email(valid), "{valid}");
        }
        let long_label = format!("a@{}.c", "b".repeat(64));
        let long_local = format!("{}@b.c", "a".repeat(65));
        for invalid in [
            "a@b",
            "x",
            "",
            "a b@c.d",
            "a@-b.c",
            "a@b-.c",
            "a..b@c.d",
            ".a@b.c",
            "a.@b.c",
            "a@b..c",
            "a@b.c.",
            "a@b@c.d",
            " a@b.c",
            "a@b.c ",
            "(a)@b.c",
            "a@b.c\n",
            &long_label,
            &long_local,
        ] {
            assert!(!is_email(invalid), "{invalid}");
        }
    }

    #[test]
    fn isbn() {
        for valid in [
            "9783161484100",
            "978-3-16-148410-0",
            "978 3 16 148410 0",
            "978-3-16-148410-X",
            "x9783161484100",
            "9793161484109",
            "1234567890128",
        ] {
            assert!(is_isbn_13(valid), "{valid}");
        }
        for invalid in [
            "9783161484101",
            "3161484100",
            "978316148410",
            "97831614841000",
            "９783161484100",
        ] {
            assert!(!is_isbn_13(invalid), "{invalid}");
        }
    }

    #[test]
    fn urls() {
        for valid in [
            "http://a",
            "",
            "http:",
            "ftp://x/y",
            "mailto:a@b",
            "HTTP://a",
            "http://a:99999",
            "file:/x",
            " http://a",
            "jar:file:/x!/y",
            "http:foo",
            "http://é",
            "http://a/b c",
            "http://a/<b>",
            "http://a?x y",
            "http://a:-1",
            "http://a:",
            "http://u:p@a/",
            "http:///x",
            "http://",
            "https:foo bar",
            "http://a_b",
            "http://[::1]:80/x",
            "http://a#b c",
            "ftp:",
            "jar:http://a!/",
        ] {
            assert!(is_url(valid), "{valid}");
        }
        for invalid in [
            "foo",
            "https://a b/c",
            "http://a:zz",
            "custom://x",
            "javascript:alert(1)",
            "//a/b",
            "http://[::1",
            "jar:foo",
            "http://a b",
            "http://a<b",
            "mailto:",
            "http://a\\b",
            "http://a|b",
            "http://[zz]",
            "http ://a",
            "ht!tp://a",
        ] {
            assert!(!is_url(invalid), "{invalid}");
        }
    }

    #[test]
    fn languages() {
        for valid in [
            "en",
            "EN",
            "en-US",
            "eng",
            "fra",
            "fr-",
            "zh-Hans-CN",
            "i-klingon",
            "ja-Latn",
            "en-x",
            "he",
            "tlh",
            "mis",
            "mul",
            "zxx",
            "art-lojban",
            "en--US",
        ] {
            assert!(is_bcp47(valid), "{valid}");
        }
        for invalid in [
            "zz",
            "zzzzzzzzzzzz",
            "und",
            "x-foo",
            "en_US",
            "cmn",
            "english",
            "e",
            "sh",
            "qaa",
            "123",
            " en",
        ] {
            assert!(!is_bcp47(invalid), "{invalid}");
        }
    }

    #[test]
    fn composed_annotations_report_each_part() {
        let mut violations = Violations::default();
        violations.null_or_not_blank("title", Some(" "));
        violations.null_or_not_blank("other", None);
        violations.null_or_blank_or_isbn("isbn", Some("123"));
        violations.null_or_blank_or_isbn("isbn", Some(""));
        let messages: Vec<_> = violations.0.iter().map(|v| v.message.as_str()).collect();
        let expected = [
            "must be null",
            "must not be blank",
            "must be null",
            "Must be blank",
            "invalid ISBN",
        ];
        assert_eq!(messages, expected);
    }

    #[test]
    fn patterns_match_the_whole_text() {
        let shown = r"^/[\w-/]*[a-zA-Z0-9]$";
        let pattern = Regex::new(r"^/[\w\-/]*[a-zA-Z0-9]$").unwrap();
        let mut violations = Violations::default();
        violations.pattern("path", Some("/komga"), &pattern, shown);
        violations.pattern("path", None, &pattern, shown);
        assert!(violations.0.is_empty());
        violations.pattern("path", Some("foo"), &pattern, shown);
        assert_eq!(violations.0[0].message, r#"must match "^/[\w-/]*[a-zA-Z0-9]$""#);
    }
}
