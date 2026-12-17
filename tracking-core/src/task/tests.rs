use crate::testing::{Capture, serial};
use crate::{Task, TaskBuilder, set_default};
use std::collections::HashSet;
use std::mem;
use std::thread;
use std::time::SystemTime;

#[test]
fn a_task_whose_guard_was_forgotten_ends_once() {
    let _serial = serial();
    let capture = Capture::default();
    let _guard = set_default(capture.clone());
    let task = TaskBuilder::new("load").start();
    mem::forget(task.enter());
    drop(task);

    drop(Task::current());

    assert_eq!(capture.ends().len(), 1);
}

#[test]
fn a_task_that_ended_while_entered_is_not_current() {
    let _serial = serial();
    let _guard = set_default(Capture::default());
    let task = TaskBuilder::new("load").start();
    mem::forget(task.enter());
    drop(task);

    assert!(Task::current().is_disabled());
}

#[test]
fn clones_sent_to_other_threads_end_the_task_once() {
    let _serial = serial();
    let capture = Capture::default();
    let _guard = set_default(capture.clone());
    let task = TaskBuilder::new("load").start();

    let threads: Vec<_> = (0..4)
        .map(|_| {
            let clone = task.clone();
            thread::spawn(move || {
                let _entered = clone.enter();
                drop(Task::current());
            })
        })
        .collect();
    drop(task);
    for thread in threads {
        thread.join().unwrap();
    }

    assert_eq!(capture.ends().len(), 1);
}

#[test]
fn the_last_clone_dropped_on_another_thread_ends_the_task() {
    let _serial = serial();
    let capture = Capture::default();
    let _guard = set_default(capture.clone());
    let task = TaskBuilder::new("load").start();
    let clone = task.clone();
    drop(task);

    thread::spawn(move || drop(clone)).join().unwrap();

    assert_eq!(capture.ends().len(), 1);
}

#[test]
fn ids_are_unique_across_threads() {
    let _serial = serial();
    let threads: Vec<_> = (0..4)
        .map(|_| {
            thread::spawn(|| {
                let _guard = set_default(Capture::default());
                let tasks: Vec<Task> = (0..300).map(|_| TaskBuilder::new("t").start()).collect();
                tasks.iter().filter_map(Task::id).collect::<Vec<_>>()
            })
        })
        .collect();

    let ids: Vec<_> = threads
        .into_iter()
        .flat_map(|thread| thread.join().unwrap())
        .collect();

    assert_eq!(ids.iter().collect::<HashSet<_>>().len(), 1200);
}

#[test]
fn the_end_time_is_the_wall_clock_when_the_task_ended() {
    let _serial = serial();
    let capture = Capture::default();
    let _guard = set_default(capture.clone());
    let task = TaskBuilder::new("load").start();
    let before = SystemTime::now();

    drop(task);

    let after = SystemTime::now();
    let time = capture.ends()[0].time();
    assert!(before <= time && time <= after);
}
