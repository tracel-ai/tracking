use crate::record::{Better, Event, Metric, Output, Record};
use crate::subscriber::{self, Dispatch};
use crate::task::State;
use crate::{Attributes, EnteredTask, Task, TaskId, ToValue, Value};
use std::borrow::Cow;
use std::time::SystemTime;

/// Builds a task.
///
/// The parent is the current task at the time the builder is created, unless
/// [`child_of`](TaskBuilder::child_of) is called. If no subscriber is installed, the builder
/// does nothing and starts a disabled task.
///
/// ```
/// use tracking_core::TaskBuilder;
///
/// let download = TaskBuilder::new("download")
///     .attr("url", "https://example.com/model.bin")
///     .total(12)
///     .entered();
/// download.inc(1);
/// ```
#[must_use = "the task does not start until `start` or `entered` is called"]
#[derive(Debug)]
pub struct TaskBuilder {
    name: Cow<'static, str>,
    parent: Task,
    total: Option<u64>,
    unit: Option<Cow<'static, str>>,
    attributes: Attributes,
    subscriber: Option<Dispatch>,
}

impl TaskBuilder {
    /// Returns a builder for a task named `name`.
    pub fn new(name: impl Into<Cow<'static, str>>) -> TaskBuilder {
        let parent = Task::current();
        TaskBuilder {
            subscriber: subscriber::for_child(&parent),
            name: name.into(),
            parent,
            total: None,
            unit: None,
            attributes: Attributes::new(),
        }
    }

    /// Sets the parent task.
    ///
    /// The parent decides which subscriber the task reports to, so it also decides
    /// [`is_disabled`](TaskBuilder::is_disabled).
    pub fn child_of(mut self, parent: &Task) -> TaskBuilder {
        self.subscriber = subscriber::for_child(parent);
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

    /// Adds an attribute.
    ///
    /// To skip computing a value nobody will see, check
    /// [`is_disabled`](TaskBuilder::is_disabled) first, or use `tracking::task!`, which does.
    pub fn attr(mut self, name: impl Into<Cow<'static, str>>, value: impl ToValue) -> TaskBuilder {
        self.attributes.insert(name, value);
        self
    }

    /// Returns `true` if the task will be disabled because no subscriber is installed.
    ///
    /// Use it to skip computing attributes that nobody will see.
    pub fn is_disabled(&self) -> bool {
        self.subscriber.is_none()
    }

    /// Starts the task.
    pub fn start(self) -> Task {
        let Some(subscriber) = self.subscriber else {
            return Task::none();
        };
        let parent = self.parent.id();
        let state = State::new(parent, self.name, self.attributes, self.total, self.unit);
        Task::open(state, subscriber)
    }

    /// Starts the task and makes it the current task on this thread.
    pub fn entered(self) -> EnteredTask {
        self.start().entered()
    }
}

/// Where a metric, an event or an output goes.
#[derive(Debug)]
struct Target {
    subscriber: Option<Dispatch>,
    task: Option<TaskId>,
    attributes: Attributes,
}

impl Target {
    fn new(task: &Task) -> Target {
        Target {
            subscriber: subscriber::for_record(task),
            task: task.id(),
            attributes: Attributes::new(),
        }
    }

    fn attr(&mut self, name: impl Into<Cow<'static, str>>, value: impl ToValue) {
        if self.subscriber.is_some() {
            self.attributes.insert(name, value);
        }
    }
}

/// Builds a metric, a number measured while a task runs. Returned by [`Task::metric`].
///
/// A metric recorded several times is a series, in the order it was recorded. Attributes
/// say what each value was measured on, like a batch or a file.
///
/// ```
/// # let task = tracking_core::Task::none();
/// task.metric("latency").unit("ms").lower_is_better().record(3.2);
/// task.metric("rows_per_second").attr("file", "users.csv").record(52_000.0);
/// ```
#[must_use = "the metric is not reported until `record` is called"]
#[derive(Debug)]
pub struct MetricBuilder {
    target: Target,
    name: Cow<'static, str>,
    unit: Option<Cow<'static, str>>,
    better: Option<Better>,
}

impl MetricBuilder {
    pub(crate) fn new(task: &Task, name: Cow<'static, str>) -> MetricBuilder {
        MetricBuilder {
            target: Target::new(task),
            name,
            unit: None,
            better: None,
        }
    }

    /// Sets the unit, such as `"ms"` or `"MB/s"`.
    pub fn unit(mut self, unit: impl Into<Cow<'static, str>>) -> MetricBuilder {
        self.unit = Some(unit.into());
        self
    }

    /// Sets whether higher or lower values are better.
    pub fn better(mut self, better: Better) -> MetricBuilder {
        self.better = Some(better);
        self
    }

    /// Marks higher values as better.
    pub fn higher_is_better(self) -> MetricBuilder {
        self.better(Better::Higher)
    }

    /// Marks lower values as better.
    pub fn lower_is_better(self) -> MetricBuilder {
        self.better(Better::Lower)
    }

    /// Adds an attribute. The value is only converted if a subscriber will receive it.
    pub fn attr(mut self, name: impl Into<Cow<'static, str>>, value: impl ToValue) -> Self {
        self.target.attr(name, value);
        self
    }

    /// Reports the metric. The value may be NaN or infinite.
    pub fn record(self, value: f64) {
        let Target {
            subscriber,
            task,
            attributes,
        } = self.target;
        if let Some(subscriber) = subscriber {
            subscriber.emit(&Record::Metric(Metric {
                task,
                name: self.name,
                value,
                unit: self.unit,
                better: self.better,
                attributes,
                time: SystemTime::now(),
            }));
        }
    }
}

/// Builds an event. Returned by [`Task::event`].
///
/// ```
/// # let task = tracking_core::Task::none();
/// task.event("retry").attr("attempt", 2).attr("error", "timed out").record();
/// ```
#[must_use = "the event is not reported until `record` is called"]
#[derive(Debug)]
pub struct EventBuilder {
    target: Target,
    name: Cow<'static, str>,
}

impl EventBuilder {
    pub(crate) fn new(task: &Task, name: Cow<'static, str>) -> EventBuilder {
        EventBuilder {
            target: Target::new(task),
            name,
        }
    }

    /// Adds an attribute. The value is only converted if a subscriber will receive it.
    pub fn attr(mut self, name: impl Into<Cow<'static, str>>, value: impl ToValue) -> Self {
        self.target.attr(name, value);
        self
    }

    /// Reports the event.
    pub fn record(self) {
        let Target {
            subscriber,
            task,
            attributes,
        } = self.target;
        if let Some(subscriber) = subscriber {
            subscriber.emit(&Record::Event(Event {
                task,
                name: self.name,
                attributes,
                time: SystemTime::now(),
            }));
        }
    }
}

/// Builds an output, something a task produced. Returned by [`Task::output`].
///
/// The value can be a path, a URL, an id, a version, a count or any other [`Value`]. A task
/// can record several outputs with the same name, like one for each file it wrote.
///
/// ```
/// # let task = tracking_core::Task::none();
/// task.output("image", "registry.example.com/app:1.4").record();
/// task.output("report", std::path::Path::new("out/report.html")).attr("format", "html").record();
/// ```
#[must_use = "the output is not reported until `record` is called"]
#[derive(Debug)]
pub struct OutputBuilder {
    target: Target,
    name: Cow<'static, str>,
    value: Value,
}

impl OutputBuilder {
    pub(crate) fn new(task: &Task, name: Cow<'static, str>, value: impl ToValue) -> OutputBuilder {
        let target = Target::new(task);
        let value = match target.subscriber {
            Some(_) => value.to_value(),
            None => Value::Null,
        };
        OutputBuilder {
            target,
            name,
            value,
        }
    }

    /// Adds an attribute. The value is only converted if a subscriber will receive it.
    pub fn attr(mut self, name: impl Into<Cow<'static, str>>, value: impl ToValue) -> Self {
        self.target.attr(name, value);
        self
    }

    /// Reports the output.
    pub fn record(self) {
        let Target {
            subscriber,
            task,
            attributes,
        } = self.target;
        if let Some(subscriber) = subscriber {
            subscriber.emit(&Record::Output(Output {
                task,
                name: self.name,
                value: self.value,
                attributes,
                time: SystemTime::now(),
            }));
        }
    }
}
