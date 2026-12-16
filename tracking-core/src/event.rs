//! Events sent to subscribers.
//!
//! A task produces an [`Event::Start`], then any number of metrics, points and artifacts,
//! then an [`Event::End`]. Progress has no event. Subscribers keep the [`TaskView`] from
//! `Start` and read progress from it when they need it.

use crate::task::State;
use crate::{Field, Progress, TaskId};
use std::borrow::Cow;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

/// An event sent to a subscriber.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Event {
    /// A task started.
    Start(TaskView),
    /// A metric was recorded.
    Metric(Metric),
    /// A point of a series was recorded.
    Point(Point),
    /// A file was produced.
    Artifact(Artifact),
    /// A task ended.
    End(TaskEnd),
}

impl Event {
    /// Returns the task the event belongs to, if any.
    pub fn task(&self) -> Option<TaskId> {
        match self {
            Event::Start(view) => Some(view.id()),
            Event::Metric(metric) => metric.task,
            Event::Point(point) => point.task,
            Event::Artifact(artifact) => artifact.task,
            Event::End(end) => Some(end.task),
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

    /// Returns the task's kind.
    pub fn kind(&self) -> TaskKind {
        self.state.kind
    }

    /// Returns the task's fields.
    pub fn fields(&self) -> &[Field] {
        &self.state.fields
    }

    /// Returns the time the task started.
    pub fn started_at(&self) -> SystemTime {
        self.state.started_at
    }

    /// Returns the task's current progress.
    pub fn progress(&self) -> Progress {
        self.state.progress()
    }

    /// Returns the unit of the task's steps, like `"B"` for bytes, if one was set.
    pub fn unit(&self) -> Option<&str> {
        self.state.unit.as_deref()
    }

    /// Returns the task's current message, if one is set. See
    /// [`Task::set_message`](crate::Task::set_message).
    pub fn message(&self) -> Option<Arc<str>> {
        self.state.message()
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
            .field("kind", &self.kind())
            .field("fields", &self.fields())
            .field("progress", &self.progress())
            .field("unit", &self.unit())
            .field("message", &self.message())
            .finish_non_exhaustive()
    }
}

/// The kind of a task.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TaskKind {
    /// A regular task.
    Work,
    /// A region being measured. Subscribers should not do any work while one is open.
    Measure,
}

/// A task ended.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct TaskEnd {
    /// The task.
    pub task: TaskId,
    /// How it ended.
    pub outcome: Outcome,
    /// When it ended.
    pub time: SystemTime,
}

/// How a task ended.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Outcome {
    /// The task succeeded.
    Succeeded,
    /// [`Task::fail`](crate::Task::fail) was called.
    Failed {
        /// The reason given to `fail`.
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
    /// Returns `true` if the task succeeded.
    pub fn is_success(&self) -> bool {
        matches!(self, Outcome::Succeeded)
    }
}

/// Whether higher or lower values of a metric are better.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    /// Higher is better, like accuracy or throughput.
    HigherIsBetter,
    /// Lower is better, like loss or latency.
    LowerIsBetter,
}

/// A metric was recorded.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Metric {
    /// The task, or `None` if there was no current task.
    pub task: Option<TaskId>,
    /// The metric's name.
    pub name: Cow<'static, str>,
    /// The value.
    pub value: f64,
    /// The unit.
    pub unit: Option<Cow<'static, str>>,
    /// Whether higher or lower is better.
    pub direction: Option<Direction>,
    /// When it was recorded.
    pub time: SystemTime,
}

/// A point of a series was recorded.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Point {
    /// The task, or `None` if there was no current task.
    pub task: Option<TaskId>,
    /// The series' name.
    pub series: Cow<'static, str>,
    /// The step.
    pub step: Option<u64>,
    /// The value.
    pub value: f64,
    /// When it was recorded.
    pub time: SystemTime,
}

/// A file was produced.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Artifact {
    /// The task, or `None` if there was no current task.
    pub task: Option<TaskId>,
    /// The path, as given.
    pub path: PathBuf,
    /// When it was reported.
    pub time: SystemTime,
}
