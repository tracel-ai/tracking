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
use std::sync::{Arc, OnceLock, Weak};

/// Receives records.
///
/// `on_record` runs on the thread that made the record, so it should return quickly and do
/// slow work such as I/O on a thread of its own.
///
/// Records made on a thread while it is inside `on_record` are dropped, and tasks started
/// there are disabled. A subscriber can therefore call code that reports without
/// receiving its own records.
///
/// # Panics
///
/// A panic in `on_record` reaches the code that made the record. A task reports its end when
/// its last handle is dropped, so if that happens while the thread is already unwinding from
/// another panic, a second one in `on_record` aborts the process. A subscriber should handle
/// its errors rather than panic.
pub trait Subscriber: Send + Sync + 'static {
    /// Handles a record.
    fn on_record(&self, record: &Record);

    /// Returns `false` if the subscriber ignores every record. The default is `true`.
    ///
    /// It is called once, when the subscriber is installed. Tasks that would report to a
    /// subscriber that isn't enabled are disabled, so they cost as little as with no
    /// subscriber. `None` isn't enabled, and a tuple or a `Vec` is enabled if one of its
    /// subscribers is.
    fn enabled(&self) -> bool {
        true
    }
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
    pub(crate) fn downgrade(&self) -> WeakDispatch {
        match self {
            Dispatch::Global(subscriber) => WeakDispatch::Global(*subscriber),
            Dispatch::Scoped(subscriber) => WeakDispatch::Scoped(Arc::downgrade(subscriber)),
        }
    }
}

/// The subscriber of a task, held by the task's shared state. A scoped subscriber that keeps
/// the views of its tasks would keep itself alive through that state, so the state holds it
/// weakly and a [`ScopedTask`] keeps it alive until the task ends.
pub(crate) enum WeakDispatch {
    Global(&'static dyn Subscriber),
    Scoped(Weak<dyn Subscriber>),
}

impl WeakDispatch {
    /// Returns `None` once a scoped subscriber was dropped.
    #[inline]
    pub(crate) fn upgrade(&self) -> Option<Dispatch> {
        match self {
            WeakDispatch::Global(subscriber) => Some(Dispatch::Global(*subscriber)),
            WeakDispatch::Scoped(subscriber) => subscriber.upgrade().map(Dispatch::Scoped),
        }
    }

    #[inline]
    pub(crate) fn is_scoped(&self) -> bool {
        matches!(self, WeakDispatch::Scoped(_))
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

/// The global subscriber once one is installed, or `None` if that one isn't enabled.
static GLOBAL: OnceLock<Option<&'static dyn Subscriber>> = OnceLock::new();

/// Number of subscribers set for threads. When zero, the thread-local is not checked.
static SCOPED: AtomicUsize = AtomicUsize::new(0);

/// Count of enabled global subscriber (0 or 1), guards of enabled scoped subscribers, and live
/// tasks attached to scoped subscribers. When zero, nothing in the process listens and every
/// reporting call can return without touching thread-locals.
static ACTIVE: AtomicUsize = AtomicUsize::new(0);

/// The subscriber set for a thread, or `None` if that one isn't enabled. New tasks on the
/// thread are then disabled, whatever the global subscriber.
type Scope = Option<Dispatch>;

thread_local! {
    static LOCAL: RefCell<Option<Scope>> = const { RefCell::new(None) };
    static DISPATCHING: Cell<bool> = const { Cell::new(false) };
}

/// Returns `true` if any global subscriber, scoped subscriber, or live scoped task exists.
#[inline]
pub(crate) fn has_active() -> bool {
    ACTIVE.load(Ordering::Acquire) != 0
}

/// Keeps the scoped subscriber of a task alive, and counts the task in the gate, until
/// dropped.
pub(crate) struct ScopedTask {
    _subscriber: Arc<dyn Subscriber>,
}

impl ScopedTask {
    /// Returns `None` for the global subscriber, which is never dropped and always counted.
    #[inline]
    pub(crate) fn new(dispatch: &Dispatch) -> Option<ScopedTask> {
        match dispatch {
            Dispatch::Global(_) => None,
            Dispatch::Scoped(subscriber) => {
                ACTIVE.fetch_add(1, Ordering::Release);
                Some(ScopedTask {
                    _subscriber: Arc::clone(subscriber),
                })
            }
        }
    }
}

impl Drop for ScopedTask {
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
fn scoped() -> Option<Scope> {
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
    GLOBAL.get().copied().flatten().map(Dispatch::Global)
}

/// The subscriber for a new child of an optional parent `state` (caller already checked `has_active`).
#[inline]
pub(crate) fn for_child_state(parent: Option<&State>) -> Option<Dispatch> {
    if dispatching() {
        return None;
    }
    scoped().unwrap_or_else(|| parent.and_then(State::dispatch).or_else(global))
}

/// The subscriber for a new child of `parent`.
#[inline]
pub(crate) fn for_child(parent: &Task) -> Option<Dispatch> {
    if !has_active() || dispatching() {
        return None;
    }
    scoped().unwrap_or_else(|| parent.dispatch().or_else(global))
}

/// The subscriber for a record of `state` when already known enabled.
#[inline]
pub(crate) fn for_enabled_state(state: &State) -> Option<Dispatch> {
    if dispatching() {
        return None;
    }
    state.dispatch()
}

/// The subscriber for a record of an optional `state` (caller already checked `has_active`).
#[inline]
pub(crate) fn for_record_state(state: Option<&State>) -> Option<Dispatch> {
    if dispatching() {
        return None;
    }
    state
        .and_then(State::dispatch)
        .or_else(|| scoped().unwrap_or_else(global))
}

/// The subscriber for a record when no task is attached.
#[inline]
pub(crate) fn for_loose_record() -> Option<Dispatch> {
    if !has_active() || dispatching() {
        return None;
    }
    scoped().unwrap_or_else(global)
}

/// Sets the global subscriber.
///
/// Returns an error if one is already set, even one that isn't
/// [`enabled`](Subscriber::enabled). Tasks started before this stay disabled.
pub fn set_global_subscriber(subscriber: impl Subscriber) -> Result<(), SetGlobalSubscriberError> {
    let mut subscriber = Some(subscriber);
    GLOBAL.get_or_init(|| {
        let subscriber = subscriber.take().unwrap();
        if !subscriber.enabled() {
            return None;
        }
        let leaked: &'static dyn Subscriber = Box::leak(Box::new(subscriber));
        ACTIVE.fetch_add(1, Ordering::Release);
        Some(leaked)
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
    let enabled = subscriber.enabled();
    let scope = enabled.then(|| Dispatch::Scoped(Arc::new(subscriber)));
    let previous = LOCAL.with(|local| local.replace(Some(scope)));
    SCOPED.fetch_add(1, Ordering::Relaxed);
    if enabled {
        ACTIVE.fetch_add(1, Ordering::Release);
    }
    DefaultGuard {
        previous,
        enabled,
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
    previous: Option<Scope>,
    /// Whether the guard's subscriber is counted in `ACTIVE`.
    enabled: bool,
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
        if self.enabled {
            ACTIVE.fetch_sub(1, Ordering::Release);
        }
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

    fn enabled(&self) -> bool {
        (**self).enabled()
    }
}

impl<S: Subscriber + ?Sized> Subscriber for Arc<S> {
    fn on_record(&self, record: &Record) {
        (**self).on_record(record);
    }

    fn enabled(&self) -> bool {
        (**self).enabled()
    }
}

impl<S: Subscriber> Subscriber for Option<S> {
    fn on_record(&self, record: &Record) {
        if let Some(subscriber) = self {
            subscriber.on_record(record);
        }
    }

    fn enabled(&self) -> bool {
        self.as_ref().is_some_and(Subscriber::enabled)
    }
}

impl<S: Subscriber> Subscriber for Vec<S> {
    fn on_record(&self, record: &Record) {
        for subscriber in self {
            subscriber.on_record(record);
        }
    }

    fn enabled(&self) -> bool {
        self.iter().any(Subscriber::enabled)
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

            fn enabled(&self) -> bool {
                #[allow(non_snake_case)]
                let ($($name,)+) = self;
                $( $name.enabled() )||+
            }
        }
    };
}

impl_tuple!(A, B);
impl_tuple!(A, B, C);
impl_tuple!(A, B, C, D);

#[cfg(test)]
mod tests;
