//! JSON bodies, read with the same tolerance as Jackson with the settings of Komga.
//!
//! DTOs only need `#[derive(Deserialize)]` and `#[serde(rename_all = "camelCase")]`. Names of properties can have any
//! case, unknown properties are ignored, and text is converted to numbers and booleans.
use super::error::ApiError;
use super::negotiation::MediaRange;
use super::params::parse_date;
use super::validation::{Validate, Violations};
use axum::body::{Body, to_bytes};
use axum::extract::{FromRequest, OptionalFromRequest, Request};
use axum::http::{Method, StatusCode, header};
use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, SecondsFormat, TimeZone, Utc};
use indexmap::{IndexMap, IndexSet};
use komga_core::page::{Page, Pageable};
use serde::de::value::{MapAccessDeserializer, MapDeserializer, SeqDeserializer, StrDeserializer};
use serde::de::{DeserializeOwned, DeserializeSeed, Error as _, IntoDeserializer, MapAccess, Visitor};
use serde::ser::{SerializeStruct, Serializer};
use serde::{Deserialize, Deserializer, Serialize, forward_to_deserialize_any};
use serde_json::{Map, Value};
use std::fmt::Display;

/// Large enough for any request of the known clients. The original has no limit.
const MAX_BODY_SIZE: usize = 32 << 20;

/// An extractor for `@RequestBody`.
pub struct JsonBody<T>(pub T);

/// An extractor for `@Valid @RequestBody`.
pub struct ValidJson<T>(pub T);

impl<S: Sync, T: DeserializeOwned> FromRequest<S> for JsonBody<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, ApiError> {
        let body = <Self as OptionalFromRequest<S>>::from_request(request, state).await?;
        body.ok_or_else(missing_body)
    }
}

/// `Option<JsonBody<T>>` is for `@RequestBody(required = false)`: nothing, or `null`, is `None`.
impl<S: Sync, T: DeserializeOwned> OptionalFromRequest<S> for JsonBody<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, _: &S) -> Result<Option<Self>, ApiError> {
        let has_type = request.headers().contains_key(header::CONTENT_TYPE);
        let is_supported = check_content_type(&request);
        let bytes = read_body(request.into_body()).await?;
        if has_type || !bytes.is_empty() {
            is_supported?;
        }
        match bytes.is_empty() {
            true => Ok(None),
            false => Ok(from_slice_or_null(&bytes)?.map(JsonBody)),
        }
    }
}

impl<S: Sync, T: DeserializeOwned + Validate> FromRequest<S> for ValidJson<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, ApiError> {
        let JsonBody(body) = <JsonBody<T> as FromRequest<S>>::from_request(request, state).await?;
        let mut violations = Violations::default();
        body.validate(&mut violations);
        violations.into_result()?;
        Ok(ValidJson(body))
    }
}

/// Reads a small body.
pub async fn read_body(body: Body) -> Result<bytes::Bytes, ApiError> {
    to_bytes(body, MAX_BODY_SIZE)
        .await
        .map_err(|e| ApiError::bad_request(format!("Could not read the body: {e}")))
}

fn check_content_type(request: &Request) -> Result<(), ApiError> {
    let unsupported = |message: String| {
        const ACCEPTED: &str = "application/json, application/*+json";
        let error = ApiError::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, message).with_header(header::ACCEPT, ACCEPTED);
        match *request.method() == Method::PATCH {
            true => error.with_header(header::HeaderName::from_static("accept-patch"), ACCEPTED),
            false => error,
        }
    };
    let content_type = match request.headers().get(header::CONTENT_TYPE) {
        None => "application/octet-stream",
        Some(value) => value.to_str().unwrap_or_default(),
    };
    let Some(range) = MediaRange::parse(content_type) else {
        return Err(unsupported("Could not parse Content-Type.".into()));
    };
    if range.kind == "application" && (range.subtype == "json" || range.subtype.ends_with("+json")) {
        return Ok(());
    }
    Err(unsupported(format!("Content-Type '{content_type}' is not supported.")))
}

fn missing_body() -> ApiError {
    ApiError::bad_request("Required request body is missing")
}

pub fn from_slice<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, ApiError> {
    from_slice_or_null(bytes)?.ok_or_else(missing_body)
}

fn from_slice_or_null<T: DeserializeOwned>(bytes: &[u8]) -> Result<Option<T>, ApiError> {
    let parse_error = |e: &dyn Display| ApiError::bad_request(format!("JSON parse error: {e}"));
    // anything after the first value is ignored
    let value = Value::deserialize(&mut serde_json::Deserializer::from_slice(bytes)).map_err(|e| parse_error(&e))?;
    match value.is_null() {
        true => Ok(None),
        false => T::deserialize(Lenient(value)).map(Some).map_err(|e| parse_error(&e)),
    }
}

#[derive(Debug)]
struct LenientError {
    message: String,
    /// The value was a blank text for a number or a boolean, which Jackson reads as null.
    is_blank: bool,
}

impl Display for LenientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for LenientError {}

impl serde::de::Error for LenientError {
    fn custom<T: Display>(message: T) -> Self {
        LenientError {
            message: message.to_string(),
            is_blank: false,
        }
    }
}

struct Lenient(Value);

impl IntoDeserializer<'_, LenientError> for Lenient {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self {
        self
    }
}

fn mismatch(value: &Value, expected: &str) -> LenientError {
    let kind = match value {
        Value::Null => "null",
        Value::Bool(_) => "Boolean value",
        Value::Number(_) => "Number value",
        Value::String(_) => "String value",
        Value::Array(_) => "Array value",
        Value::Object(_) => "Object value",
    };
    LenientError::custom(format!("Cannot deserialize value of type `{expected}` from {kind}"))
}

/// The text, or an error if it's blank.
fn not_blank<'a>(text: &'a str, expected: &str) -> Result<&'a str, LenientError> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(LenientError {
            message: format!("Cannot coerce `null` to `{expected}` value"),
            is_blank: true,
        });
    }
    Ok(trimmed)
}

impl Lenient {
    fn integer(&self) -> Result<i64, LenientError> {
        match &self.0 {
            Value::Number(number) => number
                .as_i64()
                // decimals are cut
                .or_else(|| number.as_f64().filter(|n| n.abs() < i64::MAX as f64).map(|n| n as i64))
                .ok_or_else(|| LenientError::custom(format!("Numeric value ({number}) out of range"))),
            Value::String(text) => not_blank(text, "int")?.parse().map_err(|_| {
                LenientError::custom(format!(
                    "Cannot deserialize value of type `int` from String \"{text}\": not a valid `int` value"
                ))
            }),
            value => Err(mismatch(value, "int")),
        }
    }

    fn float(&self) -> Result<f64, LenientError> {
        match &self.0 {
            Value::Number(number) => number.as_f64().ok_or_else(|| mismatch(&self.0, "float")),
            Value::String(text) => not_blank(text, "float")?.parse().map_err(|_| {
                LenientError::custom(format!(
                    "Cannot deserialize value of type `float` from String \"{text}\": not a valid `float` value"
                ))
            }),
            value => Err(mismatch(value, "float")),
        }
    }

    fn boolean(&self) -> Result<bool, LenientError> {
        match &self.0 {
            Value::Bool(value) => Ok(*value),
            Value::Number(number) if !number.is_f64() => Ok(number.as_i64() != Some(0)),
            Value::String(text) => match not_blank(text, "boolean")? {
                "true" | "True" | "TRUE" => Ok(true),
                "false" | "False" | "FALSE" => Ok(false),
                _ => Err(LenientError::custom(format!(
                    "Cannot deserialize value of type `boolean` from String \"{text}\": only \
                     \"true\"/\"True\"/\"TRUE\" or \"false\"/\"False\"/\"FALSE\" recognized"
                ))),
            },
            value => Err(mismatch(value, "boolean")),
        }
    }
}

macro_rules! integers {
    ($($method:ident)*) => {
        $(fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, LenientError> {
            visitor.visit_i64(self.integer()?)
        })*
    };
}

impl<'de> Deserializer<'de> for Lenient {
    type Error = LenientError;

    integers!(deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64
              deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64);

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, LenientError> {
        match self.0 {
            Value::Null => visitor.visit_unit(),
            Value::Bool(value) => visitor.visit_bool(value),
            Value::Number(number) => match (number.as_u64(), number.as_i64()) {
                (Some(number), _) => visitor.visit_u64(number),
                (_, Some(number)) => visitor.visit_i64(number),
                _ => visitor.visit_f64(number.as_f64().unwrap_or(f64::NAN)),
            },
            Value::String(text) => visitor.visit_string(text),
            Value::Array(_) => self.deserialize_seq(visitor),
            Value::Object(object) => Properties::new(canonical_operator(object)).visit(visitor),
        }
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, LenientError> {
        visitor.visit_bool(self.boolean()?)
    }

    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, LenientError> {
        visitor.visit_f64(self.float()?)
    }

    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, LenientError> {
        visitor.visit_f64(self.float()?)
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, LenientError> {
        self.deserialize_string(visitor)
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, LenientError> {
        match self.0 {
            Value::String(text) => visitor.visit_string(text),
            Value::Number(number) => visitor.visit_string(number.to_string()),
            Value::Bool(value) => visitor.visit_string(value.to_string()),
            value => Err(mismatch(&value, "String")),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, LenientError> {
        match self.0 {
            Value::Null => visitor.visit_none(),
            _ => visitor.visit_some(self),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        visitor: V,
    ) -> Result<V::Value, LenientError> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, LenientError> {
        match self.0 {
            Value::Array(values) => SeqDeserializer::new(values.into_iter().map(Lenient)).deserialize_seq(visitor),
            value => Err(mismatch(&value, "List")),
        }
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, LenientError> {
        match self.0 {
            Value::Object(object) => Properties::new(object).visit(visitor),
            value => Err(mismatch(&value, "Object")),
        }
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, LenientError> {
        let Value::Object(object) = self.0 else {
            return Err(mismatch(&self.0, name));
        };
        // the last value wins when a property is repeated
        let mut known = Map::new();
        for (key, value) in object {
            if let Some(field) = find_ignore_case(fields, &key) {
                known.insert(field.to_string(), value);
            }
        }
        Properties::new(known).visit(visitor)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, LenientError> {
        let by_index = |index: Option<usize>| index.and_then(|i| variants.get(i)).copied();
        let variant = match &self.0 {
            // the case matters
            Value::String(text) => {
                let text = text.trim();
                let same = variants.iter().find(|v| **v == text).copied();
                same.or_else(|| by_index(text.parse().ok()))
            }
            Value::Number(number) => by_index(number.as_u64().map(|n| n as usize)),
            // Jackson finds the type from the names of the properties
            Value::Object(object) => {
                let mut found = object
                    .iter()
                    .filter_map(|(k, v)| Some((find_ignore_case(variants, k)?, v)));
                let (Some((variant, value)), None) = (found.next(), found.next()) else {
                    return Err(LenientError::custom(format!(
                        "Cannot deduce unique subtype of `{name}`"
                    )));
                };
                let entry = std::iter::once((variant, Lenient(value.clone())));
                let entry = MapDeserializer::new(entry);
                return visitor.visit_enum(MapAccessDeserializer::new(entry));
            }
            value => return Err(mismatch(value, name)),
        };
        let Some(variant) = variant else {
            return Err(LenientError::custom(format!(
                "Cannot deserialize value of type `{name}` from {}: not one of the values accepted for Enum class: [{}]",
                self.0,
                variants.join(", ")
            )));
        };
        visitor.visit_enum(StrDeserializer::new(variant))
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, LenientError> {
        visitor.visit_unit()
    }

    forward_to_deserialize_any! {
        i128 u128 char bytes byte_buf unit unit_struct tuple tuple_struct identifier
    }
}

fn find_ignore_case(names: &'static [&'static str], key: &str) -> Option<&'static str> {
    let exact = names.iter().find(|name| **name == key);
    exact
        .or_else(|| names.iter().find(|name| name.eq_ignore_ascii_case(key)))
        .copied()
}

/// Search operators can also have any case. Serde looks for the tag before anything else, so it can't be done later.
fn canonical_operator(object: Map<String, Value>) -> Map<String, Value> {
    const NAMES: &[&str] = &["operator", "value", "dateTime", "duration"];
    const OPERATORS: &[&str] = &[
        "is",
        "isNot",
        "contains",
        "doesNotContain",
        "beginsWith",
        "doesNotBeginWith",
        "endsWith",
        "doesNotEndWith",
        "greaterThan",
        "lessThan",
        "before",
        "after",
        "isInTheLast",
        "isNotInTheLast",
        "isNull",
        "isNotNull",
        "isTrue",
        "isFalse",
    ];
    if !object.keys().any(|k| k.eq_ignore_ascii_case("operator")) {
        return object;
    }
    let canonical = object
        .into_iter()
        .map(|(key, value)| match find_ignore_case(NAMES, &key) {
            Some("operator") => {
                let operator = value.as_str().and_then(|v| find_ignore_case(OPERATORS, v));
                ("operator".to_string(), operator.map(Value::from).unwrap_or(value))
            }
            Some(name) => (name.to_string(), value),
            None => (key, value),
        });
    canonical.collect()
}

struct Properties {
    entries: serde_json::map::IntoIter,
    value: Option<Value>,
}

impl Properties {
    fn new(object: Map<String, Value>) -> Self {
        Properties {
            entries: object.into_iter(),
            value: None,
        }
    }

    fn visit<'de, V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, LenientError> {
        visitor.visit_map(self)
    }

    fn take(&mut self) -> Result<Value, LenientError> {
        self.value
            .take()
            .ok_or_else(|| LenientError::custom("value is missing"))
    }
}

impl<'de> MapAccess<'de> for Properties {
    type Error = LenientError;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, LenientError> {
        let Some((key, value)) = self.entries.next() else {
            return Ok(None);
        };
        self.value = Some(value);
        seed.deserialize(Lenient(Value::String(key))).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, LenientError> {
        seed.deserialize(Lenient(self.take()?))
    }

    // `""` is read as null, but only for types which don't accept text
    fn next_value<V: Deserialize<'de>>(&mut self) -> Result<V, LenientError> {
        let value = self.take()?;
        let is_blank = value.as_str().is_some_and(|text| text.trim().is_empty());
        match V::deserialize(Lenient(value)) {
            Err(e) if is_blank && e.is_blank => V::deserialize(Lenient(Value::Null)),
            result => result,
        }
    }
}

/// A property of a `PATCH` request. Ports the `isSet` delegates of the update DTOs.
/// The field needs `#[serde(default)]`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Patch<T> {
    #[default]
    Absent,
    Null,
    Value(T),
}

impl<T> Patch<T> {
    /// Same as `isSet("name")`.
    pub fn is_set(&self) -> bool {
        !matches!(self, Patch::Absent)
    }

    pub fn as_ref(&self) -> Option<&T> {
        match self {
            Patch::Value(value) => Some(value),
            _ => None,
        }
    }

    /// The new value of a nullable property.
    pub fn or(self, current: Option<T>) -> Option<T> {
        match self {
            Patch::Absent => current,
            Patch::Null => None,
            Patch::Value(value) => Some(value),
        }
    }
}

impl<T> From<Option<T>> for Patch<T> {
    fn from(value: Option<T>) -> Self {
        value.map_or(Patch::Null, Patch::Value)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Patch<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Option::deserialize(deserializer).map(Patch::from)
    }
}

/// A `Set<String>` in a body. Jackson makes a `HashSet` of it, and its order is the one which is stored and shown.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(from = "Vec<String>")]
pub struct HashSetOrder(pub IndexSet<String>);

impl From<Vec<String>> for HashSetOrder {
    fn from(values: Vec<String>) -> Self {
        let mut set: IndexSet<String> = values.into_iter().collect();
        let mut capacity = 16;
        while set.len() > capacity / 4 * 3 {
            capacity *= 2;
        }
        let bucket = |text: &String| {
            let hash = text
                .encode_utf16()
                .fold(0u32, |hash, c| hash.wrapping_mul(31).wrapping_add(c.into()));
            (hash ^ (hash >> 16)) as usize & (capacity - 1)
        };
        // stable, like the lists in the buckets
        set.sort_by_cached_key(bucket);
        HashSetOrder(set)
    }
}

/// `#[serde(default, deserialize_with = "json::local_date")]`, for `Option<NaiveDate>` or `Patch<NaiveDate>`.
pub fn local_date<'de, D: Deserializer<'de>, T: From<Option<NaiveDate>>>(deserializer: D) -> Result<T, D::Error> {
    let value = Value::deserialize(deserializer)?;
    let number = |i: usize| value.get(i).and_then(Value::as_i64);
    let date = match &value {
        Value::Null => return Ok(None.into()),
        Value::String(text) if text.trim().is_empty() => return Ok(None.into()),
        // the time is ignored
        Value::String(text) => match text.trim().split_once('T') {
            Some((date, _)) => parse_date(date),
            None => parse_date(text.trim()),
        },
        Value::Number(days) => days
            .as_i64()
            .and_then(|days| i32::try_from(days).ok())
            .and_then(NaiveDate::from_epoch_days),
        Value::Array(parts) if parts.len() == 3 => match (number(0), number(1), number(2)) {
            (Some(year), Some(month), Some(day)) => NaiveDate::default()
                .with_day(1)
                .and_then(|d| d.with_year(year.try_into().ok()?))
                .and_then(|d| d.with_month(month.try_into().ok()?))
                .and_then(|d| d.with_day(day.try_into().ok()?)),
            _ => None,
        },
        _ => None,
    };
    let invalid = || {
        D::Error::custom(format!(
            "Cannot deserialize value of type `java.time.LocalDate` from {value}"
        ))
    };
    date.map(|d| Some(d).into()).ok_or_else(invalid)
}

/// For `@JsonFormat(pattern = "yyyy-MM-dd'T'HH:mm:ss'Z'")`. The time is written as it is, even if it's not UTC.
pub mod date_time {
    use super::*;

    const FORMAT: &str = "%Y-%m-%dT%H:%M:%SZ";

    pub fn serialize<S: Serializer>(value: &NaiveDateTime, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&value.format(FORMAT))
    }

    pub mod option {
        use super::*;

        pub fn serialize<S: Serializer>(value: &Option<NaiveDateTime>, serializer: S) -> Result<S::Ok, S::Error> {
            match value {
                Some(value) => super::serialize(value, serializer),
                None => serializer.serialize_none(),
            }
        }
    }
}

/// For a `LocalDateTime` without annotation: `2020-01-31T10:20:30.123456`, without zeros at the end.
pub mod local_date_time {
    use super::*;

    pub fn format(value: &NaiveDateTime) -> String {
        let text = value.format("%Y-%m-%dT%H:%M:%S%.9f").to_string();
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    }

    pub fn serialize<S: Serializer>(value: &NaiveDateTime, serializer: S) -> Result<S::Ok, S::Error> {
        let text = value.format("%Y-%m-%dT%H:%M:%S").to_string();
        match value.and_utc().timestamp_subsec_nanos() {
            0 => serializer.serialize_str(&text),
            _ => serializer.serialize_str(&format(value)),
        }
    }
}

/// For a `ZonedDateTime` or `OffsetDateTime`, in UTC: `2020-01-31T10:20:30.123456Z`, without zeros at the end.
pub mod zoned_date_time {
    use super::*;

    pub fn format(value: &DateTime<Utc>) -> String {
        let seconds = value.to_rfc3339_opts(SecondsFormat::Secs, true);
        match value.timestamp_subsec_nanos() {
            0 => seconds,
            _ => format!("{}Z", local_date_time::format(&value.naive_utc())),
        }
    }

    pub fn serialize<S: Serializer>(value: &DateTime<Utc>, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format(value))
    }

    /// In the timezone of the server, for a date made with `toZonedDateTime()`.
    pub mod local {
        use super::*;

        pub fn format(value: &DateTime<Utc>, zone: &impl TimeZone<Offset: Display>) -> String {
            let value = value.with_timezone(zone);
            let offset = value.format("%:z").to_string();
            let offset = if offset == "+00:00" { "Z" } else { &offset };
            let seconds = value.format("%Y-%m-%dT%H:%M:%S");
            match value.timestamp_subsec_nanos() {
                0 => format!("{seconds}{offset}"),
                _ => format!("{}{offset}", local_date_time::format(&value.naive_local())),
            }
        }

        pub fn serialize<S: Serializer>(value: &DateTime<Utc>, serializer: S) -> Result<S::Ok, S::Error> {
            serializer.serialize_str(&format(value, &Local))
        }
    }

    pub mod option {
        use super::*;

        pub fn serialize<S: Serializer>(value: &Option<DateTime<Utc>>, serializer: S) -> Result<S::Ok, S::Error> {
            match value {
                Some(value) => super::serialize(value, serializer),
                None => serializer.serialize_none(),
            }
        }
    }
}

/// The JSON of `Page` from Spring Data.
#[derive(Clone, Debug)]
pub struct PageJson<T>(pub Page<T>);

impl<T: Serialize> Serialize for PageJson<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let Page {
            content,
            pageable,
            total,
        } = &self.0;
        let (number, size) = pageable.page.unwrap_or((0, (*total).max(20) as u32));
        let total_pages = total.div_ceil(size.max(1) as u64);
        let sorted = !pageable.sort.is_empty();
        let sort = serde_json::json!({"empty": !sorted, "sorted": sorted, "unsorted": !sorted});
        let pageable = serde_json::json!({
            "pageNumber": number,
            "pageSize": size,
            "sort": sort,
            "offset": number as u64 * size as u64,
            "paged": true,
            "unpaged": false,
        });
        let mut page = serializer.serialize_struct("Page", 11)?;
        page.serialize_field("content", content)?;
        page.serialize_field("pageable", &pageable)?;
        page.serialize_field("last", &(number as u64 + 1 >= total_pages))?;
        page.serialize_field("totalElements", total)?;
        page.serialize_field("totalPages", &total_pages)?;
        page.serialize_field("size", &size)?;
        page.serialize_field("number", &number)?;
        page.serialize_field("first", &(number == 0))?;
        page.serialize_field("numberOfElements", &content.len())?;
        page.serialize_field("sort", &sort)?;
        page.serialize_field("empty", &content.is_empty())?;
        page.end()
    }
}

/// The JSON of pages in API v3. Ports `PageResponse.kt`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageResponse<T> {
    content: Vec<T>,
    page: u32,
    size: u32,
    total_elements: u64,
    total_pages: u64,
    first: bool,
    last: bool,
}

impl<T> PageResponse<T> {
    /// Ports `toPageResponse` of `PageResult.kt`.
    pub fn new(content: Vec<T>, total_elements: u64, pageable: &Pageable) -> Self {
        let (page, size) = pageable.page.unwrap_or((0, content.len() as u32));
        let total_pages = match pageable.page {
            _ if total_elements == 0 => 0,
            None => 1,
            Some((_, size)) => total_elements.div_ceil(size.max(1) as u64),
        };
        PageResponse {
            content,
            page,
            size,
            total_elements,
            total_pages,
            first: page == 0,
            last: page as u64 + 1 >= total_pages,
        }
    }
}

/// Keeps the order of properties, for a body like `Map<String, T>`.
pub type JsonMap<T> = IndexMap<String, T>;

#[cfg(test)]
mod tests {
    use super::*;
    use komga_core::search::{BookCondition, BookSearch, Equality, StringOp};

    #[derive(Debug, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Collection {
        name: String,
        ordered: bool,
        series_ids: Vec<String>,
    }

    komga_core::named_enum!(Size { Default = "DEFAULT", Large = "LARGE", Medium = "MEDIUM" });

    #[derive(Debug, Default, PartialEq, Deserialize)]
    #[serde(rename_all = "camelCase", default)]
    struct Settings {
        pool_size: Option<i32>,
        enabled: Option<bool>,
        number: Option<f32>,
        text: Option<String>,
        size: Option<Size>,
        port: Patch<i32>,
        #[serde(deserialize_with = "local_date")]
        date: Patch<NaiveDate>,
    }

    fn collection(json: &str) -> Result<Collection, ApiError> {
        from_slice(json.as_bytes())
    }

    fn settings(json: &str) -> Settings {
        from_slice(json.as_bytes()).unwrap_or_else(|e| panic!("{json}: {}", e.message()))
    }

    #[test]
    fn accepts_the_same_bodies_as_jackson() {
        for json in [
            r#"{"NAME":"a","Ordered":true,"SERIESIDS":["b"]}"#,
            r#"{"name":"a","ordered":"true","seriesIds":["b"],"foo":1}"#,
            r#"{"name":"a","ordered":"TRUE","seriesIds":["b"]}"#,
            r#"{"name":"a","ordered":1,"seriesIds":["b"]}"#,
            r#"{"name":"a","ordered":true,"seriesIds":["b"]} garbage"#,
            r#"{"name":"x","name":"a","ordered":true,"seriesIds":["b"]}"#,
            r#"{"name":"x","Name":"a","ordered":true,"seriesIds":["b"]}"#,
        ] {
            let parsed = collection(json).unwrap_or_else(|e| panic!("{json}: {}", e.message()));
            assert_eq!((parsed.name.as_str(), parsed.ordered), ("a", true), "{json}");
            assert_eq!(parsed.series_ids, ["b"], "{json}");
        }
        assert_eq!(
            collection(r#"{"name":5,"ordered":true,"seriesIds":[1]}"#).unwrap().name,
            "5"
        );
        assert_eq!(
            collection(r#"{"name":true,"ordered":true,"seriesIds":[]}"#)
                .unwrap()
                .name,
            "true"
        );
    }

    #[test]
    fn refuses_the_same_bodies_as_jackson() {
        for json in [
            r#"{"name":"","ordered":"yes","seriesIds":[]}"#,
            r#"{"name":"","ordered":1.5,"seriesIds":[]}"#,
            r#"{"name":"","ordered":"","seriesIds":[]}"#,
            r#"{"name":"","ordered":null,"seriesIds":[]}"#,
            r#"{"name":"","seriesIds":[]}"#,
            r#"{"name":{},"ordered":true,"seriesIds":[]}"#,
            r#"{"name":[],"ordered":true,"seriesIds":[]}"#,
            r#"{"name":null,"ordered":true,"seriesIds":[]}"#,
            r#"{"name":"","ordered":true,"seriesIds":"a"}"#,
            r#"{"name":"","ordered":true,"seriesIds":""}"#,
            r#"{"name":"","ordered":true,"seriesIds":null}"#,
            r#"{"name":"","ordered":true,"seriesIds":[],}"#,
            "{'name':'','ordered':true,'seriesIds':[]}",
            "[]",
            "\"x\"",
            "\"\"",
            "   ",
            "{",
            "nope",
        ] {
            let error = collection(json).expect_err(json);
            assert!(
                error.message().starts_with("JSON parse error: "),
                "{json}: {}",
                error.message()
            );
        }
        assert_eq!(
            collection("null").unwrap_err().message(),
            "Required request body is missing"
        );
    }

    #[test]
    fn converts_text_and_numbers() {
        assert_eq!(settings(r#"{"poolSize":"5"}"#).pool_size, Some(5));
        assert_eq!(settings(r#"{"poolSize":-1.7}"#).pool_size, Some(-1));
        assert_eq!(settings(r#"{"number":"1.5"}"#).number, Some(1.5));
        assert_eq!(settings(r#"{"number":2}"#).number, Some(2.0));
        // blank text is null, unless text is expected
        let blank = settings(r#"{"poolSize":"","enabled":"","number":" ","port":"","text":""}"#);
        let expected = Settings {
            text: Some(String::new()),
            port: Patch::Null,
            ..Settings::default()
        };
        assert_eq!(blank, expected);
        for json in [
            r#"{"poolSize":"abc"}"#,
            r#"{"poolSize":"-1.7"}"#,
            r#"{"poolSize":99999999999}"#,
            r#"{"poolSize":true}"#,
            r#"{"poolSize":[]}"#,
            r#"{"number":"zz"}"#,
        ] {
            assert!(from_slice::<Settings>(json.as_bytes()).is_err(), "{json}");
        }
    }

    #[test]
    fn enums_have_an_exact_case_or_an_index() {
        for json in [
            r#"{"size":"LARGE"}"#,
            r#"{"size":" LARGE "}"#,
            r#"{"size":1}"#,
            r#"{"size":"1"}"#,
        ] {
            assert_eq!(settings(json).size, Some(Size::Large), "{json}");
        }
        for json in [
            r#"{"size":"large"}"#,
            r#"{"size":"foo"}"#,
            r#"{"size":9}"#,
            r#"{"size":""}"#,
        ] {
            assert!(from_slice::<Settings>(json.as_bytes()).is_err(), "{json}");
        }
    }

    #[test]
    fn absent_is_not_null() {
        assert_eq!(settings("{}").port, Patch::Absent);
        assert_eq!(settings(r#"{"port":null}"#).port, Patch::Null);
        assert_eq!(settings(r#"{"port":1}"#).port, Patch::Value(1));
        assert_eq!(Patch::Absent.or(Some(2)), Some(2));
        assert_eq!(Patch::Null.or(Some(2)), None);
        assert_eq!(Patch::Value(1).or(Some(2)), Some(1));
    }

    #[test]
    fn reads_dates() {
        let date = |y, m, d| Patch::Value(NaiveDate::from_ymd_opt(y, m, d).unwrap());
        for (json, expected) in [
            (r#"{"date":"2020-01-31"}"#, date(2020, 1, 31)),
            (r#"{"date":"2020-01-31T10:00:00Z"}"#, date(2020, 1, 31)),
            (r#"{"date":[2020,1,31]}"#, date(2020, 1, 31)),
            (r#"{"date":5}"#, date(1970, 1, 6)),
            (r#"{"date":""}"#, Patch::Null),
            (r#"{"date":null}"#, Patch::Null),
            ("{}", Patch::Absent),
        ] {
            assert_eq!(settings(json).date, expected, "{json}");
        }
        for json in [
            r#"{"date":"zz"}"#,
            r#"{"date":"2020-1-1"}"#,
            r#"{"date":[2020,2,31]}"#,
            r#"{"date":true}"#,
        ] {
            assert!(from_slice::<Settings>(json.as_bytes()).is_err(), "{json}");
        }
    }

    #[test]
    fn search_conditions_have_any_case() {
        let expected = Some(BookCondition::AllOf(vec![
            BookCondition::Title(StringOp::BeginsWith { value: "x".into() }),
            BookCondition::LibraryId(Equality::IsNot { value: "y".into() }),
        ]));
        for json in [
            r#"{"condition":{"allOf":[{"title":{"operator":"beginsWith","value":"x"}},{"libraryId":{"operator":"isNot","value":"y"}}]}}"#,
            r#"{"Condition":{"ALLOF":[{"Title":{"OPERATOR":"BEGINSWITH","Value":"x"}},{"libraryid":{"operator":"IsNot","VALUE":"y"}}],"foo":1}}"#,
        ] {
            assert_eq!(from_slice::<BookSearch>(json.as_bytes()).unwrap().condition, expected);
        }
        for json in [
            r#"{"condition":{"foo":{}}}"#,
            r#"{"condition":{}}"#,
            r#"{"condition":{"title":{"operator":"is","value":"x"},"tag":{"operator":"isNull"}}}"#,
        ] {
            assert!(from_slice::<BookSearch>(json.as_bytes()).is_err(), "{json}");
        }
    }

    #[test]
    fn writes_dates_like_jackson() {
        #[derive(Serialize)]
        struct Dates {
            #[serde(serialize_with = "date_time::serialize")]
            pattern: NaiveDateTime,
            #[serde(serialize_with = "local_date_time::serialize")]
            local: NaiveDateTime,
            #[serde(serialize_with = "zoned_date_time::serialize")]
            zoned: DateTime<Utc>,
        }
        let json = |nanos: u32| {
            let zoned = DateTime::from_timestamp(1_798_194_300, nanos).unwrap();
            let local = zoned.naive_utc();
            serde_json::to_string(&Dates {
                pattern: local,
                local,
                zoned,
            })
            .unwrap()
        };
        assert_eq!(
            json(0),
            r#"{"pattern":"2026-12-25T10:25:00Z","local":"2026-12-25T10:25:00","zoned":"2026-12-25T10:25:00Z"}"#
        );
        assert_eq!(
            json(120_500_000),
            r#"{"pattern":"2026-12-25T10:25:00Z","local":"2026-12-25T10:25:00.1205","zoned":"2026-12-25T10:25:00.1205Z"}"#
        );
    }

    #[test]
    fn writes_dates_in_the_timezone_of_the_server() {
        let format = |nanos, zone: chrono_tz::Tz| {
            zoned_date_time::local::format(&DateTime::from_timestamp(1_798_194_292, nanos).unwrap(), &zone)
        };
        let new_york = chrono_tz::America::New_York;
        assert_eq!(format(515_000_000, new_york), "2026-12-25T05:24:52.515-05:00");
        assert_eq!(format(0, new_york), "2026-12-25T05:24:52-05:00");
        assert_eq!(format(0, chrono_tz::UTC), "2026-12-25T10:24:52Z");
    }

    /// Results taken from the original server.
    #[test]
    fn sets_have_the_order_of_a_hash_set() {
        let order = |json: &str| from_slice::<HashSetOrder>(json.as_bytes()).unwrap().0;
        let twelve = r#"["Zebra","apple","Mango","kiwi","pear","fig","plum"]"#;
        let expected = ["plum", "apple", "kiwi", "pear", "Zebra", "fig", "Mango"];
        assert!(order(twelve).iter().eq(expected), "{:?}", order(twelve));
        // the table grows after 12 values
        let thirteen =
            r#"["Zebra","apple","Mango","kiwi","pear","fig","plum"," sea ","b2","b1","aa","bb","cc","Zebra"]"#;
        let expected = [
            "plum", "aa", "bb", "cc", "kiwi", "Zebra", "fig", "Mango", " sea ", "b1", "b2", "apple", "pear",
        ];
        assert!(order(thirteen).iter().eq(expected), "{:?}", order(thirteen));
    }

    #[test]
    fn pages_are_the_same_as_the_original() {
        let json = |content: Vec<i32>, pageable: Pageable, total| {
            serde_json::to_string(&PageJson(Page::new(content, &pageable, total, true))).unwrap()
        };
        assert_eq!(
            json(vec![1, 2], Pageable::paged(1, 2), 18),
            r#"{"content":[1,2],"pageable":{"pageNumber":1,"pageSize":2,"sort":{"empty":true,"sorted":false,"unsorted":true},"offset":2,"paged":true,"unpaged":false},"last":false,"totalElements":18,"totalPages":9,"size":2,"number":1,"first":false,"numberOfElements":2,"sort":{"empty":true,"sorted":false,"unsorted":true},"empty":false}"#
        );
        assert_eq!(
            json(vec![], Pageable::paged(0, 1).sorted("name", true), 0),
            r#"{"content":[],"pageable":{"pageNumber":0,"pageSize":1,"sort":{"empty":false,"sorted":true,"unsorted":false},"offset":0,"paged":true,"unpaged":false},"last":true,"totalElements":0,"totalPages":0,"size":1,"number":0,"first":true,"numberOfElements":0,"sort":{"empty":false,"sorted":true,"unsorted":false},"empty":true}"#
        );
        let page = PageResponse::new(Vec::<i32>::new(), 0, &Pageable::paged(0, 2));
        assert_eq!(
            serde_json::to_string(&page).unwrap(),
            r#"{"content":[],"page":0,"size":2,"totalElements":0,"totalPages":0,"first":true,"last":true}"#
        );
        let page = PageResponse::new(vec![1, 2, 3], 3, &Pageable::unpaged());
        assert_eq!(
            serde_json::to_string(&page).unwrap(),
            r#"{"content":[1,2,3],"page":0,"size":3,"totalElements":3,"totalPages":1,"first":true,"last":true}"#
        );
    }
}
