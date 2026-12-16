use crate::builder::{EventBuilder, MetricBuilder, OutputBuilder};
use crate::process::{Origin, PARENT_ENV};
use crate::record::{Outcome, Record, TaskEnd, TaskUpdate, TaskView};
use crate::subscriber::Dispatch;
use crate::{Attributes, ToValue};
use std::borrow::Cow;
use std::cell::RefCell;
use std::fmt;
use std::marker::PhantomData;
use std::num::NonZeroU64;
use std::ops::Deref;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Instant, SystemTime};

/// Identifies a task within its process.
///
/// Ids are not reused. To refer to a task from another process, use
/// [`Origin::global_id`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TaskId(NonZeroU64);

impl TaskId {
    fn next() -> TaskId {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        TaskId(NonZeroU64::new(id).expect("task id overflowed"))
    }

    /// Returns the id as a number.
    pub fn into_u64(self) -> u64 {
        self.0.get()
    }
}

impl fmt::Display for TaskId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// How far a task has come.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Progress {
    /// Steps done.
    pub done: u64,
    /// Total number of steps, if known.
    pub total: Option<u64>,
}

impl Progress {
    /// Returns the fraction done, between 0 and 1, if the total is known.
    pub fn fraction(&self) -> Option<f64> {
        let total = self.total?;
        if total == 0 {
            return Some(1.0);
        }
        Some(self.done.min(total) as f64 / total as f64)
    }
}

/// A task's data, shared by its handles and by the views subscribers keep.
pub(crate) struct State {
    pub(crate) id: TaskId,
    pub(crate) parent: Option<TaskId>,
    pub(crate) name: Cow<'static, str>,
    pub(crate) unit: Option<Cow<'static, str>>,
    pub(crate) started_at: SystemTime,
    pub(crate) started: Instant,
    attributes: Mutex<Attributes>,
    done: AtomicU64,
    /// Set rarely, so a lock keeps the total and whether it is known consistent.
    total: Mutex<Option<u64>>,
    finished: AtomicBool,
    ending: Mutex<Option<Ending>>,
    message: Mutex<Option<String>>,
}

/// How a task was told to end, before its last handle was dropped.
enum Ending {
    Cancelled,
    Failed(String),
    /// A panic unwound through a scope where the task was current.
    Panicked,
}

impl Ending {
    /// A task ends in the most severe way it was told to.
    fn severity(&self) -> u8 {
        match self {
            Ending::Cancelled => 1,
            Ending::Failed(_) => 2,
            Ending::Panicked => 3,
        }
    }
}

impl State {
    pub(crate) fn new(
        parent: Option<TaskId>,
        name: Cow<'static, str>,
        attributes: Attributes,
        total: Option<u64>,
        unit: Option<Cow<'static, str>>,
    ) -> State {
        State {
            id: TaskId::next(),
            parent,
            name,
            unit,
            started_at: SystemTime::now(),
            started: Instant::now(),
            attributes: Mutex::new(attributes),
            done: AtomicU64::new(0),
            total: Mutex::new(total),
            finished: AtomicBool::new(false),
            ending: Mutex::new(None),
            message: Mutex::new(None),
        }
    }

    pub(crate) fn progress(&self) -> Progress {
        Progress {
            done: self.done.load(Ordering::Relaxed),
            total: *lock(&self.total),
        }
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }

    pub(crate) fn message(&self) -> Option<String> {
        lock(&self.message).clone()
    }

    pub(crate) fn attributes(&self) -> Attributes {
        lock(&self.attributes).clone()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Shared by all clones of a `Task`. Dropping it ends the task.
struct Inner {
    state: Arc<State>,
    subscriber: Dispatch,
}

impl Drop for Inner {
    fn drop(&mut self) {
        let ending = lock(&self.state.ending).take();
        let outcome = match ending {
            Some(Ending::Failed(reason)) => Outcome::Failed { reason },
            Some(Ending::Cancelled) => Outcome::Cancelled,
            Some(Ending::Panicked) => Outcome::Panicked,
            None if thread::panicking() => Outcome::Panicked,
            None => Outcome::Succeeded,
        };
        self.state.finished.store(true, Ordering::Release);
        self.subscriber.emit(&Record::TaskEnd(TaskEnd {
            task: self.state.id,
            outcome,
            time: SystemTime::now(),
            duration: self.state.started.elapsed(),
        }));
    }
}

thread_local! {
    /// Tasks entered on this thread. The last one is current.
    static ENTERED: RefCell<Vec<Task>> = const { RefCell::new(Vec::new()) };
}

/// Adds `delta` to the steps of the current task, without cloning its handle.
pub fn inc_current(delta: u64) {
    let _ = ENTERED.try_with(|entered| {
        if let Some(task) = entered.borrow().last() {
            task.inc(delta);
        }
    });
}

/// A handle to a task.
///
/// Tasks are started with a [`TaskBuilder`](crate::TaskBuilder). Cloning a `Task` is cheap,
/// and clones can be sent to other threads. The task ends when its last clone is dropped.
///
/// If no subscriber was installed when the task started, the task is disabled and its
/// methods do nothing.
#[derive(Clone, Default)]
pub struct Task {
    inner: Option<Arc<Inner>>,
}

impl Task {
    pub(crate) fn open(state: State, subscriber: Dispatch) -> Task {
        let state = Arc::new(state);
        subscriber.emit(&Record::TaskStart(TaskView::new(Arc::clone(&state))));
        Task {
            inner: Some(Arc::new(Inner { state, subscriber })),
        }
    }

    /// Returns a disabled task.
    pub fn none() -> Task {
        Task::default()
    }

    /// Returns the current task on this thread, or a disabled task if there is none.
    pub fn current() -> Task {
        let current = ENTERED.try_with(|entered| entered.borrow().last().cloned());
        current.ok().flatten().unwrap_or_default()
    }

    /// Returns `true` if the task is disabled.
    pub fn is_disabled(&self) -> bool {
        self.inner.is_none()
    }

    /// Returns the task's id, or `None` if it is disabled.
    pub fn id(&self) -> Option<TaskId> {
        self.inner.as_ref().map(|inner| inner.state.id)
    }

    /// Makes this the current task on this thread until the guard is dropped.
    pub fn enter(&self) -> Entered<'_> {
        push(self);
        Entered {
            task: self,
            _not_send: PhantomData,
        }
    }

    /// Like [`enter`](Task::enter), but takes ownership of the task.
    pub fn entered(self) -> EnteredTask {
        push(&self);
        EnteredTask {
            task: self,
            _not_send: PhantomData,
        }
    }

    /// Calls `f` with this as the current task.
    pub fn in_scope<T>(&self, f: impl FnOnce() -> T) -> T {
        let _entered = self.enter();
        f()
    }

    /// Adds `delta` to the number of steps done. It is a single atomic add.
    pub fn inc(&self, delta: u64) {
        if let Some(inner) = &self.inner {
            inner.state.done.fetch_add(delta, Ordering::Relaxed);
        }
    }

    /// Sets the number of steps done.
    pub fn set_done(&self, done: u64) {
        if let Some(inner) = &self.inner {
            inner.state.done.store(done, Ordering::Relaxed);
        }
    }

    /// Sets the total number of steps, or `None` if it isn't known.
    pub fn set_total(&self, total: Option<u64>) {
        if let Some(inner) = &self.inner {
            *lock(&inner.state.total) = total;
        }
    }

    /// Returns the task's progress.
    pub fn progress(&self) -> Progress {
        match &self.inner {
            Some(inner) => inner.state.progress(),
            None => Progress::default(),
        }
    }

    /// Sets a short line on what the task is doing now, like `"compiling burn-cuda"`.
    /// Subscribers read it when they show progress. An empty message clears it.
    ///
    /// It takes a lock and allocates, so call it when the step changes rather than for
    /// every item of a hot loop.
    pub fn set_message(&self, message: impl Into<String>) {
        if let Some(inner) = &self.inner {
            let message: String = message.into();
            *lock(&inner.state.message) = (!message.is_empty()).then_some(message);
        }
    }

    /// Sets an attribute of the task, replacing one with the same name.
    ///
    /// Use it for what describes the task but is only known while it runs, like the machine
    /// it was scheduled on. What the task produced is an [`output`](Task::output) instead.
    /// Subscribers receive a [`Record::TaskUpdate`].
    pub fn set_attr(&self, name: impl Into<Cow<'static, str>>, value: impl ToValue) {
        let Some(inner) = &self.inner else {
            return;
        };
        let (name, value) = (name.into(), value.to_value());
        lock(&inner.state.attributes).set(name.clone(), value.clone());
        let mut attributes = Attributes::new();
        attributes.set(name, value);
        inner.subscriber.emit(&Record::TaskUpdate(TaskUpdate {
            task: inner.state.id,
            attributes,
            time: SystemTime::now(),
        }));
    }

    /// Returns a builder for a metric of this task.
    ///
    /// ```
    /// # let task = tracking_core::Task::none();
    /// task.metric("latency").unit("ms").lower_is_better().record(3.2);
    /// task.metric("rows").attr("file", "users.csv").record(1200.0);
    /// ```
    pub fn metric(&self, name: impl Into<Cow<'static, str>>) -> MetricBuilder {
        MetricBuilder::new(self, name.into())
    }

    /// Returns a builder for an event of this task.
    ///
    /// ```
    /// # let task = tracking_core::Task::none();
    /// task.event("retry").attr("attempt", 2).record();
    /// ```
    pub fn event(&self, name: impl Into<Cow<'static, str>>) -> EventBuilder {
        EventBuilder::new(self, name.into())
    }

    /// Returns a builder for something this task produced. The value is only converted if
    /// a subscriber will receive it.
    ///
    /// ```
    /// # let task = tracking_core::Task::none();
    /// task.output("image", "registry.example.com/app:1.4").record();
    /// ```
    pub fn output(&self, name: impl Into<Cow<'static, str>>, value: impl ToValue) -> OutputBuilder {
        OutputBuilder::new(self, name.into(), value)
    }

    /// Marks the task as failed. It still ends when the last handle is dropped.
    ///
    /// The first reason is kept if `fail` is called again. A failure replaces a
    /// cancellation, but not a panic.
    pub fn fail(&self, reason: impl Into<String>) {
        self.set_ending(Ending::Failed(reason.into()));
    }

    /// Marks the task as cancelled: it stopped before it finished, without failing. It
    /// still ends when the last handle is dropped.
    ///
    /// It doesn't replace a failure or a panic.
    pub fn cancel(&self) {
        self.set_ending(Ending::Cancelled);
    }

    fn set_ending(&self, ending: Ending) {
        if let Some(inner) = &self.inner {
            let mut slot = lock(&inner.state.ending);
            let current = slot.as_ref().map_or(0, Ending::severity);
            if ending.severity() > current {
                *slot = Some(ending);
            }
        }
    }

    /// Sets [`PARENT_ENV`] on `command`, so that the tasks of the child process appear
    /// under this task in a report.
    ///
    /// If this task is disabled, the parent this process was started with is passed on.
    pub fn propagate(&self, command: &mut Command) {
        if let Some(parent) = self.parent_env() {
            command.env(PARENT_ENV, parent);
        }
    }

    /// Returns the value to set [`PARENT_ENV`] to in a child process, for a command
    /// [`propagate`](Task::propagate) doesn't take, like an async runtime's.
    ///
    /// If this task is disabled, it is the parent this process was started with, if any.
    ///
    /// ```
    /// # let task = tracking_core::Task::none();
    /// use tracking_core::process::PARENT_ENV;
    ///
    /// let mut env = Vec::new();
    /// if let Some(parent) = task.parent_env() {
    ///     env.push((PARENT_ENV, parent));
    /// }
    /// ```
    pub fn parent_env(&self) -> Option<String> {
        let origin = Origin::current();
        match self.id() {
            Some(id) => Some(origin.global_id(id)),
            None => origin.parent().map(str::to_owned),
        }
    }

    pub(crate) fn dispatch(&self) -> Option<Dispatch> {
        self.inner.as_ref().map(|inner| inner.subscriber.clone())
    }
}

impl fmt::Debug for Task {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.inner {
            Some(inner) => f
                .debug_struct("Task")
                .field("id", &inner.state.id)
                .field("name", &inner.state.name)
                .finish_non_exhaustive(),
            None => f.write_str("Task(disabled)"),
        }
    }
}

fn push(task: &Task) {
    if !task.is_disabled() {
        let _ = ENTERED.try_with(|entered| entered.borrow_mut().push(task.clone()));
    }
}

/// Removes the last entry for `task`, so guards can be dropped in any order.
///
/// A task left while the thread panics is marked as panicked, so it ends that way even if
/// its last handle is dropped later, as when a runtime catches the panic of a future.
fn leave(task: &Task) {
    if thread::panicking() {
        task.set_ending(Ending::Panicked);
    }
    let Some(id) = task.id() else {
        return;
    };
    let removed = ENTERED.try_with(|entered| {
        let mut entered = entered.borrow_mut();
        let index = entered.iter().rposition(|task| task.id() == Some(id))?;
        Some(entered.remove(index))
    });
    // Drop it after the borrow ends: if it was the last handle, the subscriber is called.
    drop(removed);
}

/// Guard returned by [`Task::enter`].
#[must_use = "the task stops being current when the guard is dropped"]
#[derive(Debug)]
pub struct Entered<'a> {
    task: &'a Task,
    _not_send: PhantomData<*mut ()>,
}

impl Drop for Entered<'_> {
    fn drop(&mut self) {
        leave(self.task);
    }
}

/// A task that is current on this thread until dropped.
///
/// Returned by [`Task::entered`] and [`TaskBuilder::entered`](crate::TaskBuilder::entered).
/// It derefs to [`Task`]. It can't be sent to another thread, but the task can be cloned.
///
/// `let _ = task.entered()` ends the task at once. Bind it to a name, like `_task`.
#[must_use = "the task ends when it is dropped"]
#[derive(Debug)]
pub struct EnteredTask {
    task: Task,
    _not_send: PhantomData<*mut ()>,
}

impl EnteredTask {
    /// Stops the task from being current and returns it.
    pub fn exit(self) -> Task {
        self.task.clone()
    }
}

impl Deref for EnteredTask {
    type Target = Task;

    fn deref(&self) -> &Task {
        &self.task
    }
}

impl Drop for EnteredTask {
    fn drop(&mut self) {
        leave(&self.task);
    }
}
