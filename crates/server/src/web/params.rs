//! Query parameters, converted like Spring does. Ports `BracketParamsRequestWrapper.kt`,
//! `AuthorsHandlerMethodArgumentResolver.kt`, and `DelimitedPairHandlerMethodArgumentResolver.kt`.
use super::error::ApiError;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use chrono::NaiveDate;
use indexmap::IndexSet;
use komga_core::model::Author;
use komga_core::page::{Pageable, SortOrder};
use percent_encoding::percent_decode_str;
use std::str::FromStr;

const DEFAULT_PAGE_SIZE: u32 = 20;
const MAX_PAGE_SIZE: u32 = 2000;

/// An extractor for all the parameters of the request.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Params(Vec<(String, String)>);

impl<S: Sync> FromRequestParts<S> for Params {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        Ok(Self::parse(
            parts.uri.query().unwrap_or_default(),
            parts.uri.path().starts_with("/api/"),
        ))
    }
}

impl Params {
    /// `brackets` is whether `name[]` is the same as `name`. Its values come after the ones without brackets.
    pub fn parse(query: &str, brackets: bool) -> Self {
        let mut values: Vec<(String, String)> = query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .filter_map(|pair| {
                let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
                Some((decode(name)?, decode(value)?))
            })
            .collect();
        if brackets {
            values.sort_by_key(|(name, _)| name.ends_with("[]"));
            for (name, _) in &mut values {
                if let Some(stripped) = name.strip_suffix("[]") {
                    *name = stripped.to_string();
                }
            }
        }
        Params(values)
    }

    /// The first value, as it was sent.
    pub fn first(&self, name: &str) -> Option<&str> {
        self.values(name).first().copied()
    }

    /// Adds the ones of a form, after the others.
    pub fn extend(&mut self, others: Params) {
        self.0.extend(others.0);
    }

    /// Adds a field of a form.
    pub fn push(&mut self, name: String, value: String) {
        self.0.push((name, value));
    }

    fn values(&self, name: &str) -> Vec<&str> {
        let matching = self.0.iter().filter(|(n, _)| n == name);
        matching.map(|(_, value)| value.as_str()).collect()
    }

    /// For a `String`. Several values are joined with commas.
    pub fn text(&self, name: &str) -> Option<String> {
        let values = self.values(name);
        (!values.is_empty()).then(|| values.join(","))
    }

    /// For a `List<String>` or `Set<String>`: a single value is split on commas, several values are kept as they are.
    pub fn list(&self, name: &str) -> Option<Vec<String>> {
        match self.values(name)[..] {
            [] => None,
            [""] => Some(vec![]),
            [value] => Some(value.split(',').map(|v| v.trim().to_string()).collect()),
            ref values => Some(values.iter().map(|v| v.to_string()).collect()),
        }
    }

    /// For `Set<String> = emptySet()`.
    pub fn set(&self, name: &str) -> IndexSet<String> {
        self.list(name).unwrap_or_default().into_iter().collect()
    }

    /// For a `List` of an enum. Names must have the exact case.
    pub fn enums<T: FromStr>(&self, name: &str) -> Result<Option<Vec<T>>, ApiError> {
        let Some(values) = self.list(name) else {
            return Ok(None);
        };
        let source = match self.values(name).len() {
            1 => "java.lang.String",
            _ => "java.lang.String[]",
        };
        let parse = |value: &String| {
            value.trim().parse().map_err(|_| {
                let element = java_name::<T>();
                invalid(
                    name,
                    source,
                    "java.util.List",
                    &conversion_failure(&element, value),
                    value,
                )
            })
        };
        values.iter().map(parse).collect::<Result<_, _>>().map(Some)
    }

    /// For a nullable enum, or one with a default value.
    pub fn enum_value<T: FromStr>(&self, name: &str) -> Result<Option<T>, ApiError> {
        let Some(value) = self.text(name).filter(|v| !v.is_empty()) else {
            return Ok(None);
        };
        value.trim().parse().map(Some).map_err(|_| {
            let element = java_name::<T>();
            invalid(
                name,
                "java.lang.String",
                &element,
                &conversion_failure(&element, &value),
                &value,
            )
        })
    }

    /// For `Boolean = default`, without `defaultValue` in the annotation. An empty value is an error.
    pub fn bool(&self, name: &str, default: bool) -> Result<bool, ApiError> {
        match self.values(name).first() {
            None => Ok(default),
            Some(value) => parse_bool(name, "boolean", value),
        }
    }

    /// For `Boolean?`. An empty value is null.
    pub fn opt_bool(&self, name: &str) -> Result<Option<bool>, ApiError> {
        match self.values(name).first() {
            None | Some(&"") => Ok(None),
            Some(value) => parse_bool(name, "java.lang.Boolean", value).map(Some),
        }
    }

    /// For `Boolean` with `defaultValue` in the annotation, which is also used for an empty value.
    pub fn bool_or_default(&self, name: &str, default: bool) -> Result<bool, ApiError> {
        match self.first(name) {
            Some("") => Ok(default),
            _ => self.bool(name, default),
        }
    }

    /// For `Int?`.
    pub fn opt_int(&self, name: &str) -> Result<Option<i32>, ApiError> {
        match self.values(name).first() {
            None | Some(&"") => Ok(None),
            Some(value) => parse_int(name, "java.lang.Integer", value).map(Some),
        }
    }

    /// For `LocalDate?` with `@DateTimeFormat(iso = DATE)`.
    pub fn opt_date(&self, name: &str) -> Result<Option<NaiveDate>, ApiError> {
        let Some(value) = self.text(name).filter(|v| !v.trim().is_empty()) else {
            return Ok(None);
        };
        parse_date(value.trim()).map(Some).ok_or_else(|| {
            let element = "@org.springframework.format.annotation.DateTimeFormat java.time.LocalDate";
            let reason = conversion_failure(element, &value);
            invalid(name, "java.lang.String", "java.time.LocalDate", &reason, &value)
        })
    }

    /// For `@Authors`: `author=name,role`. Values without a role are ignored.
    pub fn authors(&self) -> Option<Vec<Author>> {
        let values = self.values("author");
        if values.is_empty() || matches!(values[..], [value] if value.trim().is_empty()) {
            return None;
        }
        let authors = values.iter().filter_map(|value| value.rsplit_once(','));
        Some(authors.map(|(name, role)| Author::new(name, role)).collect())
    }

    /// For `@DelimitedPair`: `search_regex=expression,field`.
    pub fn delimited_pair(&self, name: &str) -> Option<(String, String)> {
        let (first, second) = self.values(name).first()?.rsplit_once(',')?;
        Some((first.to_string(), second.to_string()))
    }

    /// For `Pageable`. Invalid values are replaced by the default ones.
    ///
    /// `unpaged=true` is not used here, because each controller handles it differently.
    pub fn pageable(&self) -> Pageable {
        let number = |name: &str| {
            let value = self.values(name).first()?.parse::<i32>().ok()?;
            Some(value.max(0) as u32)
        };
        let page = number("page").unwrap_or(0);
        let size = match number("size") {
            None | Some(0) => DEFAULT_PAGE_SIZE,
            Some(size) => size.min(MAX_PAGE_SIZE),
        };
        Pageable {
            page: Some((page, size)),
            sort: self.sort(),
        }
    }

    /// For controllers with `unpaged` which are not sorted. Ports `unpackPageParams`.
    pub fn unpack_page_params(&self) -> Result<Pageable, ApiError> {
        let page = match self.bool("unpaged", false)? {
            true => None,
            false => self.pageable().page,
        };
        Ok(Pageable { page, sort: vec![] })
    }

    /// For `Sort`: `sort=property1,property2,desc`. The direction applies to all properties of the value.
    pub fn sort(&self) -> Vec<SortOrder> {
        let mut orders = vec![];
        for value in self.values("sort") {
            let has_text = |part: &&str| !part.replace('.', "").trim().is_empty();
            let mut parts: Vec<&str> = value.split(',').filter(has_text).collect();
            if parts.last().is_some_and(|p| p.eq_ignore_ascii_case("ignorecase")) {
                parts.pop();
            }
            let direction = parts.last().map(|p| p.to_ascii_lowercase());
            let ascending = match direction.as_deref() {
                Some("asc") => Some(true),
                Some("desc") => Some(false),
                _ => None,
            };
            if ascending.is_some() {
                parts.pop();
            }
            orders.extend(parts.into_iter().map(|property| SortOrder {
                property: property.to_string(),
                ascending: ascending.unwrap_or(true),
            }));
        }
        orders
    }
}

/// For an `Int` in the path.
pub fn path_int(name: &str, value: &str) -> Result<i32, ApiError> {
    parse_int(name, "int", value)
}

/// `None` if the escapes are invalid. Tomcat ignores such parameters.
fn decode(text: &str) -> Option<String> {
    let mut escapes = text.split('%').skip(1);
    if !escapes.all(|e| e.len() >= 2 && e.as_bytes()[..2].iter().all(u8::is_ascii_hexdigit)) {
        return None;
    }
    let text = text.replace('+', " ");
    Some(percent_decode_str(&text).decode_utf8_lossy().into_owned())
}

/// Only `2020-01-31`, chrono alone also accepts `2020-1-31`.
pub fn parse_date(text: &str) -> Option<NaiveDate> {
    let is_date = text.len() == 10
        && text.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        });
    is_date
        .then(|| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok())
        .flatten()
}

fn parse_bool(name: &str, target: &str, value: &str) -> Result<bool, ApiError> {
    match value.trim().to_lowercase().as_str() {
        "true" | "on" | "yes" | "1" => Ok(true),
        "false" | "off" | "no" | "0" => Ok(false),
        _ => {
            let reason = format!("Invalid boolean value [{value}]");
            Err(invalid(name, "java.lang.String", target, &reason, value))
        }
    }
}

fn parse_int(name: &str, target: &str, value: &str) -> Result<i32, ApiError> {
    let trimmed: String = value.chars().filter(|c| !c.is_whitespace()).collect();
    let (sign, digits) = match trimmed.strip_prefix('-') {
        Some(digits) => ("-", digits),
        None => ("", trimmed.as_str()),
    };
    let hexadecimal = ["0x", "0X", "#"].iter().find_map(|p| digits.strip_prefix(p));
    let number = match hexadecimal {
        Some(digits) if digits.starts_with(['+', '-']) => None,
        Some(digits) => i32::from_str_radix(&format!("{sign}{digits}"), 16).ok(),
        None => trimmed.parse().ok(),
    };
    number.ok_or_else(|| {
        let reason = format!("For input string: \"{trimmed}\"");
        invalid(name, "java.lang.String", target, &reason, value)
    })
}

fn invalid(name: &str, source: &str, target: &str, reason: &str, value: &str) -> ApiError {
    ApiError::bad_request(format!(
        "Method parameter '{name}': Failed to convert value of type '{source}' to required type '{target}'; {reason}"
    ))
    .with_detail(format!("Failed to convert '{name}' with value: '{value}'"))
}

fn conversion_failure(element: &str, value: &str) -> String {
    format!(
        "Failed to convert from type [java.lang.String] to type \
         [@org.springframework.web.bind.annotation.RequestParam {element}] for value [{value}]"
    )
}

/// The class of an enum, as shown in messages of the original server.
fn java_name<T>() -> String {
    let path = std::any::type_name::<T>();
    let name = match path.rsplit("::").next().unwrap_or(path) {
        "MediaStatus" => "Media$Status",
        "PageHashAction" => "PageHashKnown$Action",
        "SeriesStatus" => "SeriesMetadata$Status",
        name => name,
    };
    format!("org.gotson.komga.domain.model.{name}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use komga_core::model::{MediaStatus, ReadStatus};

    fn params(query: &str) -> Params {
        Params::parse(query, true)
    }

    fn message<T: std::fmt::Debug>(result: Result<T, ApiError>) -> String {
        result.unwrap_err().message().to_string()
    }

    #[test]
    fn given_parameters_with_brackets_when_getting_values_then_both_names_are_used() {
        let both = params("param[]=a&param=b&param%5B%5D=c");
        assert_eq!(both.list("param").unwrap(), ["b", "a", "c"]);
        assert_eq!(both.text("param").unwrap(), "b,a,c");
        assert_eq!(params("param[]=a").text("param").unwrap(), "a");
        assert_eq!(params("param=a").text("param").unwrap(), "a");
        assert_eq!(params("").text("param"), None);
        assert_eq!(Params::parse("param[]=a", false).text("param"), None);
    }

    #[test]
    fn decodes_values() {
        assert_eq!(params("a=b%20c+d&%zz=1").0, [("a".into(), "b c d".into())]);
        assert_eq!(params("a=%zz").text("a"), None);
        assert_eq!(params("a=%ff").text("a").unwrap(), "\u{fffd}");
        assert_eq!(params("a").text("a").unwrap(), "");
    }

    #[test]
    fn lists() {
        assert_eq!(params("a=1, 2").list("a").unwrap(), ["1", "2"]);
        assert_eq!(params("a=1,2&a=3").list("a").unwrap(), ["1,2", "3"]);
        assert_eq!(params("a=").list("a").unwrap(), Vec::<String>::new());
        assert_eq!(params("a=&a=").list("a").unwrap(), ["", ""]);
        assert_eq!(params("b=1").list("a"), None);
        assert!(params("a=1,1,2").set("a").iter().eq(["1", "2"]));
        assert!(params("a=").set("a").is_empty());
    }

    #[test]
    fn enums() {
        let status = |query: &str| params(query).enums::<ReadStatus>("s");
        assert_eq!(
            status("s=READ, UNREAD").unwrap().unwrap(),
            [ReadStatus::Read, ReadStatus::Unread]
        );
        assert_eq!(status("s=").unwrap().unwrap(), []);
        assert_eq!(status("").unwrap(), None);
        assert_eq!(
            message(status("s=read")),
            "Method parameter 's': Failed to convert value of type 'java.lang.String' to required type \
             'java.util.List'; Failed to convert from type [java.lang.String] to type \
             [@org.springframework.web.bind.annotation.RequestParam org.gotson.komga.domain.model.ReadStatus] \
             for value [read]"
        );
        assert!(message(status("s=READ,UNREAD&s=READ")).contains("'java.lang.String[]'"));
        assert!(message(params("s=READY,foo").enums::<MediaStatus>("s")).ends_with("Media$Status] for value [foo]"));
    }

    #[test]
    fn booleans() {
        for (value, expected) in [("true", true), ("on", true), ("YES", true), ("1", true), ("off", false)] {
            assert_eq!(params(&format!("a={value}")).bool("a", !expected).unwrap(), expected);
        }
        assert!(params("").bool("a", true).unwrap());
        assert!(params("a=true&a=false").bool("a", false).unwrap());
        assert_eq!(params("a=").opt_bool("a").unwrap(), None);
        assert_eq!(
            message(params("unpaged=").bool("unpaged", false)),
            "Method parameter 'unpaged': Failed to convert value of type 'java.lang.String' to required type \
             'boolean'; Invalid boolean value []"
        );
        assert!(message(params("a=zz").opt_bool("a")).contains("'java.lang.Boolean'; Invalid boolean value [zz]"));
    }

    #[test]
    fn integers() {
        for (value, expected) in [("0x1", 1), (" 1", 1), ("-1", -1), ("+1", 1), ("0", 0), ("-0x10", -16)] {
            assert_eq!(path_int("n", value).unwrap(), expected, "{value}");
        }
        assert_eq!(
            message(path_int("pageNumber", "abc")),
            "Method parameter 'pageNumber': Failed to convert value of type 'java.lang.String' to required type \
             'int'; For input string: \"abc\""
        );
        for value in ["1.5", "99999999999", "1,2", "0x-1", ""] {
            assert!(path_int("n", value).is_err(), "{value}");
        }
        assert_eq!(params("a=").opt_int("a").unwrap(), None);
    }

    #[test]
    fn dates() {
        let date = |query: &str| params(query).opt_date("d");
        assert_eq!(date("d=2020-01-31").unwrap(), NaiveDate::from_ymd_opt(2020, 1, 31));
        assert_eq!(date("d=").unwrap(), None);
        for invalid in ["d=2020-1-1", "d=zz", "d=2020-02-31", "d=+020-01-01"] {
            assert!(date(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn authors_and_pairs() {
        assert_eq!(
            params("author=a, b,c&author=d").authors().unwrap(),
            [Author::new("a, b", "c")]
        );
        assert_eq!(params("author= ").authors(), None);
        assert_eq!(params("").authors(), None);
        let pair = |query: &str| params(query).delimited_pair("search_regex");
        assert_eq!(
            pair("search_regex=^a,b,title").unwrap(),
            ("^a,b".into(), "title".into())
        );
        assert_eq!(pair("search_regex=a"), None);
        assert_eq!(pair("search_regex="), None);
    }

    #[test]
    fn pages() {
        for (query, expected) in [
            ("", (0, 20)),
            ("size=2&page=1", (1, 2)),
            ("size=0", (0, 20)),
            ("size=-1&page=-1", (0, 20)),
            ("size=abc&page=abc", (0, 20)),
            ("size=2001&page=1", (1, 2000)),
            ("size=99999999999999", (0, 20)),
            ("size=2&size=3", (0, 2)),
            ("size[]=1", (0, 1)),
            ("page=%201%20&size=2", (0, 2)),
        ] {
            assert_eq!(params(query).pageable().page, Some(expected), "{query}");
        }
    }

    #[test]
    fn pages_without_sort() {
        let page = |query: &str| params(query).unpack_page_params();
        assert_eq!(page("page=1&size=2&sort=name").unwrap(), Pageable::paged(1, 2));
        assert_eq!(page("page=1&unpaged=true").unwrap(), Pageable::unpaged());
        assert!(page("unpaged=x").is_err());
    }

    #[test]
    fn sorts() {
        let sort = |query: &str| {
            let orders = params(query).sort();
            let names = orders
                .iter()
                .map(|o| format!("{}{}", if o.ascending { "+" } else { "-" }, o.property));
            names.collect::<Vec<_>>().join(" ")
        };
        for (query, expected) in [
            ("sort=name", "+name"),
            ("sort=name,DESC", "-name"),
            ("sort=name,foo", "+name +foo"),
            ("sort=name,number,desc", "-name -number"),
            ("sort=name&sort=number,desc", "+name -number"),
            ("sort=name,desc,ignorecase", "-name"),
            ("sort=name,desc,foo", "+name +desc +foo"),
            ("sort=name,,desc", "-name"),
            ("sort=", ""),
            ("sort=,", ""),
            ("sort=desc", ""),
            ("sort=.", ""),
            ("sort=asc,desc", "-asc"),
            ("sort=%20name%20,desc", "- name "),
        ] {
            assert_eq!(sort(query), expected, "{query}");
        }
    }
}
