//! Helpers shared by the tests of this crate.

use crate::Subscriber;
use crate::record::{Record, TaskEnd};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Keeps records it receives.
#[derive(Clone, Default)]
pub struct Capture {
    records: Arc<Mutex<Vec<Record>>>,
}

impl Capture {
    pub fn records(&self) -> Vec<Record> {
        lock(&self.records).clone()
    }

    pub fn ends(&self) -> Vec<TaskEnd> {
        let records = self.records();
        let ends = records.into_iter().filter_map(|record| match record {
            Record::TaskEnd(end) => Some(end),
            _ => None,
        });
        ends.collect()
    }
}

impl Subscriber for Capture {
    fn on_record(&self, record: &Record) {
        lock(&self.records).push(record.clone());
    }
}

/// Panics on the starts of tasks, on their ends, or on every record.
pub enum PanicsOn {
    Start,
    End,
    Every,
}

impl Subscriber for PanicsOn {
    fn on_record(&self, record: &Record) {
        match (self, record) {
            (PanicsOn::Start, Record::TaskStart(_)) => panic!("the subscriber panicked"),
            (PanicsOn::End, Record::TaskEnd(_)) => panic!("the subscriber panicked"),
            (PanicsOn::Every, _) => panic!("the subscriber panicked"),
            _ => {}
        }
    }
}

/// Runs the tests that install a subscriber one at a time, since every subscriber counts in
/// the process-wide gate that some of them check.
pub fn serial() -> MutexGuard<'static, ()> {
    static SERIAL: Mutex<()> = Mutex::new(());
    lock(&SERIAL)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
