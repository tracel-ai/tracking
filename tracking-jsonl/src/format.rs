//! The lines of a report.
//!
//! Each line is a JSON object with a `"type"` key. Task ids are global ids,
//! `<origin>.<task>` (see [`tracking_core::process`]), times are seconds since the Unix
//! epoch, and durations are seconds. `FORMAT.md` in the repository describes the format for
//! other languages.

use crate::json;
use serde::de::{self, Deserializer, IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::error::Error;
use std::fmt;
use std::str::FromStr;
use tracking_core::{Attributes, Value};

/// The format version this crate writes, and the newest it reads.
pub const VERSION: u32 = 1;

/// One line of a report.
///
/// [`Display`](fmt::Display) writes it as JSON without a newline, and [`FromStr`] reads it.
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

/// Fallback representation used only when `"type"` is not the first JSON key.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum TaggedLine {
    Process(ProcessLine),
    TaskStart(TaskStartLine),
    TaskUpdate(TaskUpdateLine),
    Metric(MetricLine),
    Event(EventLine),
    Output(OutputLine),
    TaskEnd(TaskEndLine),
    #[serde(other)]
    Unknown,
}

impl From<TaggedLine> for Line {
    fn from(line: TaggedLine) -> Line {
        match line {
            TaggedLine::Process(v) => Line::Process(v),
            TaggedLine::TaskStart(v) => Line::TaskStart(v),
            TaggedLine::TaskUpdate(v) => Line::TaskUpdate(v),
            TaggedLine::Metric(v) => Line::Metric(v),
            TaggedLine::Event(v) => Line::Event(v),
            TaggedLine::Output(v) => Line::Output(v),
            TaggedLine::TaskEnd(v) => Line::TaskEnd(v),
            TaggedLine::Unknown => Line::Unknown,
        }
    }
}

struct MetricNumber(f64);

impl<'de> Deserialize<'de> for MetricNumber {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<MetricNumber, D::Error> {
        json::deserialize_number(deserializer).map(MetricNumber)
    }
}

/// Custom `Deserialize` that streams directly from the JSON object when `"type"` is the
/// first key (avoiding serde's internally-tagged `Content` AST buffering), falling back to
/// buffering only when `"type"` appears later.
impl<'de> Deserialize<'de> for Line {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Line, D::Error> {
        struct LineVisitor;

        impl<'de> Visitor<'de> for LineVisitor {
            type Value = Line;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a report line object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Line, A::Error> {
                let Some(first_key) = map.next_key::<Cow<'de, str>>()? else {
                    return Err(de::Error::missing_field("type"));
                };
                if first_key == "type" {
                    let tag: Cow<'de, str> = map.next_value()?;
                    return match tag.as_ref() {
                        "process" => deserialize_process(map).map(Line::Process),
                        "task_start" => deserialize_task_start(map).map(Line::TaskStart),
                        "task_update" => deserialize_task_update(map).map(Line::TaskUpdate),
                        "metric" => deserialize_metric(map).map(Line::Metric),
                        "event" => deserialize_event(map).map(Line::Event),
                        "output" => deserialize_output(map).map(Line::Output),
                        "task_end" => deserialize_task_end(map).map(Line::TaskEnd),
                        _ => {
                            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                            Ok(Line::Unknown)
                        }
                    };
                }
                // Fallback for JSON objects where `"type"` is not the first key.
                let mut obj = serde_json::Map::new();
                obj.insert(first_key.into_owned(), map.next_value()?);
                while let Some((k, v)) = map.next_entry::<String, serde_json::Value>()? {
                    obj.insert(k, v);
                }
                let tagged: TaggedLine = serde_json::from_value(serde_json::Value::Object(obj))
                    .map_err(de::Error::custom)?;
                Ok(tagged.into())
            }
        }

        deserializer.deserialize_map(LineVisitor)
    }
}

fn deserialize_process<'de, A: MapAccess<'de>>(mut map: A) -> Result<ProcessLine, A::Error> {
    let mut version = None;
    let mut origin = None;
    let mut pid = None;
    let mut parent = None;
    let mut cwd = None;
    let mut time = None;
    while let Some(key) = map.next_key::<Cow<'de, str>>()? {
        match key.as_ref() {
            "version" => version = Some(map.next_value()?),
            "origin" => origin = Some(map.next_value()?),
            "pid" => pid = Some(map.next_value()?),
            "parent" => parent = map.next_value()?,
            "cwd" => cwd = map.next_value()?,
            "time" => time = Some(map.next_value()?),
            _ => {
                let _: IgnoredAny = map.next_value()?;
            }
        }
    }
    Ok(ProcessLine {
        version: version.ok_or_else(|| de::Error::missing_field("version"))?,
        origin: origin.ok_or_else(|| de::Error::missing_field("origin"))?,
        pid: pid.ok_or_else(|| de::Error::missing_field("pid"))?,
        parent,
        cwd,
        time: time.ok_or_else(|| de::Error::missing_field("time"))?,
    })
}

fn deserialize_task_start<'de, A: MapAccess<'de>>(mut map: A) -> Result<TaskStartLine, A::Error> {
    let mut task = None;
    let mut parent = None;
    let mut name = None;
    let mut attributes = None;
    let mut unit = None;
    let mut time = None;
    while let Some(key) = map.next_key::<Cow<'de, str>>()? {
        match key.as_ref() {
            "task" => task = Some(map.next_value()?),
            "parent" => parent = map.next_value()?,
            "name" => name = Some(map.next_value()?),
            "attributes" => attributes = Some(map.next_value()?),
            "unit" => unit = map.next_value()?,
            "time" => time = Some(map.next_value()?),
            _ => {
                let _: IgnoredAny = map.next_value()?;
            }
        }
    }
    Ok(TaskStartLine {
        task: task.ok_or_else(|| de::Error::missing_field("task"))?,
        parent,
        name: name.ok_or_else(|| de::Error::missing_field("name"))?,
        attributes: attributes.unwrap_or_default(),
        unit,
        time: time.ok_or_else(|| de::Error::missing_field("time"))?,
    })
}

fn deserialize_task_update<'de, A: MapAccess<'de>>(mut map: A) -> Result<TaskUpdateLine, A::Error> {
    let mut task = None;
    let mut done = None;
    let mut total = None;
    let mut message = None;
    let mut attributes = None;
    let mut time = None;
    while let Some(key) = map.next_key::<Cow<'de, str>>()? {
        match key.as_ref() {
            "task" => task = Some(map.next_value()?),
            "done" => done = map.next_value()?,
            "total" => total = map.next_value()?,
            "message" => message = map.next_value()?,
            "attributes" => attributes = Some(map.next_value()?),
            "time" => time = Some(map.next_value()?),
            _ => {
                let _: IgnoredAny = map.next_value()?;
            }
        }
    }
    Ok(TaskUpdateLine {
        task: task.ok_or_else(|| de::Error::missing_field("task"))?,
        done,
        total,
        message,
        attributes: attributes.unwrap_or_default(),
        time: time.ok_or_else(|| de::Error::missing_field("time"))?,
    })
}

fn deserialize_metric<'de, A: MapAccess<'de>>(mut map: A) -> Result<MetricLine, A::Error> {
    let mut task = None;
    let mut origin = None;
    let mut name = None;
    let mut value = None;
    let mut unit = None;
    let mut better = None;
    let mut attributes = None;
    let mut time = None;
    while let Some(key) = map.next_key::<Cow<'de, str>>()? {
        match key.as_ref() {
            "task" => task = map.next_value()?,
            "origin" => origin = map.next_value()?,
            "name" => name = Some(map.next_value()?),
            "value" => value = Some(map.next_value::<MetricNumber>()?.0),
            "unit" => unit = map.next_value()?,
            "better" => better = map.next_value()?,
            "attributes" => attributes = Some(map.next_value()?),
            "time" => time = Some(map.next_value()?),
            _ => {
                let _: IgnoredAny = map.next_value()?;
            }
        }
    }
    Ok(MetricLine {
        task,
        origin,
        name: name.ok_or_else(|| de::Error::missing_field("name"))?,
        value: value.ok_or_else(|| de::Error::missing_field("value"))?,
        unit,
        better,
        attributes: attributes.unwrap_or_default(),
        time: time.ok_or_else(|| de::Error::missing_field("time"))?,
    })
}

fn deserialize_event<'de, A: MapAccess<'de>>(mut map: A) -> Result<EventLine, A::Error> {
    let mut task = None;
    let mut origin = None;
    let mut name = None;
    let mut attributes = None;
    let mut time = None;
    while let Some(key) = map.next_key::<Cow<'de, str>>()? {
        match key.as_ref() {
            "task" => task = map.next_value()?,
            "origin" => origin = map.next_value()?,
            "name" => name = Some(map.next_value()?),
            "attributes" => attributes = Some(map.next_value()?),
            "time" => time = Some(map.next_value()?),
            _ => {
                let _: IgnoredAny = map.next_value()?;
            }
        }
    }
    Ok(EventLine {
        task,
        origin,
        name: name.ok_or_else(|| de::Error::missing_field("name"))?,
        attributes: attributes.unwrap_or_default(),
        time: time.ok_or_else(|| de::Error::missing_field("time"))?,
    })
}

fn deserialize_output<'de, A: MapAccess<'de>>(mut map: A) -> Result<OutputLine, A::Error> {
    let mut task = None;
    let mut origin = None;
    let mut name = None;
    let mut value = None;
    let mut attributes = None;
    let mut time = None;
    while let Some(key) = map.next_key::<Cow<'de, str>>()? {
        match key.as_ref() {
            "task" => task = map.next_value()?,
            "origin" => origin = map.next_value()?,
            "name" => name = Some(map.next_value()?),
            "value" => value = Some(map.next_value()?),
            "attributes" => attributes = Some(map.next_value()?),
            "time" => time = Some(map.next_value()?),
            _ => {
                let _: IgnoredAny = map.next_value()?;
            }
        }
    }
    Ok(OutputLine {
        task,
        origin,
        name: name.ok_or_else(|| de::Error::missing_field("name"))?,
        value: value.unwrap_or(Value::Null),
        attributes: attributes.unwrap_or_default(),
        time: time.ok_or_else(|| de::Error::missing_field("time"))?,
    })
}

fn deserialize_task_end<'de, A: MapAccess<'de>>(mut map: A) -> Result<TaskEndLine, A::Error> {
    let mut task = None;
    let mut outcome = None;
    let mut reason = None;
    let mut duration = None;
    let mut time = None;
    while let Some(key) = map.next_key::<Cow<'de, str>>()? {
        match key.as_ref() {
            "task" => task = Some(map.next_value()?),
            "outcome" => outcome = Some(map.next_value()?),
            "reason" => reason = map.next_value()?,
            "duration" => duration = map.next_value()?,
            "time" => time = Some(map.next_value()?),
            _ => {
                let _: IgnoredAny = map.next_value()?;
            }
        }
    }
    Ok(TaskEndLine {
        task: task.ok_or_else(|| de::Error::missing_field("task"))?,
        outcome: outcome.ok_or_else(|| de::Error::missing_field("outcome"))?,
        reason,
        duration,
        time: time.ok_or_else(|| de::Error::missing_field("time"))?,
    })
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
