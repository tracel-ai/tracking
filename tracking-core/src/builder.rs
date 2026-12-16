use crate::event::TaskKind;
use crate::subscriber::{self, Dispatch};
use crate::task::State;
use crate::{EnteredTask, Field, Task, Value};
use std::borrow::Cow;
use std::fmt;

/// Builds a task.
///
/// The parent is the current task at the time the builder is created, unless
/// [`child_of`](TaskBuilder::child_of) is called. If no subscriber is installed, the builder
/// does nothing and starts a disabled task.
///
/// ```
/// use tracking_core::TaskBuilder;
///
/// let download = TaskBuilder::new("download").total(12).entered();
/// download.inc(1);
/// ```
#[must_use = "the task does not start until `start` or `entered` is called"]
pub struct TaskBuilder {
    name: Cow<'static, str>,
    kind: TaskKind,
    parent: Task,
    total: Option<u64>,
    unit: Option<Cow<'static, str>>,
    fields: Vec<Field>,
    subscriber: Option<Dispatch>,
}

impl TaskBuilder {
    /// Returns a builder for a task named `name`.
    pub fn new(name: impl Into<Cow<'static, str>>) -> TaskBuilder {
        let parent = Task::current();
        TaskBuilder {
            subscriber: parent.dispatch().or_else(subscriber::current),
            name: name.into(),
            kind: TaskKind::Work,
            parent,
            total: None,
            unit: None,
            fields: Vec::new(),
        }
    }

    /// Sets the kind of task. The default is [`TaskKind::Work`].
    pub fn kind(mut self, kind: TaskKind) -> TaskBuilder {
        self.kind = kind;
        self
    }

    /// Sets the parent task.
    pub fn child_of(mut self, parent: &Task) -> TaskBuilder {
        self.subscriber = parent.dispatch().or_else(subscriber::current);
        self.parent = parent.clone();
        self
    }

    /// Sets the total number of steps.
    pub fn total(mut self, total: u64) -> TaskBuilder {
        self.total = Some(total);
        self
    }

    /// Sets the unit of the steps, like `"B"` for a download counted in bytes. Subscribers
    /// use it to show sizes and rates.
    pub fn unit(mut self, unit: impl Into<Cow<'static, str>>) -> TaskBuilder {
        self.unit = Some(unit.into());
        self
    }

    /// Adds a field.
    pub fn field(mut self, name: impl Into<Cow<'static, str>>, value: impl Into<Value>) -> Self {
        if self.subscriber.is_some() {
            self.fields.push(Field {
                name: name.into(),
                value: value.into(),
            });
        }
        self
    }

    /// Returns `true` if the task will be disabled because no subscriber is installed.
    ///
    /// Use it to skip computing fields that nobody will see.
    pub fn is_disabled(&self) -> bool {
        self.subscriber.is_none()
    }

    /// Starts the task.
    pub fn start(self) -> Task {
        let Some(subscriber) = self.subscriber else {
            return Task::none();
        };
        let parent = self.parent.id();
        let state = State::new(
            parent,
            self.name,
            self.kind,
            self.fields,
            self.total,
            self.unit,
        );
        Task::open(state, subscriber)
    }

    /// Starts the task and makes it the current task on this thread.
    pub fn entered(self) -> EnteredTask {
        self.start().entered()
    }
}

impl fmt::Debug for TaskBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskBuilder")
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("parent", &self.parent)
            .field("total", &self.total)
            .field("unit", &self.unit)
            .field("fields", &self.fields)
            .finish_non_exhaustive()
    }
}
