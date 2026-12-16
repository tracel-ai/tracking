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
#[derive(Clone)]
pub(crate) struct Dispatch(Arc<dyn Subscriber>);

impl Dispatch {
    /// Sends `record` to the subscriber, unless this thread is already inside one.
    pub(crate) fn emit(&self, record: &Record) {
        let entered = DISPATCHING.try_with(|dispatching| !dispatching.replace(true));
        if entered != Ok(true) {
            return;
        }
        let _reset = Reset;
        self.0.on_record(record);
    }
}

impl fmt::Debug for Dispatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Dispatch")
    }
}

struct Reset;

impl Drop for Reset {
    fn drop(&mut self) {
        let _ = DISPATCHING.try_with(|dispatching| dispatching.set(false));
    }
}

static GLOBAL: OnceLock<Dispatch> = OnceLock::new();

/// Number of subscribers set for threads. When zero, the thread-local is not checked.
static SCOPED: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static LOCAL: RefCell<Option<Dispatch>> = const { RefCell::new(None) };
    static DISPATCHING: Cell<bool> = const { Cell::new(false) };
}

fn dispatching() -> bool {
    DISPATCHING.try_with(Cell::get).unwrap_or(true)
}

fn scoped() -> Option<Dispatch> {
    if SCOPED.load(Ordering::Relaxed) == 0 {
        return None;
    }
    LOCAL
        .try_with(|local| local.borrow().clone())
        .ok()
        .flatten()
}

/// The subscriber for a record with no task.
pub(crate) fn current() -> Option<Dispatch> {
    if dispatching() {
        return None;
    }
    scoped().or_else(|| GLOBAL.get().cloned())
}

/// The subscriber for a new child of `parent`.
pub(crate) fn for_child(parent: &Task) -> Option<Dispatch> {
    if dispatching() {
        return None;
    }
    scoped()
        .or_else(|| parent.dispatch())
        .or_else(|| GLOBAL.get().cloned())
}

/// The subscriber for a record of `task`, or of no task if it is disabled.
pub(crate) fn for_record(task: &Task) -> Option<Dispatch> {
    if dispatching() {
        return None;
    }
    task.dispatch().or_else(current)
}

/// Sets the global subscriber.
///
/// Returns an error if one is already set. Tasks started before this stay disabled.
pub fn set_global_subscriber(subscriber: impl Subscriber) -> Result<(), SetGlobalSubscriberError> {
    let mut subscriber = Some(Dispatch(Arc::new(subscriber)));
    GLOBAL.get_or_init(|| subscriber.take().unwrap());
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
    let dispatch = Dispatch(Arc::new(subscriber));
    let previous = LOCAL.with(|local| local.replace(Some(dispatch)));
    SCOPED.fetch_add(1, Ordering::Relaxed);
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
