//! The endpoint `metrics`, with the metrics of Komga. Those of the JVM and of Spring don't exist here.
use super::{json_response, nothing};
use crate::state::AppState;
use crate::web::error::{ApiError, has_safe_extension};
use crate::web::params::Params;
use crate::web::request::RequestInfo;
use crate::web::security::KomgaPrincipal;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, header};
use axum::response::Response;
use komga_core::model::UserRole;
use komga_service::services::Services;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Statistic {
    Value,
    Count,
    TotalTime,
    Max,
}

impl Statistic {
    fn name(self) -> &'static str {
        match self {
            Statistic::Value => "VALUE",
            Statistic::Count => "COUNT",
            Statistic::TotalTime => "TOTAL_TIME",
            Statistic::Max => "MAX",
        }
    }
}

struct Sample {
    /// Each metric has at most one tag here.
    tag: Option<(&'static str, String)>,
    measurements: Vec<(Statistic, f64)>,
}

struct Metric {
    name: &'static str,
    description: &'static str,
    base_unit: Option<&'static str>,
    samples: Vec<Sample>,
}

/// In the order of their names. A metric without samples doesn't exist.
fn all(s: &Services) -> Vec<Metric> {
    let counts = s.entity_metrics.get();
    let tasks = s.task_metrics.get();
    let gauge = |name, description, base_unit, samples| Metric {
        name,
        description,
        base_unit: Some(base_unit),
        samples,
    };
    let count = |value: i64| {
        vec![Sample {
            tag: None,
            measurements: vec![(Statistic::Value, value as f64)],
        }]
    };
    let by_library = |values: HashMap<String, i64>| {
        let sample = |(library, value)| Sample {
            tag: Some(("library", library)),
            measurements: vec![(Statistic::Value, value as f64)],
        };
        values.into_iter().map(sample).collect::<Vec<_>>()
    };
    let by_type = |kind: &str| Some(("type", kind.to_owned()));
    // these two are there before the first task
    let timer = |tag, count: u64, total: f64, max: f64| Sample {
        tag,
        measurements: vec![
            (Statistic::Count, count as f64),
            (Statistic::TotalTime, total),
            (Statistic::Max, max),
        ],
    };
    let counter = |tag, count: u64| Sample {
        tag,
        measurements: vec![(Statistic::Count, count as f64)],
    };
    let mut executions = vec![timer(None, 0, 0.0, 0.0)];
    let mut failures = vec![counter(None, 0)];
    for (kind, m) in &tasks {
        if m.count > 0 {
            let (total, max) = (m.total_time.as_secs_f64(), m.max_time.as_secs_f64());
            executions.push(timer(by_type(kind), m.count, total, max));
        }
        if m.failures > 0 {
            failures.push(counter(by_type(kind), m.failures));
        }
    }
    let mut metrics = vec![
        gauge("komga.books", "The number of books", "count", by_library(counts.books)),
        gauge(
            "komga.books.filesize",
            "The cumulated filesize of books",
            "bytes",
            by_library(counts.books_filesize),
        ),
        gauge(
            "komga.collections",
            "The number of collections",
            "count",
            count(counts.collections),
        ),
        gauge(
            "komga.libraries",
            "The number of libraries",
            "count",
            count(counts.libraries),
        ),
        gauge(
            "komga.readlists",
            "The number of readlists",
            "count",
            count(counts.read_lists),
        ),
        gauge(
            "komga.series",
            "The number of series",
            "count",
            by_library(counts.series),
        ),
        gauge(
            "komga.sidecars",
            "The number of sidecars",
            "count",
            by_library(counts.sidecars),
        ),
        gauge("komga.tasks.execution", "Task execution time", "seconds", executions),
        Metric {
            name: "komga.tasks.failure",
            description: "Count of failed tasks",
            base_unit: None,
            samples: failures,
        },
    ];
    metrics.retain(|m| !m.samples.is_empty());
    metrics
}

impl Metric {
    /// The samples with all of these tags together, or `None` without any.
    fn to_json(&self, tags: &[(&str, &str)]) -> Option<Value> {
        let has_tags = |s: &&Sample| {
            let tag = s.tag.as_ref().map(|(key, value)| (*key, value.as_str()));
            tags.iter().all(|t| Some(*t) == tag)
        };
        let mut measurements: Vec<(Statistic, f64)> = vec![];
        let mut available: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for sample in self.samples.iter().filter(has_tags) {
            for (statistic, value) in &sample.measurements {
                match measurements.iter_mut().find(|(s, _)| s == statistic) {
                    Some((Statistic::Max, total)) => *total = total.max(*value),
                    Some((_, total)) => *total += value,
                    None => measurements.push((*statistic, *value)),
                }
            }
            if let Some((key, value)) = &sample.tag
                && tags.is_empty()
            {
                available.entry(key).or_default().insert(value);
            }
        }
        if measurements.is_empty() {
            return None;
        }
        let measurement =
            |(statistic, value): &(Statistic, f64)| json!({"statistic": statistic.name(), "value": value});
        let tag = |(tag, values): (&&str, &BTreeSet<&str>)| json!({"tag": tag, "values": values});
        let mut json = json!({"name": self.name});
        // the original only describes the timer and the counter without tags
        if tags.is_empty() || !self.name.starts_with("komga.tasks.") {
            json["description"] = self.description.into();
        }
        if let Some(unit) = self.base_unit {
            json["baseUnit"] = unit.into();
        }
        json["measurements"] = measurements.iter().map(measurement).collect();
        json["availableTags"] = available.iter().map(tag).collect();
        Some(json)
    }
}

pub async fn list_names(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    principal.require(UserRole::Admin)?;
    let names: Vec<_> = all(&state.services).iter().map(|m| m.name).collect();
    Ok(json_response(&headers, &json!({ "names": names })))
}

pub async fn metric(
    State(state): State<AppState>,
    principal: KomgaPrincipal,
    Path(name): Path<String>,
    params: Params,
    info: RequestInfo,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    principal.require(UserRole::Admin)?;
    let tags = params.list("tag").unwrap_or_default();
    let tags: Option<Vec<_>> = tags.iter().map(|t| t.split_once(':')).collect();
    let tags = tags.ok_or_else(|| ApiError::bad_request("Each tag parameter must be in the form 'key:value'"))?;
    let metrics = all(&state.services);
    let found = metrics.iter().find(|m| m.name == name).and_then(|m| m.to_json(&tags));
    let Some(json) = found else {
        return Ok(nothing());
    };
    let mut response = json_response(&headers, &json);
    if !has_safe_extension(&info.path) {
        let value = HeaderValue::from_static("inline;filename=f.txt");
        response.headers_mut().insert(header::CONTENT_DISPOSITION, value);
    }
    Ok(response)
}
