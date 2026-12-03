//! Subscribers and how to install them.
//!
//! This re-exports [`tally_core::subscriber`] and adds [`Capture`], a subscriber for tests.
//!
//! ```
//! use tally::subscriber::Capture;
//!
//! let capture = Capture::new();
//! let disabled: Option<Capture> = None;
//! tally::with_subscriber((capture.clone(), disabled), || {
//!     let _task = tally::task("work").entered();
//! });
//! assert_eq!(capture.events().len(), 2);
//! ```

pub use tally_core::subscriber::*;

use std::sync::{Arc, Mutex, PoisonError};
use tally_core::event::Event;

/// A subscriber that stores every event, for tests.
///
/// Clones share the same events.
///
/// ```
/// use tally::event::Event;
/// use tally::subscriber::Capture;
///
/// let capture = Capture::new();
/// tally::with_subscriber(capture.clone(), || {
///     tally::task("load").start();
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
