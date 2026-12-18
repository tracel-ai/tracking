//! The lines of a report.
//!
//! Each line is a JSON object with a `"type"` key. Task ids are global ids,
//! `<origin>.<task>` (see [`tracking_core::process`]), times are seconds since the Unix
//! epoch, and durations are seconds. `FORMAT.md` in the repository describes the format for
//! other languages.

mod parse;

use crate::json;
use serde::{Deserialize, Serialize};
use std::error::Error;
use std::fmt;
use std::str::FromStr;
use tracking_core::{Attributes, Value};

/// The format version this crate writes, and the newest it reads.
pub const VERSION: u32 = 1;

/// One line of a report.
///
/// [`Display`](fmt::Display) writes it as JSON without a newline, and [`FromStr`] reads it.
/// Its keys can come in any order, and a key that appears twice makes the line invalid.
/// Reading a line whose `type` isn't its first key needs a JSON deserializer.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Line {
    /// A process started writing.
    Process(ProcessLine),
    /// A task started.
    TaskStart(TaskStartLine),
    /// A task's progress or attributes changed.
    TaskUpdate(TaskUpdateLine),
    /// A metric was recorded.
    Metric(MetricLine),
    /// An event happened.
    Event(EventLine),
    /// Something was produced.
    Output(OutputLine),
    /// A task ended.
    TaskEnd(TaskEndLine),
    /// A type this version doesn't know. Writing it back writes only its type, `unknown`.
    Unknown,
}

impl fmt::Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let json = serde_json::to_string(self).map_err(|_| fmt::Error)?;
        f.write_str(&json)
    }
}

impl FromStr for Line {
    type Err = ParseError;

    /// Reads a line, without its newline.
    fn from_str(text: &str) -> Result<Line, ParseError> {
        serde_json::from_str(text).map_err(ParseError)
    }
}

/// Error returned when a line isn't valid.
#[derive(Debug)]
pub struct ParseError(serde_json::Error);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid report line: {}", self.0)
    }
}

impl Error for ParseError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.0)
    }
}

/// A process started writing. Comes before the process's other lines.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct ProcessLine {
    /// The format version the process writes.
    pub version: u32,
    /// The process's id, used as the prefix of its task ids. It never contains a `.`.
    pub origin: String,
    /// The operating system's id for the process.
    pub pid: u32,
    /// The global id of the parent task, from
    /// [`PARENT_ENV`](tracking_core::process::PARENT_ENV).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The process's working directory, which relative paths in outputs are relative to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// When the process started writing.
    pub time: f64,
}

/// A task started.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TaskStartLine {
    /// The task's global id.
    pub task: String,
    /// The global id of the parent task. `None` for a top-level task of the process.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The task's name.
    pub name: String,
    /// The task's attributes.
    #[serde(
        default,
        skip_serializing_if = "Attributes::is_empty",
        serialize_with = "json::serialize_attributes"
    )]
    pub attributes: Attributes,
    /// The unit of the task's steps, like `"B"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// When the task started.
    pub time: f64,
}

/// A task's progress or attributes changed.
///
/// `done`, `total` and `message` come together: a line with `done` gives the task's whole
/// progress, and then a missing `total` or `message` means it has none.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TaskUpdateLine {
    /// The task's global id.
    pub task: String,
    /// Steps done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<u64>,
    /// Total number of steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    /// What the task was doing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Attributes that were set. The task's other attributes are unchanged.
    #[serde(
        default,
        skip_serializing_if = "Attributes::is_empty",
        serialize_with = "json::serialize_attributes"
    )]
    pub attributes: Attributes,
    /// When it changed.
    pub time: f64,
}

/// A metric was recorded.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct MetricLine {
    /// The global id of the task it belongs to, or none outside every task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// The origin of the process that wrote it, when `task` is none. A line with a task
    /// has the origin in the task's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// The metric's name.
    pub name: String,
    /// The metric's value. It may be NaN or infinite.
    #[serde(
        serialize_with = "json::serialize_number",
        deserialize_with = "json::deserialize_number"
    )]
    pub value: f64,
    /// The unit the value is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Whether a higher or a lower value is better.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub better: Option<Better>,
    /// The metric's attributes.
    #[serde(
        default,
        skip_serializing_if = "Attributes::is_empty",
        serialize_with = "json::serialize_attributes"
    )]
    pub attributes: Attributes,
    /// When it was recorded.
    pub time: f64,
}

/// An event happened.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct EventLine {
    /// The global id of the task it belongs to, or none outside every task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// The origin of the process that wrote it, when `task` is none. A line with a task
    /// has the origin in the task's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// The event's name.
    pub name: String,
    /// The event's attributes.
    #[serde(
        default,
        skip_serializing_if = "Attributes::is_empty",
        serialize_with = "json::serialize_attributes"
    )]
    pub attributes: Attributes,
    /// When it happened.
    pub time: f64,
}

/// Something was produced: a file, a URL, an id, a version.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct OutputLine {
    /// The global id of the task that produced it, or none outside every task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    /// The origin of the process that wrote it, when `task` is none. A line with a task
    /// has the origin in the task's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// The output's name, like `"image"` or `"report"`.
    pub name: String,
    /// What was produced. A relative path is relative to the process's `cwd`. A missing
    /// value is read as `null`.
    #[serde(default = "json::null", serialize_with = "json::serialize_value")]
    pub value: Value,
    /// The output's attributes.
    #[serde(
        default,
        skip_serializing_if = "Attributes::is_empty",
        serialize_with = "json::serialize_attributes"
    )]
    pub attributes: Attributes,
    /// When it was recorded.
    pub time: f64,
}

/// A task ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct TaskEndLine {
    /// The task's global id.
    pub task: String,
    /// How it ended.
    pub outcome: Outcome,
    /// Why it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// How long it ran, in seconds, from a monotonic clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    /// When it ended.
    pub time: f64,
}

/// How a task ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum Outcome {
    /// The task finished its work.
    Succeeded,
    /// The task failed. See [`TaskEndLine::reason`].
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
