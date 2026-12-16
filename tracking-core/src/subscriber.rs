//! Subscribers and how to install them.
//!
//! A program installs one subscriber with [`set_global_subscriber`]. Tuples, `Vec`s and
//! `Option`s of subscribers are subscribers too, so reports can go to several places.

use crate::event::Event;
use std::cell::RefCell;
use std::error::Error;
use std::fmt;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

/// Receives events.
///
/// `on_event` runs on the thread that reported the event, so it should return quickly and
/// do slow work such as I/O on another thread.
pub trait Subscriber: Send + Sync + 'static {
    /// Handles an event.
    fn on_event(&self, event: &Event);
}

pub(crate) type Dispatch = Arc<dyn Subscriber>;

static GLOBAL: OnceLock<Dispatch> = OnceLock::new();

/// Number of threads inside `with_subscriber`. When zero, the thread-local is not checked.
static SCOPED: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static LOCAL: RefCell<Option<Dispatch>> = const { RefCell::new(None) };
}

pub(crate) fn current() -> Option<Dispatch> {
    if SCOPED.load(Ordering::Relaxed) > 0 {
        let local = LOCAL
            .try_with(|local| local.borrow().clone())
            .ok()
            .flatten();
        if local.is_some() {
            return local;
        }
    }
    GLOBAL.get().cloned()
}

/// Sets the global subscriber.
///
/// Returns an error if one is already set. Tasks started before this stay disabled.
pub fn set_global_subscriber(subscriber: impl Subscriber) -> Result<(), SetGlobalSubscriberError> {
    let mut subscriber = Some(Arc::new(subscriber) as Dispatch);
    GLOBAL.get_or_init(|| subscriber.take().unwrap());
    match subscriber {
        Some(_) => Err(SetGlobalSubscriberError(())),
        None => Ok(()),
    }
}

/// Calls `f` with `subscriber` set as the subscriber for this thread.
///
/// Tasks started inside `f`, and their children, keep reporting to `subscriber` after `f`
/// returns. Mostly useful in tests.
pub fn with_subscriber<T>(subscriber: impl Subscriber, f: impl FnOnce() -> T) -> T {
    let previous = LOCAL.with(|local| local.replace(Some(Arc::new(subscriber))));
    SCOPED.fetch_add(1, Ordering::Relaxed);
    let _restore = Restore { previous };
    f()
}

struct Restore {
    previous: Option<Dispatch>,
}

impl Drop for Restore {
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
    fn on_event(&self, event: &Event) {
        (**self).on_event(event);
    }
}

impl<S: Subscriber + ?Sized> Subscriber for Arc<S> {
    fn on_event(&self, event: &Event) {
        (**self).on_event(event);
    }
}

impl<S: Subscriber> Subscriber for Option<S> {
    fn on_event(&self, event: &Event) {
        if let Some(subscriber) = self {
            subscriber.on_event(event);
        }
    }
}

impl<S: Subscriber> Subscriber for Vec<S> {
    fn on_event(&self, event: &Event) {
        for subscriber in self {
            subscriber.on_event(event);
        }
    }
}

macro_rules! impl_tuple {
    ($($name:ident),+) => {
        impl<$($name: Subscriber),+> Subscriber for ($($name,)+) {
            fn on_event(&self, event: &Event) {
                #[allow(non_snake_case)]
                let ($($name,)+) = self;
                $( $name.on_event(event); )+
            }
        }
    };
}

impl_tuple!(A, B);
impl_tuple!(A, B, C);
impl_tuple!(A, B, C, D);
