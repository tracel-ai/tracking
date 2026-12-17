//! Subscribers and how to install them.
//!
//! A program installs one subscriber with [`set_global_subscriber`]. Tuples, `Vec`s and
//! `Option`s of subscribers are subscribers too, so reports can go to several places.
//!
//! A task reports to the subscriber it was started with. A new task takes the subscriber set
//! for its thread with [`set_default`] or [`with_subscriber`] if there is one, else its
//! parent's, else the global one.

use crate::Task;
use crate::record::Record;
use crate::task::State;
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::fmt;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

/// Receives records.
///
/// `on_record` runs on the thread that made the record, so it should return quickly and do
/// slow work such as I/O on a thread of its own.
///
/// Records made on a thread while it is inside `on_record` are dropped, and tasks started
/// there are disabled. A subscriber can therefore call code that reports without
/// receiving its own records.
pub trait Subscriber: Send + Sync + 'static {
    /// Handles a record.
    fn on_record(&self, record: &Record);
}

/// A subscriber shared by the tasks started with it.
///
/// The global subscriber is stored as a `'static` trait object reference so cloning it
/// never touches an atomic reference count.
#[derive(Clone)]
pub(crate) enum Dispatch {
    Global(&'static dyn Subscriber),
    Scoped(Arc<dyn Subscriber>),
}

impl Dispatch {
    /// Sends `record` to the subscriber, unless this thread is already inside one.
    #[inline]
    pub(crate) fn emit(&self, record: &Record) {
        let entered = DISPATCHING.try_with(|dispatching| !dispatching.replace(true));
        if entered != Ok(true) {
            return;
        }
        let _reset = Reset;
        match self {
            Dispatch::Global(subscriber) => subscriber.on_record(record),
            Dispatch::Scoped(subscriber) => subscriber.on_record(record),
        }
    }

    #[inline]
    pub(crate) fn is_scoped(&self) -> bool {
        matches!(self, Dispatch::Scoped(_))
    }
}

impl fmt::Debug for Dispatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Dispatch")
    }
}

struct Reset;

impl Drop for Reset {
    #[inline]
    fn drop(&mut self) {
        let _ = DISPATCHING.try_with(|dispatching| dispatching.set(false));
    }
}

static GLOBAL: OnceLock<&'static dyn Subscriber> = OnceLock::new();

/// Number of subscribers set for threads. When zero, the thread-local is not checked.
static SCOPED: AtomicUsize = AtomicUsize::new(0);

/// Count of active global subscriber (0 or 1), active scoped guards, and live tasks
/// attached to scoped subscribers. When zero, no subscriber exists anywhere in the
/// process and every reporting call can return without touching thread-locals.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static LOCAL: RefCell<Option<Dispatch>> = const { RefCell::new(None) };
    static DISPATCHING: Cell<bool> = const { Cell::new(false) };
}

/// Returns `true` if any global subscriber, scoped subscriber, or live scoped task exists.
#[inline]
pub(crate) fn has_active() -> bool {
    ACTIVE.load(Ordering::Acquire) != 0
}

/// Counts a task started with a scoped subscriber, until a [`ScopedTaskEnded`] is dropped.
#[inline]
pub(crate) fn scoped_task_started() {
    ACTIVE.fetch_add(1, Ordering::Release);
}

/// Uncounts a task counted by [`scoped_task_started`] when dropped, even if the subscriber
/// panics while it reports the end.
pub(crate) struct ScopedTaskEnded;

impl Drop for ScopedTaskEnded {
    #[inline]
    fn drop(&mut self) {
        ACTIVE.fetch_sub(1, Ordering::Release);
    }
}

#[inline]
fn dispatching() -> bool {
    DISPATCHING.try_with(Cell::get).unwrap_or(true)
}

#[inline]
fn scoped() -> Option<Dispatch> {
    if SCOPED.load(Ordering::Relaxed) == 0 {
        return None;
    }
    LOCAL
        .try_with(|local| local.borrow().clone())
        .ok()
        .flatten()
}

#[inline]
fn global() -> Option<Dispatch> {
    GLOBAL.get().copied().map(Dispatch::Global)
}

/// The subscriber for a new child of an optional parent `state` (caller already checked `has_active`).
#[inline]
pub(crate) fn for_child_state(parent: Option<&State>) -> Option<Dispatch> {
    if dispatching() {
        return None;
    }
    scoped()
        .or_else(|| parent.map(State::dispatch))
        .or_else(global)
}

/// The subscriber for a new child of `parent`.
#[inline]
pub(crate) fn for_child(parent: &Task) -> Option<Dispatch> {
    if !has_active() || dispatching() {
        return None;
    }
    scoped().or_else(|| parent.dispatch()).or_else(global)
}

/// The subscriber for a record of `state` when already known enabled.
#[inline]
pub(crate) fn for_enabled_state(state: &State) -> Option<Dispatch> {
    if dispatching() {
        return None;
    }
    Some(state.dispatch())
}

/// The subscriber for a record of an optional `state` (caller already checked `has_active`).
#[inline]
pub(crate) fn for_record_state(state: Option<&State>) -> Option<Dispatch> {
    if dispatching() {
        return None;
    }
    state.map(State::dispatch).or_else(scoped).or_else(global)
}

/// The subscriber for a record when no task is attached.
#[inline]
pub(crate) fn for_loose_record() -> Option<Dispatch> {
    if !has_active() || dispatching() {
        return None;
    }
    scoped().or_else(global)
}

/// Sets the global subscriber.
///
/// Returns an error if one is already set. Tasks started before this stay disabled.
pub fn set_global_subscriber(subscriber: impl Subscriber) -> Result<(), SetGlobalSubscriberError> {
    let mut subscriber = Some(subscriber);
    GLOBAL.get_or_init(|| {
        let subscriber = subscriber.take().unwrap();
        let leaked: &'static dyn Subscriber = Box::leak(Box::new(subscriber));
        ACTIVE.fetch_add(1, Ordering::Release);
        leaked
    });
    match subscriber {
        Some(_) => Err(SetGlobalSubscriberError(())),
        None => Ok(()),
    }
}

/// Sets the subscriber for this thread until the guard is dropped.
///
/// New tasks on this thread report to `subscriber`, even when the current task was started
/// with another one. Tasks keep the subscriber they were started with after the guard is
/// dropped. Guards should be dropped in the reverse order they were made.
///
/// ```
/// # struct Capture;
/// # impl tracking_core::Subscriber for Capture {
/// #     fn on_record(&self, _: &tracking_core::record::Record) {}
/// # }
/// let _guard = tracking_core::set_default(Capture);
/// let task = tracking_core::TaskBuilder::new("load").start();
/// assert!(!task.is_disabled());
/// ```
pub fn set_default(subscriber: impl Subscriber) -> DefaultGuard {
    let dispatch = Dispatch::Scoped(Arc::new(subscriber));
    let previous = LOCAL.with(|local| local.replace(Some(dispatch)));
    SCOPED.fetch_add(1, Ordering::Relaxed);
    ACTIVE.fetch_add(1, Ordering::Release);
    DefaultGuard {
        previous,
        _not_send: PhantomData,
    }
}

/// Calls `f` with `subscriber` set for this thread. See [`set_default`].
pub fn with_subscriber<T>(subscriber: impl Subscriber, f: impl FnOnce() -> T) -> T {
    let _guard = set_default(subscriber);
    f()
}

/// Restores the previous subscriber of the thread when dropped. Returned by [`set_default`].
#[must_use = "the subscriber is unset when the guard is dropped"]
pub struct DefaultGuard {
    previous: Option<Dispatch>,
    _not_send: PhantomData<*mut ()>,
}

impl fmt::Debug for DefaultGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DefaultGuard").finish_non_exhaustive()
    }
}

impl Drop for DefaultGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        let _ = LOCAL.try_with(|local| local.replace(previous));
        SCOPED.fetch_sub(1, Ordering::Relaxed);
        ACTIVE.fetch_sub(1, Ordering::Release);
    }
}

/// Error returned by [`set_global_subscriber`] when a subscriber is already set.
#[derive(Debug)]
pub struct SetGlobalSubscriberError(());

impl fmt::Display for SetGlobalSubscriberError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a global subscriber is already set")
    }
}

impl Error for SetGlobalSubscriberError {}

impl<S: Subscriber + ?Sized> Subscriber for Box<S> {
    fn on_record(&self, record: &Record) {
        (**self).on_record(record);
    }
}

impl<S: Subscriber + ?Sized> Subscriber for Arc<S> {
    fn on_record(&self, record: &Record) {
        (**self).on_record(record);
    }
}

impl<S: Subscriber> Subscriber for Option<S> {
    fn on_record(&self, record: &Record) {
        if let Some(subscriber) = self {
            subscriber.on_record(record);
        }
    }
}

impl<S: Subscriber> Subscriber for Vec<S> {
    fn on_record(&self, record: &Record) {
        for subscriber in self {
            subscriber.on_record(record);
        }
    }
}

macro_rules! impl_tuple {
    ($($name:ident),+) => {
        impl<$($name: Subscriber),+> Subscriber for ($($name,)+) {
            fn on_record(&self, record: &Record) {
                #[allow(non_snake_case)]
                let ($($name,)+) = self;
                $( $name.on_record(record); )+
            }
        }
    };
}

impl_tuple!(A, B);
impl_tuple!(A, B, C);
impl_tuple!(A, B, C, D);

#[cfg(test)]
mod tests;
