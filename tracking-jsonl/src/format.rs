//! The lines of a report.
//!
//! Each line is a JSON object with a `"type"` key. Task ids are global ids,
//! `<origin>.<task>` (see [`tracking_core::process`]), and times are seconds since the Unix
//! epoch. `FORMAT.md` in the repository describes the format for other languages.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// One line of a report.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
#[non_exhaustive]
pub enum Line {
    /// A process started writing.
    Process(ProcessLine),
    /// A task started.
    Start(StartLine),
    /// How far a task had come.
    Progress(ProgressLine),
    /// A task reported a result.
    Metric(MetricLine),
    /// A task reported a point of a series.
    Point(PointLine),
    /// A task reported a file it produced.
    Artifact(ArtifactLine),
    /// A task ended.
    End(EndLine),
    /// A type this version doesn't know.
    #[serde(other)]
    Unknown,
}

impl Line {
    /// Parses a line, without the newline.
    pub fn parse(text: &str) -> serde_json::Result<Line> {
        serde_json::from_str(text)
    }
}

impl fmt::Display for Line {
    /// Formats the line as JSON, without a newline.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let json = serde_json::to_string(self).map_err(|_| fmt::Error)?;
        f.write_str(&json)
    }
}

/// A process started writing. Comes before the process's other lines.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ProcessLine {
    /// The format version, [`FORMAT_VERSION`](crate::FORMAT_VERSION).
    pub version: u32,
    /// The process's tag, used as the prefix of its task ids.
    pub origin: String,
    /// The process id.
    pub pid: u32,
    /// The global id of the parent task, from [`PARENT_ENV`](tracking_core::process::PARENT_ENV).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// When the process started writing.
    pub time: f64,
}

/// A task started.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct StartLine {
    /// The task's global id.
    pub id: String,
    /// The global id of the parent task. `None` for a top-level task of the process.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The task's name.
    pub name: String,
    /// The kind of task.
    #[serde(default)]
    pub kind: TaskKind,
    /// The task's fields.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub fields: BTreeMap<String, FieldValue>,
    /// The unit of the task's steps, like `"B"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// When the task started.
    pub time: f64,
}

/// A task's progress.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ProgressLine {
    /// The task's global id.
    pub id: String,
    /// Steps done.
    pub done: u64,
    /// Total number of steps, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// What the task was doing, if it said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// When the progress was read.
    pub time: f64,
}

/// A metric.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct MetricLine {
    /// The global id of the task it belongs to, or none outside every task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// The metric's name.
    pub name: String,
    /// The metric's value.
    pub value: f64,
    /// The unit the value is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Whether a higher or a lower value is better.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub better: Option<Better>,
    /// When it was reported.
    pub time: f64,
}

/// A point of a series.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PointLine {
    /// The global id of the task it belongs to, or none outside every task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// The series it belongs to.
    pub series: String,
    /// Where on the series it falls.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u64>,
    /// The point's value.
    pub value: f64,
    /// When it was reported.
    pub time: f64,
}

/// A file a task produced.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ArtifactLine {
    /// The global id of the task that produced it, or none outside every task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// Where the file is, as the program gave it.
    pub path: String,
    /// When it was reported.
    pub time: f64,
}

/// A task ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct EndLine {
    /// The task's global id.
    pub id: String,
    /// How it ended.
    pub outcome: Outcome,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// When it ended.
    pub time: f64,
}

/// The kind of a task.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum TaskKind {
    /// Ordinary work.
    #[default]
    Work,
    /// A measured region.
    Measure,
    /// A kind this version doesn't know.
    #[serde(other)]
    Unknown,
}

/// How a task ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum Outcome {
    /// The task finished its work.
    Succeeded,
    /// The task failed. See [`EndLine::reason`].
    Failed,
    /// The task's thread panicked.
    Panicked,
    /// The task stopped before it finished, without failing.
    Cancelled,
    /// An outcome this version doesn't know.
    #[serde(other)]
    Unknown,
}

/// Whether a higher or a lower value of a metric is better.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum Better {
    /// A higher value is better.
    Higher,
    /// A lower value is better.
    Lower,
    /// A value this version doesn't know.
    #[serde(other)]
    Unknown,
}

/// The value of a field: a JSON boolean, number or string.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FieldValue {
    /// A boolean.
    Bool(bool),
    /// A number that fits a `u64`.
    U64(u64),
    /// A negative number that fits an `i64`.
    I64(i64),
    /// Any other number.
    F64(f64),
    /// A string.
    String(String),
}

impl From<&tracking_core::Value> for FieldValue {
    fn from(value: &tracking_core::Value) -> FieldValue {
        match value {
            tracking_core::Value::Bool(value) => FieldValue::Bool(*value),
            tracking_core::Value::U64(value) => FieldValue::U64(*value),
            tracking_core::Value::I64(value) => FieldValue::I64(*value),
            tracking_core::Value::F64(value) => FieldValue::F64(*value),
            tracking_core::Value::String(value) => FieldValue::String(value.clone()),
            other => FieldValue::String(other.to_string()),
        }
    }
}

impl fmt::Display for FieldValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FieldValue::Bool(value) => value.fmt(f),
            FieldValue::U64(value) => value.fmt(f),
            FieldValue::I64(value) => value.fmt(f),
            FieldValue::F64(value) => value.fmt(f),
            FieldValue::String(value) => f.write_str(value),
        }
    }
}
