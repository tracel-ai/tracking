//! Helpers shared by the tests.

#![allow(dead_code)]

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};
use tracking::TaskId;
use tracking::event::{Event, Outcome, TaskView};

pub fn started(events: &[Event]) -> Vec<TaskView> {
    let views = events.iter().filter_map(|event| match event {
        Event::Start(view) => Some(view.clone()),
        _ => None,
    });
    views.collect()
}

pub fn named<'a>(views: &'a [TaskView], name: &str) -> &'a TaskView {
    let view = views.iter().find(|view| view.name() == name);
    view.unwrap_or_else(|| panic!("no task named {name}"))
}

pub fn outcome(events: &[Event], task: TaskId) -> Option<Outcome> {
    events.iter().find_map(|event| match event {
        Event::End(end) if end.task == task => Some(end.outcome.clone()),
        _ => None,
    })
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
