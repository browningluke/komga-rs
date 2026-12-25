//! Ports `MylarSeriesProvider.kt`: the `series.json` files of Mylar.
use crate::path::read_file;
use encoding_rs::{UTF_16BE, UTF_16LE};
use komga_core::model::{Library, MetadataPatchTarget, Series, SeriesMetadataPatch, SeriesStatus};
use komga_core::text::{java_trim, to_int_or_null};
use serde_json::{Map, Value};
use std::io::ErrorKind;

pub const SERIES_JSON: &str = "series.json";
const MAX_SIZE: u64 = 10 << 20;

pub fn should_library_handle_patch(library: &Library, target: MetadataPatchTarget) -> bool {
    target == MetadataPatchTarget::Series && library.import_mylar_series
}

pub fn get_series_metadata(series: &Series) -> Option<SeriesMetadataPatch> {
    if series.oneshot {
        tracing::debug!("Disabled for oneshot series, skipping");
        return None;
    }
    let content = match read_file(&series.path().join(SERIES_JSON), MAX_SIZE) {
        Ok(content) => Ok(content),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            tracing::debug!("Series folder does not contain any {SERIES_JSON} file: {}", series.url);
            return None;
        }
        Err(e) => Err(e.to_string()),
    };
    let metadata = content.and_then(|c| MylarMetadata::parse(&c));
    let metadata = metadata.inspect_err(|e| {
        tracing::error!(
            "Error while retrieving metadata from {SERIES_JSON} of {}: {e}",
            series.url
        )
    });
    metadata.ok().map(to_patch)
}

fn to_patch(metadata: MylarMetadata) -> SeriesMetadataPatch {
    let title = match metadata.volume {
        None | Some(1) => metadata.name,
        Some(_) => format!("{} ({})", metadata.name, metadata.year),
    };
    SeriesMetadataPatch {
        title_sort: Some(title.clone()),
        title: Some(title),
        status: Some(metadata.status),
        summary: metadata.description_formatted.or(metadata.description_text),
        publisher: Some(metadata.publisher),
        age_rating: metadata.age_rating,
        total_book_count: Some(metadata.total_issues),
        ..Default::default()
    }
}

/// Only what is used. The other properties are still required by [`MylarMetadata::parse`].
#[derive(Clone, Debug, PartialEq)]
struct MylarMetadata {
    publisher: String,
    name: String,
    year: i32,
    description_text: Option<String>,
    description_formatted: Option<String>,
    volume: Option<i32>,
    age_rating: Option<i32>,
    total_issues: i32,
    status: SeriesStatus,
}

const AGE_RATINGS: &[(&str, i32)] = &[
    ("All", 0),
    ("9+", 9),
    ("12+", 12),
    ("15+", 15),
    ("17+", 17),
    ("Adult", 18),
];
const STATUSES: &[(&str, SeriesStatus)] = &[("Ended", SeriesStatus::Ended), ("Continuing", SeriesStatus::Ongoing)];

type Parsed<T> = Result<Option<T>, String>;

impl MylarMetadata {
    /// Values are converted like Jackson does: numbers can be texts, and the other way around.
    fn parse(json: &[u8]) -> Result<Self, String> {
        let text = match json {
            [0xff, 0xfe, ..] | [_, 0, ..] => UTF_16LE.decode(json).0,
            [0xfe, 0xff, ..] | [0, ..] => UTF_16BE.decode(json).0,
            _ => std::str::from_utf8(json.strip_prefix(b"\xef\xbb\xbf").unwrap_or(json))
                .map_err(|e| e.to_string())?
                .into(),
        };
        // what follows the first value is ignored
        let root = serde_json::Deserializer::from_str(&text).into_iter::<Value>().next();
        let root = root.ok_or("no content")?.map_err(|e| e.to_string())?;
        let metadata = root
            .as_object()
            .and_then(|r| property(r, &["metadata"]))
            .and_then(Value::as_object);
        let metadata = metadata.ok_or("metadata is not an object")?;

        let get = |names: &[&str]| property(metadata, names);
        let string = |names: &[&str]| {
            get(names)
                .map_or(Ok(None), to_string)
                .map_err(|e| format!("{}: {e}", names[0]))
        };
        let int = |name: &str| {
            get(&[name])
                .map_or(Ok(None), to_int)
                .map_err(|e| format!("{name}: {e}"))
        };
        fn required<T>(name: &str, value: Option<T>) -> Result<T, String> {
            value.ok_or_else(|| format!("{name} is missing"))
        }
        for names in [
            &["type"][..],
            &["comicid", "cid"],
            &["booktype"],
            &["comic_image", "ComicImage"],
            &["publication_run"],
        ] {
            required(names[0], string(names)?)?;
        }
        string(&["imprint"])?;
        Ok(MylarMetadata {
            publisher: required("publisher", string(&["publisher"])?)?,
            name: required("name", string(&["name"])?)?,
            year: required("year", int("year")?)?,
            description_text: string(&["description_text"])?,
            description_formatted: string(&["description_formatted"])?,
            volume: int("volume")?,
            age_rating: get(&["age_rating"]).map_or(Ok(None), |v| to_enum(v, AGE_RATINGS))?,
            total_issues: required("total_issues", int("total_issues")?)?,
            status: required("status", get(&["status"]).map_or(Ok(None), |v| to_enum(v, STATUSES))?)?,
        })
    }
}

/// Case doesn't matter, and the last one wins.
fn property<'a>(object: &'a Map<String, Value>, names: &[&str]) -> Option<&'a Value> {
    let is_name = |key: &str| names.iter().any(|n| n.eq_ignore_ascii_case(key));
    object
        .iter()
        .filter(|(key, _)| is_name(key))
        .map(|(_, value)| value)
        .next_back()
}

fn to_string(value: &Value) -> Parsed<String> {
    match value {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s.clone())),
        Value::Number(_) | Value::Bool(_) => Ok(Some(value.to_string())),
        _ => Err("not a text".to_owned()),
    }
}

fn to_int(value: &Value) -> Parsed<i32> {
    let invalid = || format!("not a valid integer: {value}");
    match value {
        Value::Null => Ok(None),
        Value::String(s) if matches!(java_trim(s), "" | "null") => Ok(None),
        Value::String(s) => to_int_or_null(java_trim(s)).map(Some).ok_or_else(invalid),
        Value::Number(n) => {
            // decimals are dropped
            let number = n.as_i64().or_else(|| n.as_f64().map(|f| f as i64));
            number.and_then(|n| i32::try_from(n).ok()).map(Some).ok_or_else(invalid)
        }
        _ => Err(invalid()),
    }
}

/// Either the exact text, or the position in the list.
fn to_enum<T: Copy>(value: &Value, values: &[(&str, T)]) -> Parsed<T> {
    let at = |index: usize| values.get(index).map(|(_, v)| *v);
    let found = match value {
        Value::Null => return Ok(None),
        Value::String(s) => {
            let s = java_trim(s);
            let exact = values.iter().find(|(name, _)| *name == s).map(|(_, v)| *v);
            exact.or_else(|| at(s.parse().ok()?))
        }
        Value::Number(n) => n.as_u64().and_then(|n| at(n as usize)),
        _ => None,
    };
    found.map(Some).ok_or_else(|| format!("unknown value: {value}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use komga_core::url::path_to_url;
    use serde_json::json;

    fn metadata() -> Value {
        json!({
            "type": "comicSeries", "publisher": "A publisher", "imprint": null, "name": "Sérìes", "comicid": 12345,
            "year": 1990, "description_text": "text", "description_formatted": "formatted", "volume": null,
            "booktype": "Print", "age_rating": "Adult", "collects": null, "comic_image": "https://example.org/1.jpg",
            "total_issues": 2, "publication_run": "June 2019 - Present", "status": "Ended"
        })
    }

    fn parse_with(changes: Value) -> Result<MylarMetadata, String> {
        let mut metadata = metadata();
        for (key, value) in changes.as_object().unwrap() {
            metadata[key] = value.clone();
        }
        MylarMetadata::parse(json!({"version": "1.0.1", "metadata": metadata}).to_string().as_bytes())
    }

    fn patch_with(changes: Value) -> SeriesMetadataPatch {
        to_patch(parse_with(changes).unwrap())
    }

    #[test]
    fn given_series_json_when_getting_series_metadata_then_metadata_patch_is_valid() {
        let dir = tempfile::tempdir().unwrap();
        let mut series = Series::new("series", path_to_url(dir.path(), true), Default::default());
        assert_eq!(get_series_metadata(&series), None);

        std::fs::write(
            dir.path().join(SERIES_JSON),
            json!({ "metadata": metadata() }).to_string(),
        )
        .unwrap();
        let patch = get_series_metadata(&series).unwrap();
        let expected = SeriesMetadataPatch {
            title: Some("Sérìes".to_owned()),
            title_sort: Some("Sérìes".to_owned()),
            status: Some(SeriesStatus::Ended),
            summary: Some("formatted".to_owned()),
            publisher: Some("A publisher".to_owned()),
            age_rating: Some(18),
            total_book_count: Some(2),
            ..Default::default()
        };
        assert_eq!(patch, expected);

        series.oneshot = true;
        assert_eq!(get_series_metadata(&series), None);
        series.oneshot = false;
        std::fs::write(dir.path().join(SERIES_JSON), "{").unwrap();
        assert_eq!(get_series_metadata(&series), None);
    }

    #[test]
    fn given_another_series_json_when_getting_series_metadata_then_metadata_patch_is_valid() {
        let patch = patch_with(json!({"status": "Continuing", "description_formatted": null, "age_rating": null}));
        assert_eq!(patch.status, Some(SeriesStatus::Ongoing));
        assert_eq!(patch.summary.as_deref(), Some("text"));
        assert_eq!(patch.age_rating, None);
    }

    #[test]
    fn given_volume_when_getting_series_metadata_then_title_contains_the_year() {
        for (volume, title) in [
            (json!(2), "Sérìes (1990)"),
            (json!("2"), "Sérìes (1990)"),
            (json!(0), "Sérìes (1990)"),
            (json!(1), "Sérìes"),
            (json!(""), "Sérìes"),
            (json!(null), "Sérìes"),
        ] {
            let patch = patch_with(json!({ "volume": volume }));
            assert_eq!(patch.title.as_deref(), Some(title), "{volume}");
            assert_eq!(patch.title_sort, patch.title);
        }
    }

    /// Results taken from the original.
    #[test]
    fn conversions() {
        assert_eq!(parse_with(json!({"year": " 2020 "})).unwrap().year, 2020);
        assert_eq!(parse_with(json!({"year": 2020.7})).unwrap().year, 2020);
        assert_eq!(parse_with(json!({"name": 5})).unwrap().name, "5");
        assert_eq!(parse_with(json!({"name": true})).unwrap().name, "true");
        assert_eq!(parse_with(json!({"status": 1})).unwrap().status, SeriesStatus::Ongoing);
        assert_eq!(parse_with(json!({"age_rating": 3})).unwrap().age_rating, Some(15));
        assert_eq!(parse_with(json!({"age_rating": " 9+ "})).unwrap().age_rating, Some(9));
        for invalid in [
            json!({"year": "2020.5"}),
            json!({"year": ""}),
            json!({"year": true}),
            json!({"year": 99999999999i64}),
            json!({"volume": "x"}),
            json!({"name": ["a"]}),
            json!({"imprint": {}}),
            json!({"status": "ended"}),
            json!({"status": 5}),
            json!({"age_rating": "Teen"}),
            json!({"age_rating": ""}),
        ] {
            assert!(parse_with(invalid.clone()).is_err(), "{invalid}");
        }
    }

    #[test]
    fn required_properties() {
        for (key, _) in metadata().as_object().unwrap() {
            let is_optional = [
                "imprint",
                "description_text",
                "description_formatted",
                "volume",
                "age_rating",
                "collects",
            ]
            .contains(&key.as_str());
            assert_eq!(parse_with(json!({ key: null })).is_ok(), is_optional, "{key}");
        }
        let mut other_names = metadata();
        let object = other_names.as_object_mut().unwrap();
        object.remove("comicid");
        object.remove("comic_image");
        object.insert("cid".to_owned(), json!(1));
        object.insert("ComicImage".to_owned(), json!("x"));
        assert!(MylarMetadata::parse(json!({ "metadata": other_names }).to_string().as_bytes()).is_ok());
    }

    #[test]
    fn documents() {
        let json = json!({ "metadata": metadata() }).to_string();
        let utf16: Vec<u8> = json.encode_utf16().flat_map(u16::to_le_bytes).collect();
        for valid in [
            format!("\u{feff}{json}").into_bytes(),
            format!("{json} x").into_bytes(),
            utf16,
        ] {
            assert_eq!(MylarMetadata::parse(&valid).unwrap().name, "Sérìes");
        }
        for invalid in [
            "",
            "null",
            "[]",
            "{}",
            r#"{"metadata":null}"#,
            r#"{"metadata":"x"}"#,
            &json[1..],
        ] {
            assert!(MylarMetadata::parse(invalid.as_bytes()).is_err(), "{invalid}");
        }
    }
}
