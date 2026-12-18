use crate::record::{Record, TaskView};
use crate::testing::{Capture, PanicsOn, serial};
use crate::{Subscriber, Task, TaskBuilder, Value, set_default};
use std::collections::HashSet;
use std::mem;
use std::panic;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::SystemTime;

/// Reads the attributes of a task when told it was updated, as a subscriber that draws its
/// tasks does.
#[derive(Default)]
struct ReadsAttributes {
    views: Mutex<Vec<TaskView>>,
    read: Mutex<Vec<Option<Value>>>,
}

impl Subscriber for ReadsAttributes {
    fn on_record(&self, record: &Record) {
        match record {
            Record::TaskStart(view) => self.views.lock().unwrap().push(view.clone()),
            Record::TaskUpdate(update) => {
                let views = self.views.lock().unwrap();
                let updated = views.iter().filter(|view| view.id() == update.task());
                let read = updated.map(|view| view.attributes().get("machine").cloned());
                self.read.lock().unwrap().extend(read);
            }
            _ => {}
        }
    }
}

#[test]
fn a_subscriber_reads_the_attributes_of_the_task_it_is_told_was_updated() {
    let _serial = serial();
    let subscriber = Arc::new(ReadsAttributes::default());
    let _guard = set_default(Arc::clone(&subscriber));
    let task = TaskBuilder::new("load").start();

    task.set_attr("machine", "a");

    assert_eq!(
        *subscriber.read.lock().unwrap(),
        [Some(Value::String("a".into()))]
    );
}

#[test]
fn a_start_the_subscriber_panics_on_returns_the_panic() {
    let _serial = serial();
    let _guard = set_default(PanicsOn::Every);

    let started = panic::catch_unwind(|| TaskBuilder::new("load").start());

    assert!(started.is_err());
}

#[test]
fn a_start_the_subscriber_panics_on_reports_no_end() {
    let _serial = serial();
    let capture = Capture::default();
    let _guard = set_default((capture.clone(), PanicsOn::Start));

    let _ = panic::catch_unwind(|| TaskBuilder::new("load").start());

    assert!(capture.ends().is_empty());
}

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
