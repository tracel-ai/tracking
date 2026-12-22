use crate::builder::{EventBuilder, MetricBuilder, OutputBuilder};
use crate::process::{Origin, PARENT_ENV};
use crate::record::{Outcome, Record, TaskEnd, TaskUpdate, TaskView};
use crate::subscriber::{self, Dispatch, ScopedTask, WeakDispatch};
use crate::{Attributes, ToValue};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::marker::PhantomData;
use std::mem;
use std::num::NonZeroU64;
use std::ops::Deref;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Instant, SystemTime};

/// Number of task ids a thread takes from `NEXT_ID` at once.
const ID_BLOCK: u64 = 256;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// Per-thread range `[next, end)` of pre-allocated task ids.
    static LOCAL_ID: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
    /// Tasks entered on this thread. The last one that hasn't ended is current.
    ///
    /// Entering a task doesn't count a handle: the guard that entered it holds one. A task
    /// whose guard was forgotten can end while it is here.
    static ENTERED: RefCell<Vec<Arc<State>>> = const { RefCell::new(Vec::new()) };
}

/// Identifies a task within its process.
///
/// Ids are not reused. Each thread takes its ids from a block of its own, so ids follow the
/// order tasks started in on one thread, but not across threads. To refer to a task from
/// another process, use [`Origin::global_id`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TaskId(NonZeroU64);

impl TaskId {
    #[inline]
    fn next() -> TaskId {
        let id = LOCAL_ID
            .try_with(|range| {
                let (next, end) = range.get();
                if next < end {
                    range.set((next + 1, end));
                    next
                } else {
                    let start = NEXT_ID.fetch_add(ID_BLOCK, Ordering::Relaxed);
                    range.set((start + 1, start.saturating_add(ID_BLOCK)));
                    start
                }
            })
            .unwrap_or_else(|_| NEXT_ID.fetch_add(1, Ordering::Relaxed));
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

const ENDING_NONE: u8 = 0;
const ENDING_CANCELLED: u8 = 1;
const ENDING_FAILED: u8 = 2;
const ENDING_PANICKED: u8 = 3;

/// The fields of a task that change rarely, under one mutex. Readers clone the `Arc`s and
/// read them after the lock is released.
struct Rare {
    attributes: Arc<Attributes>,
    fail_reason: Option<String>,
    message: Option<Arc<str>>,
    /// Taken when the task ends, or when its subscriber panicked on its start.
    scoped: Option<ScopedTask>,
}

/// A task's data, shared by its `Task` handles and by the `TaskView`s subscribers keep.
///
/// It counts the `Task` handles itself, so the task ends when the last one is dropped, even
/// while subscribers still hold views.
pub(crate) struct State {
    pub(crate) id: TaskId,
    pub(crate) parent: Option<TaskId>,
    pub(crate) name: Cow<'static, str>,
    pub(crate) unit: Option<Cow<'static, str>>,
    pub(crate) started_at: SystemTime,
    pub(crate) started: Instant,
    subscriber: WeakDispatch,
    handles: AtomicUsize,
    done: AtomicU64,
    total: AtomicU64,
    has_total: AtomicBool,
    finished: AtomicBool,
    ending_kind: AtomicU8,
    rare: Mutex<Rare>,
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
            Ending::Cancelled => ENDING_CANCELLED,
            Ending::Failed(_) => ENDING_FAILED,
            Ending::Panicked => ENDING_PANICKED,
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
        subscriber: Dispatch,
    ) -> State {
        let (total_val, has_total) = match total {
            Some(total) => (total, true),
            None => (0, false),
        };
        State {
            id: TaskId::next(),
            parent,
            name,
            unit,
            started_at: SystemTime::now(),
            started: Instant::now(),
            subscriber: subscriber.downgrade(),
            handles: AtomicUsize::new(1),
            done: AtomicU64::new(0),
            total: AtomicU64::new(total_val),
            has_total: AtomicBool::new(has_total),
            finished: AtomicBool::new(false),
            ending_kind: AtomicU8::new(ENDING_NONE),
            rare: Mutex::new(Rare {
                attributes: Arc::new(attributes),
                fail_reason: None,
                message: None,
                scoped: ScopedTask::new(&subscriber),
            }),
        }
    }

    #[inline]
    pub(crate) fn progress(&self) -> Progress {
        let done = self.done.load(Ordering::Relaxed);
        let total = if self.has_total.load(Ordering::Acquire) {
            Some(self.total.load(Ordering::Relaxed))
        } else {
            None
        };
        Progress { done, total }
    }

    #[inline]
    pub(crate) fn set_total(&self, total: Option<u64>) {
        match total {
            Some(value) => {
                self.total.store(value, Ordering::Relaxed);
                self.has_total.store(true, Ordering::Release);
            }
            None => {
                self.has_total.store(false, Ordering::Release);
            }
        }
    }

    #[inline]
    pub(crate) fn is_finished(&self) -> bool {
        self.finished.load(Ordering::Acquire)
    }

    pub(crate) fn message(&self) -> Option<Arc<str>> {
        lock(&self.rare).message.clone()
    }

    pub(crate) fn attributes(&self) -> Arc<Attributes> {
        Arc::clone(&lock(&self.rare).attributes)
    }

    fn set_message(&self, message: &str) {
        let message = (!message.is_empty()).then(|| Arc::from(message));
        let _previous = mem::replace(&mut lock(&self.rare).message, message);
    }

    /// Counts one handle less. Returns `true` if it was the last one.
    #[inline]
    fn release(&self) -> bool {
        self.handles.fetch_sub(1, Ordering::AcqRel) == 1
    }

    /// Returns `false` if the last handle was dropped, so the task can't get a new one.
    fn acquire(&self) -> bool {
        let mut handles = self.handles.load(Ordering::Relaxed);
        while handles > 0 {
            let exchanged = self.handles.compare_exchange_weak(
                handles,
                handles + 1,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
            match exchanged {
                Ok(_) => return true,
                Err(actual) => handles = actual,
            }
        }
        false
    }

    fn set_ending(&self, ending: Ending) {
        let severity = ending.severity();
        let mut rare = lock(&self.rare);
        let current = self.ending_kind.load(Ordering::Relaxed);
        if severity > current {
            match ending {
                Ending::Failed(reason) => rare.fail_reason = Some(reason),
                Ending::Cancelled | Ending::Panicked => rare.fail_reason = None,
            }
            self.ending_kind.store(severity, Ordering::Release);
        }
    }

    /// Reports the end of the task, the first time it is called.
    fn finish(&self) {
        if self.finished.swap(true, Ordering::AcqRel) {
            return;
        }
        let _release = ReleaseScoped(self);
        let outcome = match self.ending_kind.load(Ordering::Acquire) {
            ENDING_NONE if thread::panicking() => Outcome::Panicked,
            ENDING_NONE => Outcome::Succeeded,
            ENDING_CANCELLED => Outcome::Cancelled,
            ENDING_FAILED => {
                let reason = lock(&self.rare).fail_reason.take().unwrap_or_default();
                Outcome::Failed { reason }
            }
            _ => Outcome::Panicked,
        };
        self.emit(&Record::TaskEnd(TaskEnd {
            task: self.id,
            outcome,
            time: SystemTime::now(),
            duration: self.started.elapsed(),
        }));
    }

    #[inline]
    fn emit(&self, record: &Record) {
        if let Some(dispatch) = self.subscriber.upgrade() {
            dispatch.emit(record);
        }
    }
}

/// Releases the scoped subscriber of a task when dropped, even if the subscriber panics
/// while it is told the task started or ended.
struct ReleaseScoped<'a>(&'a State);

impl Drop for ReleaseScoped<'_> {
    #[inline]
    fn drop(&mut self) {
        if self.0.subscriber.is_scoped() {
            let scoped = lock(&self.0.rare).scoped.take();
            drop(scoped);
        }
    }
}

#[inline]
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Calls `f` with a reference to the current task's state on this thread, without cloning.
#[inline]
pub(crate) fn with_current_state<R>(f: impl FnOnce(Option<&State>) -> R) -> R {
    if !subscriber::has_active() {
        return f(None);
    }
    let mut f = Some(f);
    let result = ENTERED.try_with(|entered| {
        let entered = entered.borrow();
        let call = f.take().expect("called once");
        call(current(&entered).map(Arc::as_ref))
    });
    match (result, f) {
        (Ok(result), _) => result,
        (Err(_), Some(call)) => call(None),
        (Err(_), None) => unreachable!("try_with fails before calling its closure"),
    }
}

/// The last entered task that hasn't ended. A task ends while entered when the guard that
/// entered it was forgotten.
#[inline]
fn current(entered: &[Arc<State>]) -> Option<&Arc<State>> {
    entered.iter().rev().find(|state| !state.is_finished())
}

/// Adds `delta` to the steps of the current task, without cloning its handle.
#[inline]
pub fn inc_current(delta: u64) {
    if !subscriber::has_active() {
        return;
    }
    let _ = ENTERED.try_with(|entered| {
        if let Some(state) = current(&entered.borrow()) {
            state.done.fetch_add(delta, Ordering::Relaxed);
        }
    });
}

/// Sets the message of the current task, without cloning its handle.
pub fn set_message_current(message: impl AsRef<str>) {
    if !subscriber::has_active() {
        return;
    }
    let _ = ENTERED.try_with(|entered| {
        if let Some(state) = current(&entered.borrow()) {
            state.set_message(message.as_ref());
        }
    });
}

/// Returns a metric builder for the current task, without cloning its handle.
#[inline]
pub fn metric_current(name: impl Into<Cow<'static, str>>) -> MetricBuilder {
    MetricBuilder::new_current(name)
}

/// Returns an event builder for the current task, without cloning its handle.
#[inline]
pub fn event_current(name: impl Into<Cow<'static, str>>) -> EventBuilder {
    EventBuilder::new_current(name)
}

/// Returns an output builder for the current task, without cloning its handle.
#[inline]
pub fn output_current(name: impl Into<Cow<'static, str>>, value: impl ToValue) -> OutputBuilder {
    OutputBuilder::new_current(name, value)
}

/// Drops the handle of work that stopped before it finished. If it is the last one, the task
/// ends as cancelled, unless it failed or panicked. Other handles are left to end the task
/// their own way.
pub fn drop_unfinished(mut task: Task) {
    if let Some(state) = task.state.take() {
        if state.release() {
            state.set_ending(Ending::Cancelled);
            state.finish();
        }
    }
}

/// A handle to a task.
///
/// Tasks are started with a [`TaskBuilder`](crate::TaskBuilder). Cloning a `Task` is cheap,
/// and clones can be sent to other threads. The task ends when its last clone is dropped.
///
/// If no subscriber was installed when the task started, the task is disabled and its
/// methods do nothing.
#[derive(Default)]
pub struct Task {
    state: Option<Arc<State>>,
}

impl Clone for Task {
    #[inline]
    fn clone(&self) -> Task {
        match &self.state {
            Some(state) => {
                state.handles.fetch_add(1, Ordering::Relaxed);
                Task {
                    state: Some(Arc::clone(state)),
                }
            }
            None => Task { state: None },
        }
    }
}

impl Drop for Task {
    #[inline]
    fn drop(&mut self) {
        if let Some(state) = &self.state {
            if state.release() {
                state.finish();
            }
        }
    }
}

impl Task {
    /// Reports the start of the task. If the subscriber panics, the panic reaches the caller
    /// and the task never started, so its end isn't reported.
    pub(crate) fn open(state: State) -> Task {
        let state = Arc::new(state);
        let release_if_unwinding = ReleaseScoped(&state);
        state.emit(&Record::TaskStart(TaskView::new(Arc::clone(&state))));
        // The task now keeps its subscriber until it ends.
        mem::forget(release_if_unwinding);
        Task { state: Some(state) }
    }

    /// Returns a disabled task.
    #[inline]
    pub fn none() -> Task {
        Task { state: None }
    }

    /// Returns the current task on this thread, or a disabled task if there is none.
    #[inline]
    pub fn current() -> Task {
        if !subscriber::has_active() {
            return Task::none();
        }
        let current = ENTERED.try_with(|entered| {
            let entered = entered.borrow();
            let state = current(&entered).filter(|state| state.acquire())?;
            Some(Task {
                state: Some(Arc::clone(state)),
            })
        });
        current.ok().flatten().unwrap_or_default()
    }

    /// Returns `true` if the task is disabled.
    #[inline]
    pub fn is_disabled(&self) -> bool {
        self.state.is_none()
    }

    /// Returns the task's id, or `None` if it is disabled.
    #[inline]
    pub fn id(&self) -> Option<TaskId> {
        self.state.as_ref().map(|state| state.id)
    }

    /// Makes this the current task on this thread until the guard is dropped.
    #[inline]
    pub fn enter(&self) -> Entered<'_> {
        push(self);
        Entered {
            task: self,
            _not_send: PhantomData,
        }
    }

    /// Like [`enter`](Task::enter), but takes ownership of the task.
    #[inline]
    pub fn entered(self) -> EnteredTask {
        push(&self);
        EnteredTask {
            task: self,
            _not_send: PhantomData,
        }
    }

    /// Calls `f` with this as the current task.
    #[inline]
    pub fn in_scope<T>(&self, f: impl FnOnce() -> T) -> T {
        let _entered = self.enter();
        f()
    }

    /// Adds `delta` to the number of steps done. It is a single atomic add.
    #[inline]
    pub fn inc(&self, delta: u64) {
        if let Some(state) = &self.state {
            state.done.fetch_add(delta, Ordering::Relaxed);
        }
    }

    /// Sets the number of steps done.
    #[inline]
    pub fn set_done(&self, done: u64) {
        if let Some(state) = &self.state {
            state.done.store(done, Ordering::Relaxed);
        }
    }

    /// Sets the total number of steps, or `None` if it isn't known.
    #[inline]
    pub fn set_total(&self, total: Option<u64>) {
        if let Some(state) = &self.state {
            state.set_total(total);
        }
    }

    /// Returns the task's progress.
    #[inline]
    pub fn progress(&self) -> Progress {
        match &self.state {
            Some(state) => state.progress(),
            None => Progress::default(),
        }
    }

    /// Sets a short line on what the task is doing now, like `"compiling 12 of 40 crates"`.
    /// Subscribers read it when they show progress. An empty message clears it.
    ///
    /// It takes a lock and allocates, so call it when the step changes rather than for
    /// every item of a hot loop.
    pub fn set_message(&self, message: impl AsRef<str>) {
        if let Some(state) = &self.state {
            state.set_message(message.as_ref());
        }
    }

    /// Sets an attribute of the task, replacing one with the same name.
    ///
    /// Use it for what describes the task but is only known while it runs, like the machine
    /// it was scheduled on. What the task produced is an [`output`](Task::output) instead.
    /// Subscribers receive a [`Record::TaskUpdate`].
    pub fn set_attr(&self, name: impl Into<Cow<'static, str>>, value: impl ToValue) {
        let Some(state) = &self.state else {
            return;
        };
        let (name, value) = (name.into(), value.into_value());
        Arc::make_mut(&mut lock(&state.rare).attributes).set(name.clone(), value.clone());
        let attributes = Attributes::from_one(name, value);
        state.emit(&Record::TaskUpdate(TaskUpdate {
            task: state.id,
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
    #[inline]
    pub fn metric(&self, name: impl Into<Cow<'static, str>>) -> MetricBuilder {
        MetricBuilder::new(self, name)
    }

    /// Returns a builder for an event of this task.
    ///
    /// ```
    /// # let task = tracking_core::Task::none();
    /// task.event("retry").attr("attempt", 2).record();
    /// ```
    #[inline]
    pub fn event(&self, name: impl Into<Cow<'static, str>>) -> EventBuilder {
        EventBuilder::new(self, name)
    }

    /// Returns a builder for something this task produced. The value is only converted if
    /// a subscriber will receive it.
    ///
    /// ```
    /// # let task = tracking_core::Task::none();
    /// task.output("image", "registry.example.com/app:1.4").record();
    /// ```
    #[inline]
    pub fn output(&self, name: impl Into<Cow<'static, str>>, value: impl ToValue) -> OutputBuilder {
        OutputBuilder::new(self, name, value)
    }

    /// Marks the task as failed. It still ends when the last handle is dropped.
    ///
    /// The first reason is kept if `fail` is called again. A failure replaces a
    /// cancellation, but not a panic.
    pub fn fail(&self, reason: impl Into<String>) {
        if let Some(state) = &self.state {
            if state.ending_kind.load(Ordering::Acquire) >= ENDING_FAILED {
                return;
            }
            state.set_ending(Ending::Failed(reason.into()));
        }
    }

    /// Marks the task as cancelled: it stopped before it finished, without failing. It
    /// still ends when the last handle is dropped.
    ///
    /// It doesn't replace a failure or a panic.
    pub fn cancel(&self) {
        if let Some(state) = &self.state {
            if state.ending_kind.load(Ordering::Acquire) >= ENDING_CANCELLED {
                return;
            }
            state.set_ending(Ending::Cancelled);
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

    #[inline]
    pub(crate) fn state(&self) -> Option<&State> {
        self.state.as_deref()
    }

    #[inline]
    pub(crate) fn dispatch(&self) -> Option<Dispatch> {
        self.state.as_ref().and_then(|state| state.dispatch())
    }
}

impl State {
    /// Returns `None` once the task ended and its scoped subscriber was dropped.
    #[inline]
    pub(crate) fn dispatch(&self) -> Option<Dispatch> {
        self.subscriber.upgrade()
    }
}

impl fmt::Debug for Task {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.state {
            Some(state) => f
                .debug_struct("Task")
                .field("id", &state.id)
                .field("name", &state.name)
                .finish_non_exhaustive(),
            None => f.write_str("Task(disabled)"),
        }
    }
}

#[inline]
fn push(task: &Task) {
    if let Some(state) = &task.state {
        let _ = ENTERED.try_with(|entered| entered.borrow_mut().push(Arc::clone(state)));
    }
}

/// Removes the last entry for `task`, so guards can be dropped in any order.
///
/// A task left while the thread panics is marked as panicked, so it ends that way even if
/// its last handle is dropped later, as when a runtime catches the panic of a future.
#[inline]
fn leave(task: &Task) {
    let Some(state) = &task.state else {
        return;
    };
    let id = state.id;
    if thread::panicking() {
        state.set_ending(Ending::Panicked);
    }
    let removed = ENTERED.try_with(|entered| {
        let mut entered = entered.borrow_mut();
        let index = entered.iter().rposition(|entry| entry.id == id)?;
        Some(entered.remove(index))
    });
    // Drop it after the borrow ends, so that nothing its drop runs finds `ENTERED` borrowed.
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
    #[inline]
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

    #[inline]
    fn deref(&self) -> &Task {
        &self.task
    }
}

impl Drop for EnteredTask {
    #[inline]
    fn drop(&mut self) {
        leave(&self.task);
    }
}

#[cfg(test)]
mod tests;
