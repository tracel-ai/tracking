//! Tests of the task tree as a subscriber sees it.

use std::future::Future;
use std::pin::pin;
use std::process::Command;
use std::task::{Context, Poll, Waker};
use std::{panic, thread};
use tally::event::{Event, Outcome, TaskView};
use tally::process::{Origin, PARENT_ENV};
use tally::subscriber::Capture;
use tally::{Instrument, Progress, Task, TaskId, Value, with_subscriber};

fn started(events: &[Event]) -> Vec<TaskView> {
    let views = events.iter().filter_map(|event| match event {
        Event::Start(view) => Some(view.clone()),
        _ => None,
    });
    views.collect()
}

fn named<'a>(views: &'a [TaskView], name: &str) -> &'a TaskView {
    let view = views.iter().find(|view| view.name() == name);
    view.unwrap_or_else(|| panic!("no task named {name}"))
}

fn outcome(events: &[Event], task: TaskId) -> Option<Outcome> {
    events.iter().find_map(|event| match event {
        Event::End(end) if end.task == task => Some(end.outcome.clone()),
        _ => None,
    })
}

/// Polls a future that never waits.
fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
    }
}

#[test]
fn nests_under_current_task() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let _outer = tally::task("outer").entered();
        let _inner = tally::task("inner").entered();
        tally::metric("throughput").record(1.0);
    });
    let events = capture.events();
    let views = started(&events);
    let outer = named(&views, "outer");
    let inner = named(&views, "inner");
    assert_eq!(outer.parent(), None);
    assert_eq!(inner.parent(), Some(outer.id()));
    assert_eq!(events[2].task(), Some(inner.id()));
    assert!(matches!(events.last(), Some(Event::End(end)) if end.task == outer.id()));
}

#[test]
fn nests_on_another_thread() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let outer = tally::task("outer").start();
        thread::scope(|scope| {
            let outer = outer.clone();
            scope.spawn(move || outer.in_scope(|| tally::task("worker").start()));
        });
    });
    let views = started(&capture.events());
    let outer = named(&views, "outer").id();
    assert_eq!(named(&views, "worker").parent(), Some(outer));
}

#[test]
fn start_does_not_enter() {
    with_subscriber(Capture::new(), || {
        let task = tally::task("task").start();
        assert!(Task::current().is_none());
        let _entered = task.enter();
        assert_eq!(Task::current().id(), task.id());
    });
}

#[test]
fn ends_when_last_clone_is_dropped() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let task = tally::task("task").start();
        let id = task.id().unwrap();
        let clone = task.clone();
        drop(task);
        assert_eq!(outcome(&capture.events(), id), None);
        drop(clone);
        assert_eq!(outcome(&capture.events(), id), Some(Outcome::Succeeded));
    });
}

#[test]
fn exit_keeps_task_open() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let task = tally::task("task").entered().exit();
        assert!(Task::current().is_none());
        assert_eq!(outcome(&capture.events(), task.id().unwrap()), None);
    });
}

#[test]
fn child_of_overrides_current_task() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let parent = tally::task("parent").start();
        let _current = tally::task("current").entered();
        let _child = tally::task("child").child_of(&parent).start();
    });
    let views = started(&capture.events());
    let parent = named(&views, "parent").id();
    assert_eq!(named(&views, "child").parent(), Some(parent));
}

#[test]
fn progress() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let task = tally::task("task").total(10).start();
        let view = started(&capture.events()).pop().unwrap();
        task.inc(1);
        task.inc(2);
        assert_eq!(
            view.progress(),
            Progress {
                done: 3,
                total: Some(10)
            }
        );
        assert_eq!(view.progress().fraction(), Some(0.3));
        task.set_total(4);
        task.set_done(4);
        assert_eq!(view.progress().fraction(), Some(1.0));
        assert!(!view.is_finished());
        drop(task);
        assert!(view.is_finished());
    });
}

#[test]
fn outcomes() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        tally::task("failed").start().fail("out of memory");
        let result = panic::catch_unwind(|| {
            let _task = tally::task("panicked").entered();
            panic!("test panic");
        });
        assert!(result.is_err());
        tally::task("succeeded").start();
    });
    let events = capture.events();
    let views = started(&events);
    let reason = "out of memory".to_owned();
    let failed = outcome(&events, named(&views, "failed").id());
    assert_eq!(failed, Some(Outcome::Failed { reason }));
    let panicked = outcome(&events, named(&views, "panicked").id());
    assert_eq!(panicked, Some(Outcome::Panicked));
    let succeeded = outcome(&events, named(&views, "succeeded").id());
    assert_eq!(succeeded, Some(Outcome::Succeeded));
}

#[test]
fn disabled_without_subscriber() {
    let task = tally::task!("task", size = 4u64).total(3).entered();
    task.inc(1);
    tally::metric("metric").record(0.0);
    assert!(task.is_none());
    assert_eq!(task.progress(), Progress::default());
    assert!(Task::current().is_none());
}

#[test]
fn guards_dropped_out_of_order() {
    with_subscriber(Capture::new(), || {
        let first = tally::task("first").start();
        let second = tally::task("second").start();
        let first_guard = first.enter();
        let second_guard = second.enter();
        drop(first_guard);
        assert_eq!(Task::current().id(), second.id());
        drop(second_guard);
        assert!(Task::current().is_none());
    });
}

#[test]
fn instrumented_future() {
    with_subscriber(Capture::new(), || {
        let task = tally::task("task").start();
        let current = block_on(async { Task::current().id() }.instrument(task.clone()));
        assert_eq!(current, task.id());
        assert!(Task::current().is_none());

        let outer = tally::task("outer").entered();
        let future = async { Task::current().id() }.in_current_task();
        let outer = outer.exit();
        assert_eq!(block_on(future), outer.id());
    });
}

#[test]
fn propagate_sets_parent_env() {
    let mut command = Command::new("true");
    let id = with_subscriber(Capture::new(), || {
        let task = tally::task("parent").entered();
        task.propagate(&mut command);
        task.id().unwrap()
    });
    let (_, value) = command
        .get_envs()
        .find(|(name, _)| *name == PARENT_ENV)
        .unwrap();
    let expected = Origin::current().global_id(id);
    assert_eq!(
        value.and_then(|value| value.to_str()),
        Some(expected.as_str())
    );
}

#[test]
fn macro_fields() {
    let capture = Capture::new();
    let backend = "cuda";
    with_subscriber(capture.clone(), || {
        let _epoch = tally::task!("epoch", index = 3u64, backend = backend).entered();
    });
    let views = started(&capture.events());
    let fields = named(&views, "epoch").fields();
    assert_eq!(fields[0].name, "index");
    assert_eq!(fields[0].value, Value::U64(3));
    assert_eq!(fields[1].name, "backend");
    assert_eq!(fields[1].value, Value::String("cuda".to_owned()));
}

#[test]
fn tuple_subscriber() {
    let (first, second) = (Capture::new(), Capture::new());
    let disabled: Option<Capture> = None;
    with_subscriber((first.clone(), second.clone(), disabled), || {
        let _task = tally::task("task").entered();
        tally::point("loss").step(1).record(0.5);
        tally::artifact("model.bin");
    });
    assert_eq!(first.events().len(), 4);
    assert_eq!(second.events().len(), 4);
}
