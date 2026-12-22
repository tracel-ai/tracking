use crate::record::{Better, Event, Metric, Output, Record};
use crate::subscriber::{self, Dispatch};
use crate::task::{State, with_current_state};
use crate::{Attributes, EnteredTask, MetricValue, Task, TaskId, ToValue, Value};
use std::borrow::Cow;
use std::time::SystemTime;

#[derive(Debug)]
struct TaskBuilderInner {
    name: Cow<'static, str>,
    parent: Option<TaskId>,
    total: Option<u64>,
    unit: Option<Cow<'static, str>>,
    attributes: Attributes,
    subscriber: Option<Dispatch>,
}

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
pub struct TaskBuilder(Option<TaskBuilderInner>);

impl TaskBuilder {
    /// Returns a builder for a task named `name`.
    #[inline(always)]
    pub fn new(name: impl Into<Cow<'static, str>>) -> TaskBuilder {
        if !subscriber::has_active() {
            return TaskBuilder(None);
        }
        TaskBuilder::new_active(name.into())
    }

    #[inline(never)]
    fn new_active(name: Cow<'static, str>) -> TaskBuilder {
        let (parent, subscriber) = with_current_state(|parent| {
            let id = parent.map(|state| state.id);
            let subscriber = subscriber::for_child_state(parent);
            (id, subscriber)
        });
        TaskBuilder(Some(TaskBuilderInner {
            name,
            parent,
            total: None,
            unit: None,
            attributes: Attributes::new(),
            subscriber,
        }))
    }

    /// Returns a builder for a child of `parent`, skipping the current-task lookup.
    #[inline(always)]
    pub(crate) fn new_child(name: impl Into<Cow<'static, str>>, parent: &Task) -> TaskBuilder {
        if !subscriber::has_active() {
            return TaskBuilder(None);
        }
        TaskBuilder::new_child_active(name.into(), parent)
    }

    #[inline]
    fn new_child_active(name: Cow<'static, str>, parent: &Task) -> TaskBuilder {
        let Some(subscriber) = subscriber::for_child(parent) else {
            return TaskBuilder(None);
        };
        TaskBuilder(Some(TaskBuilderInner {
            name,
            parent: parent.id(),
            total: None,
            unit: None,
            attributes: Attributes::new(),
            subscriber: Some(subscriber),
        }))
    }

    /// Sets the parent task.
    ///
    /// The parent decides which subscriber the task reports to, so it also decides
    /// [`is_disabled`](TaskBuilder::is_disabled).
    #[inline(always)]
    pub fn child_of(mut self, parent: &Task) -> TaskBuilder {
        if let Some(inner) = &mut self.0 {
            inner.subscriber = subscriber::for_child(parent);
            inner.parent = parent.id();
        }
        self
    }

    /// Sets the total number of steps.
    #[inline(always)]
    pub fn total(mut self, total: u64) -> TaskBuilder {
        if let Some(inner) = &mut self.0 {
            inner.total = Some(total);
        }
        self
    }

    /// Sets the unit of the steps, like `"B"` for a download counted in bytes. Subscribers
    /// use it to show sizes and rates.
    #[inline(always)]
    pub fn unit(mut self, unit: impl Into<Cow<'static, str>>) -> TaskBuilder {
        if let Some(inner) = &mut self.0 {
            inner.unit = Some(unit.into());
        }
        self
    }

    /// Reserves space for `additional` attributes if the task will be recorded.
    #[inline(always)]
    pub(crate) fn reserve_attrs(mut self, additional: usize) -> TaskBuilder {
        if let Some(inner) = &mut self.0 {
            if inner.subscriber.is_some() {
                inner.attributes.reserve(additional);
            }
        }
        self
    }

    /// Adds an attribute.
    ///
    /// To skip computing a value nobody will see, check
    /// [`is_disabled`](TaskBuilder::is_disabled) first, or use `tracking::task!`, which does.
    #[inline(always)]
    pub fn attr(mut self, name: impl Into<Cow<'static, str>>, value: impl ToValue) -> TaskBuilder {
        if let Some(inner) = &mut self.0 {
            inner.attributes.insert(name, value);
        }
        self
    }

    /// Returns `true` if the task will be disabled because no subscriber is installed.
    ///
    /// Use it to skip computing attributes that nobody will see.
    #[inline(always)]
    pub fn is_disabled(&self) -> bool {
        match &self.0 {
            Some(inner) => inner.subscriber.is_none(),
            None => true,
        }
    }

    /// Starts the task.
    #[inline(always)]
    pub fn start(self) -> Task {
        let Some(inner) = self.0 else {
            return Task::none();
        };
        TaskBuilder::start_inner(inner)
    }

    #[inline]
    fn start_inner(inner: TaskBuilderInner) -> Task {
        let Some(subscriber) = inner.subscriber else {
            return Task::none();
        };
        let state = State::new(
            inner.parent,
            inner.name,
            inner.attributes,
            inner.total,
            inner.unit,
            subscriber,
        );
        Task::open(state)
    }

    /// Starts the task and makes it the current task on this thread.
    #[inline(always)]
    pub fn entered(self) -> EnteredTask {
        self.start().entered()
    }
}

/// Returns a builder for a child of `parent`, used by macros.
#[inline(always)]
pub fn child_task(name: impl Into<Cow<'static, str>>, parent: &Task) -> TaskBuilder {
    TaskBuilder::new_child(name, parent)
}

/// Pre-allocates attribute capacity on `builder`, used by macros.
#[inline(always)]
pub fn reserve_attrs(builder: TaskBuilder, capacity: usize) -> TaskBuilder {
    builder.reserve_attrs(capacity)
}

/// Where a metric, an event or an output goes (only constructed when a subscriber exists).
#[derive(Debug)]
struct Target {
    subscriber: Dispatch,
    task: Option<TaskId>,
    attributes: Attributes,
}

impl Target {
    #[inline(always)]
    fn new(task: &Task) -> Option<Target> {
        if let Some(state) = task.state() {
            let subscriber = subscriber::for_enabled_state(state)?;
            return Some(Target {
                subscriber,
                task: Some(state.id),
                attributes: Attributes::new(),
            });
        }
        if !subscriber::has_active() {
            return None;
        }
        Target::new_loose()
    }

    #[inline(never)]
    fn new_loose() -> Option<Target> {
        let subscriber = subscriber::for_loose_record()?;
        Some(Target {
            subscriber,
            task: None,
            attributes: Attributes::new(),
        })
    }

    #[inline(always)]
    fn new_current() -> Option<Target> {
        if !subscriber::has_active() {
            return None;
        }
        Target::new_current_active()
    }

    #[inline]
    fn new_current_active() -> Option<Target> {
        with_current_state(|state| {
            let subscriber = subscriber::for_record_state(state)?;
            Some(Target {
                subscriber,
                task: state.map(|state| state.id),
                attributes: Attributes::new(),
            })
        })
    }

    #[inline(always)]
    fn attr(&mut self, name: impl Into<Cow<'static, str>>, value: impl ToValue) {
        self.attributes.insert(name, value);
    }
}

#[derive(Debug)]
struct MetricInner {
    target: Target,
    name: Cow<'static, str>,
    unit: Option<Cow<'static, str>>,
    better: Option<Better>,
}

/// Builds a metric, a number measured while a task runs. Returned by [`Task::metric`].
///
/// A metric recorded several times is a series, in the order it was recorded. Attributes
/// say what each value was measured on, like a batch or a file.
///
/// ```
/// # let task = tracking_core::Task::none();
/// task.metric("latency").unit("ms").lower_is_better().record(3.2);
/// task.metric("rows").attr("file", "users.csv").record(52_000);
/// ```
#[must_use = "the metric is not reported until `record` is called"]
#[derive(Debug)]
pub struct MetricBuilder(Option<MetricInner>);

impl MetricBuilder {
    #[inline(always)]
    pub(crate) fn new(task: &Task, name: impl Into<Cow<'static, str>>) -> MetricBuilder {
        MetricBuilder(Target::new(task).map(|target| MetricInner {
            target,
            name: name.into(),
            unit: None,
            better: None,
        }))
    }

    #[inline(always)]
    pub(crate) fn new_current(name: impl Into<Cow<'static, str>>) -> MetricBuilder {
        MetricBuilder(Target::new_current().map(|target| MetricInner {
            target,
            name: name.into(),
            unit: None,
            better: None,
        }))
    }

    /// Sets the unit, such as `"ms"` or `"MB/s"`.
    #[inline(always)]
    pub fn unit(mut self, unit: impl Into<Cow<'static, str>>) -> MetricBuilder {
        if let Some(inner) = &mut self.0 {
            inner.unit = Some(unit.into());
        }
        self
    }

    /// Sets whether higher or lower values are better.
    #[inline(always)]
    pub fn better(mut self, better: Better) -> MetricBuilder {
        if let Some(inner) = &mut self.0 {
            inner.better = Some(better);
        }
        self
    }

    /// Marks higher values as better.
    #[inline(always)]
    pub fn higher_is_better(self) -> MetricBuilder {
        self.better(Better::Higher)
    }

    /// Marks lower values as better.
    #[inline(always)]
    pub fn lower_is_better(self) -> MetricBuilder {
        self.better(Better::Lower)
    }

    /// Adds an attribute. The value is only converted if a subscriber will receive it.
    #[inline(always)]
    pub fn attr(mut self, name: impl Into<Cow<'static, str>>, value: impl ToValue) -> Self {
        if let Some(inner) = &mut self.0 {
            inner.target.attr(name, value);
        }
        self
    }

    /// Reports the metric. The value is a number, which may be NaN or infinite, or a
    /// [`Duration`](std::time::Duration), which is converted to the metric's unit, or is in
    /// seconds without one.
    ///
    /// ```
    /// # let task = tracking_core::Task::none();
    /// use std::time::Duration;
    ///
    /// let took = Duration::from_micros(3200);
    /// task.metric("latency").unit("ms").record(took); // 3.2 ms
    /// task.metric("latency").record(took); // 0.0032 s
    /// ```
    #[inline(always)]
    pub fn record(self, value: impl MetricValue) {
        let Some(inner) = self.0 else {
            return;
        };
        let default_unit = || value.default_unit().map(Cow::Borrowed);
        let unit = inner.unit.or_else(default_unit);
        let value = value.to_f64(unit.as_deref());
        let Target {
            subscriber,
            task,
            attributes,
        } = inner.target;
        subscriber.emit(&Record::Metric(Metric {
            task,
            name: inner.name,
            value,
            unit,
            better: inner.better,
            attributes,
            time: SystemTime::now(),
        }));
    }
}

#[derive(Debug)]
struct EventInner {
    target: Target,
    name: Cow<'static, str>,
}

/// Builds an event. Returned by [`Task::event`].
///
/// ```
/// # let task = tracking_core::Task::none();
/// task.event("retry").attr("attempt", 2).attr("error", "timed out").record();
/// ```
#[must_use = "the event is not reported until `record` is called"]
#[derive(Debug)]
pub struct EventBuilder(Option<EventInner>);

impl EventBuilder {
    #[inline(always)]
    pub(crate) fn new(task: &Task, name: impl Into<Cow<'static, str>>) -> EventBuilder {
        EventBuilder(Target::new(task).map(|target| EventInner {
            target,
            name: name.into(),
        }))
    }

    #[inline(always)]
    pub(crate) fn new_current(name: impl Into<Cow<'static, str>>) -> EventBuilder {
        EventBuilder(Target::new_current().map(|target| EventInner {
            target,
            name: name.into(),
        }))
    }

    /// Adds an attribute. The value is only converted if a subscriber will receive it.
    #[inline(always)]
    pub fn attr(mut self, name: impl Into<Cow<'static, str>>, value: impl ToValue) -> Self {
        if let Some(inner) = &mut self.0 {
            inner.target.attr(name, value);
        }
        self
    }

    /// Reports the event.
    #[inline(always)]
    pub fn record(self) {
        let Some(inner) = self.0 else {
            return;
        };
        let Target {
            subscriber,
            task,
            attributes,
        } = inner.target;
        subscriber.emit(&Record::Event(Event {
            task,
            name: inner.name,
            attributes,
            time: SystemTime::now(),
        }));
    }
}

#[derive(Debug)]
struct OutputInner {
    target: Target,
    name: Cow<'static, str>,
    value: Value,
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
pub struct OutputBuilder(Option<OutputInner>);

impl OutputBuilder {
    #[inline(always)]
    pub(crate) fn new(
        task: &Task,
        name: impl Into<Cow<'static, str>>,
        value: impl ToValue,
    ) -> OutputBuilder {
        OutputBuilder(Target::new(task).map(|target| OutputInner {
            target,
            name: name.into(),
            value: value.into_value(),
        }))
    }

    #[inline(always)]
    pub(crate) fn new_current(
        name: impl Into<Cow<'static, str>>,
        value: impl ToValue,
    ) -> OutputBuilder {
        OutputBuilder(Target::new_current().map(|target| OutputInner {
            target,
            name: name.into(),
            value: value.into_value(),
        }))
    }

    /// Adds an attribute. The value is only converted if a subscriber will receive it.
    #[inline(always)]
    pub fn attr(mut self, name: impl Into<Cow<'static, str>>, value: impl ToValue) -> Self {
        if let Some(inner) = &mut self.0 {
            inner.target.attr(name, value);
        }
        self
    }

    /// Reports the output.
    #[inline(always)]
    pub fn record(self) {
        let Some(inner) = self.0 else {
            return;
        };
        let Target {
            subscriber,
            task,
            attributes,
        } = inner.target;
        subscriber.emit(&Record::Output(Output {
            task,
            name: inner.name,
            value: inner.value,
            attributes,
            time: SystemTime::now(),
        }));
    }
}
