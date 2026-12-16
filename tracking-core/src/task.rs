use crate::event::{Event, Outcome, TaskEnd, TaskKind, TaskView};
use crate::process::{Origin, PARENT_ENV};
use crate::subscriber::Dispatch;
use crate::{Field, MetricBuilder, PointBuilder};
use std::borrow::Cow;
use std::cell::RefCell;
use std::fmt;
use std::marker::PhantomData;
use std::num::NonZeroU64;
use std::ops::Deref;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::SystemTime;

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

/// Stored in `State::total` when the total is unknown.
const NO_TOTAL: u64 = u64::MAX;

/// A task's data, shared by its handles and by the views subscribers keep.
pub(crate) struct State {
    pub(crate) id: TaskId,
    pub(crate) parent: Option<TaskId>,
    pub(crate) name: Cow<'static, str>,
    pub(crate) kind: TaskKind,
    pub(crate) fields: Vec<Field>,
    pub(crate) unit: Option<Cow<'static, str>>,
    pub(crate) started_at: SystemTime,
    done: AtomicU64,
    total: AtomicU64,
    finished: AtomicBool,
    ending: Mutex<Option<Ending>>,
    message: Mutex<Option<Arc<str>>>,
}

/// How a task was told to end, before its last handle was dropped.
enum Ending {
    Failed(String),
    Cancelled,
    /// A panic unwound through a scope where the task was current. Nothing replaces it.
    Panicked,
}

impl State {
    pub(crate) fn new(
        parent: Option<TaskId>,
        name: Cow<'static, str>,
        kind: TaskKind,
        fields: Vec<Field>,
        total: Option<u64>,
        unit: Option<Cow<'static, str>>,
    ) -> State {
        State {
            id: TaskId::next(),
            parent,
            name,
            kind,
            fields,
            unit,
            started_at: SystemTime::now(),
            done: AtomicU64::new(0),
            total: AtomicU64::new(total.unwrap_or(NO_TOTAL)),
            finished: AtomicBool::new(false),
            ending: Mutex::new(None),
            message: Mutex::new(None),
        }
    }

    pub(crate) fn progress(&self) -> Progress {
        let total = self.total.load(Ordering::Relaxed);
        Progress {
            done: self.done.load(Ordering::Relaxed),
            total: (total != NO_TOTAL).then_some(total),
        }
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }

    pub(crate) fn message(&self) -> Option<Arc<str>> {
        let message = self.message.lock().unwrap_or_else(PoisonError::into_inner);
        message.clone()
    }
}

/// Shared by all clones of a `Task`. Dropping it ends the task.
struct Inner {
    state: Arc<State>,
    subscriber: Dispatch,
}

impl Drop for Inner {
    fn drop(&mut self) {
        let ending = self
            .state
            .ending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let outcome = match ending {
            Some(Ending::Failed(reason)) => Outcome::Failed { reason },
            Some(Ending::Cancelled) => Outcome::Cancelled,
            Some(Ending::Panicked) => Outcome::Panicked,
            None if thread::panicking() => Outcome::Panicked,
            None => Outcome::Succeeded,
        };
        self.state.finished.store(true, Ordering::Release);
        self.subscriber.on_event(&Event::End(TaskEnd {
            task: self.state.id,
            outcome,
            time: SystemTime::now(),
        }));
    }
}

thread_local! {
    /// Tasks entered on this thread. The last one is current.
    static ENTERED: RefCell<Vec<Task>> = const { RefCell::new(Vec::new()) };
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
        subscriber.on_event(&Event::Start(TaskView::new(Arc::clone(&state))));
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
    pub fn is_none(&self) -> bool {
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

    /// Adds `delta` to the number of steps done.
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

    /// Sets the total number of steps.
    pub fn set_total(&self, total: u64) {
        if let Some(inner) = &self.inner {
            inner.state.total.store(total, Ordering::Relaxed);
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
            let message = (!message.is_empty()).then(|| Arc::from(message));
            let mut slot = inner
                .state
                .message
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            *slot = message;
        }
    }

    /// Returns a builder for a metric of this task.
    pub fn metric(&self, name: impl Into<Cow<'static, str>>) -> MetricBuilder {
        MetricBuilder::new(self.clone(), name.into())
    }

    /// Returns a builder for a point of one of this task's series.
    pub fn point(&self, series: impl Into<Cow<'static, str>>) -> PointBuilder {
        PointBuilder::new(self.clone(), series.into())
    }

    /// Reports a file produced by this task.
    pub fn artifact(&self, path: impl Into<PathBuf>) {
        crate::record::artifact(self, path.into());
    }

    /// Marks the task as failed. It still ends when the last handle is dropped.
    ///
    /// This replaces an earlier call to `fail` or [`cancel`](Task::cancel), but not a panic.
    pub fn fail(&self, reason: impl Into<String>) {
        self.set_ending(Ending::Failed(reason.into()));
    }

    /// Marks the task as cancelled: it stopped before it finished, without failing. It
    /// still ends when the last handle is dropped.
    ///
    /// This replaces an earlier call to [`fail`](Task::fail) or `cancel`, but not a panic.
    pub fn cancel(&self) {
        self.set_ending(Ending::Cancelled);
    }

    fn set_ending(&self, ending: Ending) {
        if let Some(inner) = &self.inner {
            let mut slot = inner
                .state
                .ending
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !matches!(*slot, Some(Ending::Panicked)) {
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
        self.inner
            .as_ref()
            .map(|inner| Arc::clone(&inner.subscriber))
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
            None => f.write_str("Task(none)"),
        }
    }
}

fn push(task: &Task) {
    if !task.is_none() {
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
