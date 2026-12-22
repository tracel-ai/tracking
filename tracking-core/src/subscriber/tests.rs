use super::{Subscriber, has_active, set_default, with_subscriber};
use crate::testing::{Capture, PanicsOn, serial};
use crate::{Task, TaskBuilder};
use std::panic::{self, AssertUnwindSafe};
use std::sync::Arc;
use std::thread;

#[test]
fn a_scoped_subscriber_that_keeps_views_is_dropped_after_its_guard_and_tasks() {
    let _serial = serial();
    let capture = Arc::new(Capture::default());
    let kept = Arc::downgrade(&capture);
    let guard = set_default(capture);
    drop(TaskBuilder::new("load").start());

    drop(guard);

    assert!(kept.upgrade().is_none());
}

#[test]
fn a_scoped_subscriber_that_kept_the_view_of_a_start_it_panicked_on_is_dropped() {
    let _serial = serial();
    let capture = Arc::new(Capture::default());
    let kept = Arc::downgrade(&capture);
    let guard = set_default((capture, PanicsOn::Start));
    let _ = panic::catch_unwind(|| TaskBuilder::new("load").start());

    drop(guard);

    assert!(kept.upgrade().is_none());
}

#[test]
fn a_scoped_task_keeps_the_gate_open_after_its_guard_is_dropped() {
    let _serial = serial();
    let guard = set_default(Capture::default());
    let task = TaskBuilder::new("load").start();
    drop(guard);

    let open = thread::spawn(move || {
        let _entered = task.enter();
        (has_active(), Task::current().is_disabled())
    });

    assert_eq!(open.join().unwrap(), (true, false));
}

#[test]
fn the_gate_closes_when_the_last_scoped_task_ends() {
    let _serial = serial();
    let guard = set_default(Capture::default());
    let task = TaskBuilder::new("load").start();
    drop(guard);

    drop(task);

    assert!(!has_active());
}

#[test]
fn a_subscriber_that_is_not_enabled_leaves_the_gate_closed() {
    let _serial = serial();

    let _guard = set_default(None::<Capture>);

    assert!(!has_active());
}

#[test]
fn tasks_under_a_subscriber_that_is_not_enabled_are_disabled() {
    let _serial = serial();
    let _outer = set_default(Capture::default());

    let task = with_subscriber(None::<Capture>, || TaskBuilder::new("load").start());

    assert!(task.is_disabled());
}

#[test]
fn the_previous_subscriber_is_back_after_one_that_is_not_enabled() {
    let _serial = serial();
    let _outer = set_default(Capture::default());
    drop(set_default(None::<Capture>));

    let task = TaskBuilder::new("load").start();

    assert!(!task.is_disabled());
}

#[test]
fn several_subscribers_are_enabled_if_one_is() {
    let capture = || Some(Capture::default());

    let enabled = (
        (capture(), None::<Capture>).enabled(),
        (None::<Capture>, None::<Capture>).enabled(),
        vec![None, capture()].enabled(),
        Vec::<Capture>::new().enabled(),
    );

    assert_eq!(enabled, (true, false, true, false));
}

#[test]
fn the_gate_closes_after_a_subscriber_panics_at_the_start_of_a_task() {
    let _serial = serial();
    let guard = set_default(PanicsOn::Start);

    let _ = panic::catch_unwind(|| TaskBuilder::new("load").start());
    drop(guard);

    assert!(!has_active());
}

#[test]
fn the_gate_closes_after_a_subscriber_panics_at_the_end_of_a_task() {
    let _serial = serial();
    let guard = set_default(PanicsOn::End);
    let task = TaskBuilder::new("load").start();
    drop(guard);

    let _ = panic::catch_unwind(AssertUnwindSafe(|| drop(task)));

    assert!(!has_active());
}
