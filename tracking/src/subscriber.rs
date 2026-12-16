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
//! assert_eq!(capture.records().len(), 2);
//! ```

pub use tracking_core::subscriber::*;

use std::sync::{Arc, Mutex, PoisonError};
use tracking_core::record::Record;

/// A subscriber that stores every record, for tests.
///
/// Clones share the same records.
///
/// ```
/// use tracking::record::Record;
/// use tracking::subscriber::Capture;
///
/// let capture = Capture::new();
/// tracking::with_subscriber(capture.clone(), || {
///     tracking::task("load").start();
/// });
/// assert!(matches!(&capture.records()[0], Record::TaskStart(task) if task.name() == "load"));
/// ```
#[derive(Clone, Debug, Default)]
pub struct Capture {
    records: Arc<Mutex<Vec<Record>>>,
}

impl Capture {
    /// Returns an empty capture.
    pub fn new() -> Capture {
        Capture::default()
    }

    /// Returns the records received so far.
    pub fn records(&self) -> Vec<Record> {
        self.records
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Subscriber for Capture {
    fn on_record(&self, record: &Record) {
        let mut records = self.records.lock().unwrap_or_else(PoisonError::into_inner);
        records.push(record.clone());
    }
}
