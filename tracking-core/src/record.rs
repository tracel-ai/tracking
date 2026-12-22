//! Records sent to subscribers.
//!
//! A task produces a [`Record::TaskStart`], then any number of updates, metrics, events and
//! outputs, then a [`Record::TaskEnd`]. Progress and the task's message have no record:
//! subscribers keep the [`TaskView`] from `TaskStart` and read them when they need them.

use crate::task::State;
use crate::{Attributes, Progress, TaskId, Value};
use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

/// A record sent to a subscriber.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Record {
    /// A task started.
    TaskStart(TaskView),
    /// A task's attributes changed.
    TaskUpdate(TaskUpdate),
    /// A metric was recorded.
    Metric(Metric),
    /// An event happened.
    Event(Event),
    /// Something was produced.
    Output(Output),
    /// A task ended.
    TaskEnd(TaskEnd),
}

impl Record {
    /// Returns the task the record belongs to, if any.
    pub fn task(&self) -> Option<TaskId> {
        match self {
            Record::TaskStart(view) => Some(view.id()),
            Record::TaskUpdate(update) => Some(update.task),
            Record::Metric(metric) => metric.task,
            Record::Event(event) => event.task,
            Record::Output(output) => output.task,
            Record::TaskEnd(end) => Some(end.task),
        }
    }
}

/// A read-only view of a task.
///
/// Holding a view does not keep the task open.
#[derive(Clone)]
pub struct TaskView {
    state: Arc<State>,
}

impl TaskView {
    pub(crate) fn new(state: Arc<State>) -> TaskView {
        TaskView { state }
    }

    /// Returns the task's id.
    pub fn id(&self) -> TaskId {
        self.state.id
    }

    /// Returns the parent's id, or `None` for a top-level task of this process.
    ///
    /// A top-level task may still have a parent in another process; see
    /// [`Origin::parent`](crate::process::Origin::parent).
    pub fn parent(&self) -> Option<TaskId> {
        self.state.parent
    }

    /// Returns the task's name.
    pub fn name(&self) -> &str {
        &self.state.name
    }

    /// Returns a copy of the task's attributes as they are now.
    pub fn attributes(&self) -> Attributes {
        Attributes::clone(&self.state.attributes())
    }

    /// Calls `f` with the task's attributes as they are now, without copying them. The task
    /// can change while `f` runs, without `f` seeing it.
    pub fn with_attributes<R>(&self, f: impl FnOnce(&Attributes) -> R) -> R {
        f(&self.state.attributes())
    }

    /// Returns the unit of the task's steps, like `"B"` for bytes, if one was set.
    pub fn unit(&self) -> Option<&str> {
        self.state.unit.as_deref()
    }

    /// Returns the time the task started.
    pub fn started_at(&self) -> SystemTime {
        self.state.started_at
    }

    /// Returns the time since the task started, from a monotonic clock.
    pub fn elapsed(&self) -> Duration {
        self.state.started.elapsed()
    }

    /// Returns the task's progress as it is now.
    pub fn progress(&self) -> Progress {
        self.state.progress()
    }

    /// Returns the task's message, if one is set. See
    /// [`Task::set_message`](crate::Task::set_message).
    pub fn message(&self) -> Option<String> {
        self.state.message().map(|message| message.to_string())
    }

    /// Calls `f` with the task's message as it is now, without copying it. The task can
    /// change while `f` runs, without `f` seeing it.
    pub fn with_message<R>(&self, f: impl FnOnce(Option<&str>) -> R) -> R {
        f(self.state.message().as_deref())
    }

    /// Returns `true` if the task has ended.
    pub fn is_finished(&self) -> bool {
        self.state.is_finished()
    }
}

impl fmt::Debug for TaskView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskView")
            .field("id", &self.id())
            .field("parent", &self.parent())
            .field("name", &self.name())
            .field("attributes", &self.attributes())
            .field("unit", &self.unit())
            .field("progress", &self.progress())
            .field("message", &self.message())
            .finish_non_exhaustive()
    }
}

/// A task's attributes changed. See [`Task::set_attr`](crate::Task::set_attr).
#[derive(Clone, Debug)]
pub struct TaskUpdate {
    pub(crate) task: TaskId,
    pub(crate) attributes: Attributes,
    pub(crate) time: SystemTime,
}

impl TaskUpdate {
    /// Returns the task.
    pub fn task(&self) -> TaskId {
        self.task
    }

    /// Returns the attributes that were set. The task's other attributes are unchanged.
    pub fn attributes(&self) -> &Attributes {
        &self.attributes
    }

    /// Returns when they were set.
    pub fn time(&self) -> SystemTime {
        self.time
    }
}

/// A task ended.
#[derive(Clone, Debug)]
pub struct TaskEnd {
    pub(crate) task: TaskId,
    pub(crate) outcome: Outcome,
    pub(crate) time: SystemTime,
    pub(crate) duration: Duration,
}

impl TaskEnd {
    /// Returns the task.
    pub fn task(&self) -> TaskId {
        self.task
    }

    /// Returns how it ended.
    pub fn outcome(&self) -> &Outcome {
        &self.outcome
    }

    /// Returns when it ended.
    pub fn time(&self) -> SystemTime {
        self.time
    }

    /// Returns how long it ran, from a monotonic clock.
    pub fn duration(&self) -> Duration {
        self.duration
    }
}

/// How a task ended.
///
/// A task told to end in several ways ends in the most severe: panicked, then failed, then
/// cancelled.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Outcome {
    /// The task succeeded.
    Succeeded,
    /// [`Task::fail`](crate::Task::fail) was called.
    #[non_exhaustive]
    Failed {
        /// The reason given to the first call to `fail`.
        reason: String,
    },
    /// A panic unwound through a scope where the task was current, or the last handle was
    /// dropped during a panic.
    Panicked,
    /// [`Task::cancel`](crate::Task::cancel) was called, or the future of an instrumented
    /// `async fn` was dropped before it finished.
    Cancelled,
}

impl Outcome {
    /// Returns [`Outcome::Failed`] with `reason`, to compare an outcome with in a test.
    pub fn failed(reason: impl Into<String>) -> Outcome {
        Outcome::Failed {
            reason: reason.into(),
        }
    }

    /// Returns `true` if the task succeeded.
    pub fn is_success(&self) -> bool {
        matches!(self, Outcome::Succeeded)
    }
}

/// Whether higher or lower values of a metric are better.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Better {
    /// Higher is better, like throughput or a hit rate.
    Higher,
    /// Lower is better, like latency or an error rate.
    Lower,
}

/// A metric was recorded.
///
/// A metric recorded several times is a series, in the order it was recorded.
#[derive(Clone, Debug)]
pub struct Metric {
    pub(crate) task: Option<TaskId>,
    pub(crate) name: Cow<'static, str>,
    pub(crate) value: f64,
    pub(crate) unit: Option<Cow<'static, str>>,
    pub(crate) better: Option<Better>,
    pub(crate) attributes: Attributes,
    pub(crate) time: SystemTime,
}

impl Metric {
    /// Returns the task, or `None` if it was recorded with no current task.
    pub fn task(&self) -> Option<TaskId> {
        self.task
    }

    /// Returns the metric's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the value. It may be NaN or infinite.
    pub fn value(&self) -> f64 {
        self.value
    }

    /// Returns the unit, like `"ms"`.
    pub fn unit(&self) -> Option<&str> {
        self.unit.as_deref()
    }

    /// Returns whether higher or lower values are better, if that was given.
    pub fn better(&self) -> Option<Better> {
        self.better
    }

    /// Returns the metric's attributes.
    pub fn attributes(&self) -> &Attributes {
        &self.attributes
    }

    /// Returns when it was recorded.
    pub fn time(&self) -> SystemTime {
        self.time
    }
}

/// Something happened, like a request being retried or a cache being missed.
#[derive(Clone, Debug)]
pub struct Event {
    pub(crate) task: Option<TaskId>,
    pub(crate) name: Cow<'static, str>,
    pub(crate) attributes: Attributes,
    pub(crate) time: SystemTime,
}

impl Event {
    /// Returns the task, or `None` if it was recorded with no current task.
    pub fn task(&self) -> Option<TaskId> {
        self.task
    }

    /// Returns the event's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns the event's attributes.
    pub fn attributes(&self) -> &Attributes {
        &self.attributes
    }

    /// Returns when it happened.
    pub fn time(&self) -> SystemTime {
        self.time
    }
}

/// Something a task produced: a file, a URL, an id, a version, a count.
#[derive(Clone, Debug)]
pub struct Output {
    pub(crate) task: Option<TaskId>,
    pub(crate) name: Cow<'static, str>,
    pub(crate) value: Value,
    pub(crate) attributes: Attributes,
    pub(crate) time: SystemTime,
}

impl Output {
    /// Returns the task, or `None` if it was recorded with no current task.
    pub fn task(&self) -> Option<TaskId> {
        self.task
    }

    /// Returns the output's name, like `"image"` or `"report"`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Returns what was produced.
    pub fn value(&self) -> &Value {
        &self.value
    }

    /// Returns the output's attributes, like its format or size.
    pub fn attributes(&self) -> &Attributes {
        &self.attributes
    }

    /// Returns when it was recorded.
    pub fn time(&self) -> SystemTime {
        self.time
    }
}
