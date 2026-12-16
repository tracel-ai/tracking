//! Helpers shared by the tests.

#![allow(dead_code)]

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};
use tracking::record::{Metric, Outcome, Record, TaskView};
use tracking::{Progress, TaskId, Value};

pub fn started(records: &[Record]) -> Vec<TaskView> {
    let views = records.iter().filter_map(|record| match record {
        Record::TaskStart(view) => Some(view.clone()),
        _ => None,
    });
    views.collect()
}

pub fn named<'a>(views: &'a [TaskView], name: &str) -> &'a TaskView {
    let view = views.iter().find(|view| view.name() == name);
    view.unwrap_or_else(|| panic!("no task named {name}"))
}

pub fn outcome(records: &[Record], task: TaskId) -> Option<Outcome> {
    records.iter().find_map(|record| match record {
        Record::TaskEnd(end) if end.task() == task => Some(end.outcome().clone()),
        _ => None,
    })
}

pub fn failed(reason: &str) -> Option<Outcome> {
    Some(Outcome::Failed {
        reason: reason.to_owned(),
    })
}

pub fn metrics(records: &[Record]) -> Vec<Metric> {
    let metrics = records.iter().filter_map(|record| match record {
        Record::Metric(metric) => Some(metric.clone()),
        _ => None,
    });
    metrics.collect()
}

pub fn attrs(view: &TaskView) -> Vec<(String, Value)> {
    let attributes = view.attributes();
    let attributes = attributes.iter();
    attributes
        .map(|(name, value)| (name.to_owned(), value.clone()))
        .collect()
}

pub fn string(value: &str) -> Value {
    Value::String(value.to_owned())
}

pub fn progress(progress: Progress) -> (u64, Option<u64>) {
    (progress.done, progress.total)
}

/// Polls a future that never waits.
pub fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
    }
}
