//! Subscribers and how to install them.
//!
//! This re-exports [`tracking_core::subscriber`] and adds [`Capture`], a subscriber for tests.
//!
//! ```
//! use tracking::subscriber::Capture;
//!
//! let capture = Capture::new();
//! let disabled: Option<Capture> = None;
//! tracking::with_subscriber((capture.clone(), disabled), || {
//!     let _task = tracking::task("work").entered();
//! });
//! assert_eq!(capture.events().len(), 2);
//! ```

pub use tracking_core::subscriber::*;

use std::sync::{Arc, Mutex, PoisonError};
use tracking_core::event::Event;

/// A subscriber that stores every event, for tests.
///
/// Clones share the same events.
///
/// ```
/// use tracking::event::Event;
/// use tracking::subscriber::Capture;
///
/// let capture = Capture::new();
/// tracking::with_subscriber(capture.clone(), || {
///     tracking::task("load").start();
/// });
/// assert!(matches!(&capture.events()[0], Event::Start(task) if task.name() == "load"));
/// ```
#[derive(Clone, Debug, Default)]
pub struct Capture {
    events: Arc<Mutex<Vec<Event>>>,
}

impl Capture {
    /// Returns an empty capture.
    pub fn new() -> Capture {
        Capture::default()
    }

    /// Returns the events received so far.
    pub fn events(&self) -> Vec<Event> {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Subscriber for Capture {
    fn on_event(&self, event: &Event) {
        let mut events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        events.push(event.clone());
    }
}
