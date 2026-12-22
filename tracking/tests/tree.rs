//! Tests of the task tree as a subscriber sees it.

mod common;

use common::{attrs, block_on, failed, metrics, named, outcome, progress, started, string};
use std::future::Future;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::task::{Context, Waker};
use std::time::Duration;
use std::{panic, thread};
use tracking::process::{Origin, PARENT_ENV};
use tracking::record::{Better, Outcome, Record};
use tracking::subscriber::Capture;
use tracking::{Subscriber, Task, TrackFuture, Value, set_default, with_subscriber};

#[test]
fn nests_under_current_task() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let _outer = tracking::task("outer").entered();
        let _inner = tracking::task("inner").entered();
        tracking::metric("throughput").record(1.0);
    });
    let records = capture.records();
    let views = started(&records);
    let outer = named(&views, "outer");
    let inner = named(&views, "inner");
    assert_eq!(outer.parent(), None);
    assert_eq!(inner.parent(), Some(outer.id()));
    assert_eq!(records[2].task(), Some(inner.id()));
    assert!(matches!(records.last(), Some(Record::TaskEnd(end)) if end.task() == outer.id()));
}

#[test]
fn nests_on_another_thread() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let outer = tracking::task("outer").start();
        thread::scope(|scope| {
            let outer = outer.clone();
            scope.spawn(move || outer.in_scope(|| tracking::task("worker").start()));
        });
    });
    let views = started(&capture.records());
    let outer = named(&views, "outer").id();
    assert_eq!(named(&views, "worker").parent(), Some(outer));
}

#[test]
fn start_does_not_enter() {
    with_subscriber(Capture::new(), || {
        let task = tracking::task("task").start();
        assert!(Task::current().is_disabled());
        let _entered = task.enter();
        assert_eq!(Task::current().id(), task.id());
    });
}

#[test]
fn ends_when_last_clone_is_dropped() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let task = tracking::task("task").start();
        let id = task.id().unwrap();
        let clone = task.clone();
        drop(task);
        assert_eq!(outcome(&capture.records(), id), None);
        drop(clone);
        assert_eq!(outcome(&capture.records(), id), Some(Outcome::Succeeded));
    });
}

#[test]
fn exit_keeps_task_open() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let task = tracking::task("task").entered().exit();
        assert!(Task::current().is_disabled());
        assert_eq!(outcome(&capture.records(), task.id().unwrap()), None);
    });
}

#[test]
fn a_future_dropped_unfinished_cancels_its_task() {
    let capture = Capture::new();

    with_subscriber(capture.clone(), || {
        drop(std::future::pending::<()>().in_task(tracking::task("task").start()));
    });

    let records = capture.records();
    let task = started(&records)[0].id();
    assert_eq!(outcome(&records, task), Some(Outcome::Cancelled));
}

#[test]
fn a_future_dropped_unfinished_leaves_a_task_that_has_other_handles() {
    let capture = Capture::new();

    with_subscriber(capture.clone(), || {
        let task = tracking::task("task").start();
        drop(std::future::pending::<()>().in_task(task.clone()));
        drop(task);
    });

    let records = capture.records();
    let task = started(&records)[0].id();
    assert_eq!(outcome(&records, task), Some(Outcome::Succeeded));
}

#[test]
fn the_tasks_of_a_dropped_future_end_before_its_own() {
    let capture = Capture::new();
    let mut cx = Context::from_waker(Waker::noop());

    with_subscriber(capture.clone(), || {
        let work = async {
            let _child = tracking::task("child").start();
            std::future::pending::<()>().await;
        };
        let mut work = Box::pin(work.in_task(tracking::task("parent").start()));
        assert!(work.as_mut().poll(&mut cx).is_pending());
    });

    let records = capture.records();
    let parent = named(&started(&records), "parent").id();
    assert!(matches!(records.last(), Some(Record::TaskEnd(end)) if end.task() == parent));
}

#[test]
fn a_finished_future_succeeds() {
    let capture = Capture::new();

    with_subscriber(capture.clone(), || {
        block_on(async {}.in_task(tracking::task("task").start()));
    });

    let records = capture.records();
    let task = started(&records)[0].id();
    assert_eq!(outcome(&records, task), Some(Outcome::Succeeded));
}

#[test]
fn a_duration_without_a_unit_is_recorded_in_seconds() {
    let capture = Capture::new();

    with_subscriber(capture.clone(), || {
        tracking::metric("latency").record(Duration::from_millis(1500));
    });

    let metric = metrics(&capture.records()).remove(0);
    assert_eq!((metric.value(), metric.unit()), (1.5, Some("s")));
}

#[test]
fn child_of_overrides_current_task() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let parent = tracking::task("parent").start();
        let _current = tracking::task("current").entered();
        let _child = tracking::task("child").child_of(&parent).start();
    });
    let views = started(&capture.records());
    let parent = named(&views, "parent").id();
    assert_eq!(named(&views, "child").parent(), Some(parent));
}

#[test]
fn attrs_on_another_thread() {
    let capture = Capture::new();
    let job = with_subscriber(capture.clone(), || tracking::task("job").start());
    thread::spawn(move || {
        let _builder = tracking::task("builder")
            .attr("k", 1u64)
            .child_of(&job)
            .start();
        let _macro = tracking::task!("macro", parent = job, index = 2u64).start();
    })
    .join()
    .unwrap();
    let views = started(&capture.records());
    let found = (
        attrs(named(&views, "builder")),
        attrs(named(&views, "macro")),
    );
    let expected = (
        vec![("k".to_owned(), Value::U64(1))],
        vec![("index".to_owned(), Value::U64(2))],
    );
    assert_eq!(found, expected);
}

#[test]
fn progress_and_total() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let task = tracking::task("task").total(10).start();
        let view = started(&capture.records()).pop().unwrap();
        task.inc(1);
        task.inc(2);
        assert_eq!(progress(view.progress()), (3, Some(10)));
        assert_eq!(view.progress().fraction(), Some(0.3));
        task.set_total(Some(u64::MAX));
        assert_eq!(view.progress().total, Some(u64::MAX));
        task.set_total(None);
        assert_eq!(view.progress().fraction(), None);
        assert!(!view.is_finished());
        drop(task);
        assert!(view.is_finished());
    });
}

#[test]
fn outcomes() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        tracking::task("failed").start().fail("out of memory");
        let result = panic::catch_unwind(|| {
            let _task = tracking::task("panicked").entered();
            panic!("test panic");
        });
        assert!(result.is_err());
        tracking::task("cancelled").start().cancel();
        tracking::task("succeeded").start();
    });
    let records = capture.records();
    let views = started(&records);
    let outcomes: Vec<_> = views
        .iter()
        .map(|view| outcome(&records, view.id()))
        .collect();
    let expected = [
        failed("out of memory"),
        Some(Outcome::Panicked),
        Some(Outcome::Cancelled),
        Some(Outcome::Succeeded),
    ];
    assert_eq!(outcomes, expected);
}

#[test]
fn most_severe_ending_wins() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let task = tracking::task("cancelled after failing").start();
        task.fail("first");
        task.fail("second");
        task.cancel();
        let task = tracking::task("failed after cancelling").start();
        task.cancel();
        task.fail("timed out");
    });
    let records = capture.records();
    let views = started(&records);
    let outcomes: Vec<_> = views
        .iter()
        .map(|view| outcome(&records, view.id()))
        .collect();
    assert_eq!(outcomes, [failed("first"), failed("timed out")]);
}

#[test]
fn disabled_without_subscriber() {
    let task = tracking::task!("task", size = 4u64).total(3).entered();
    task.inc(1);
    tracking::inc(1);
    tracking::metric("metric").record(0.0);
    assert!(task.is_disabled());
    assert_eq!(progress(task.progress()), (0, None));
    assert!(Task::current().is_disabled());
}

#[test]
fn guards_dropped_out_of_order() {
    with_subscriber(Capture::new(), || {
        let first = tracking::task("first").start();
        let second = tracking::task("second").start();
        let first_guard = first.enter();
        let second_guard = second.enter();
        drop(first_guard);
        assert_eq!(Task::current().id(), second.id());
        drop(second_guard);
        assert!(Task::current().is_disabled());
    });
}

#[test]
fn future_in_task() {
    with_subscriber(Capture::new(), || {
        let task = tracking::task("task").start();
        let current = block_on(async { Task::current().id() }.in_task(task.clone()));
        assert_eq!(current, task.id());
        assert!(Task::current().is_disabled());

        let outer = tracking::task("outer").entered();
        let future = async { Task::current().id() }.in_current_task();
        let outer = outer.exit();
        assert_eq!(block_on(future), outer.id());
    });
}

#[test]
fn propagate_sets_parent_env() {
    let mut command = Command::new("true");
    let id = with_subscriber(Capture::new(), || {
        let task = tracking::task("parent").entered();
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
fn macro_attrs() {
    let capture = Capture::new();
    let backend = "cuda";
    with_subscriber(capture.clone(), || {
        let _epoch = tracking::task!("epoch", index = 3u64, backend, "run.id" = 7).entered();
    });
    let views = started(&capture.records());
    let expected = vec![
        ("index".to_owned(), Value::U64(3)),
        ("backend".to_owned(), string("cuda")),
        ("run.id".to_owned(), Value::I64(7)),
    ];
    assert_eq!(attrs(named(&views, "epoch")), expected);
}

#[test]
fn nested_attrs() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let optimizer = tracking::attrs! { name: "adamw", betas: [0.9, 0.999] };
        let _train = tracking::task("train")
            .attr("optimizer", optimizer)
            .entered();
    });
    let views = started(&capture.records());
    let attributes = named(&views, "train").attributes();
    let optimizer = attributes.get("optimizer").unwrap().to_string();
    assert_eq!(optimizer, "{name: adamw, betas: [0.9, 0.999]}");
}

#[test]
fn set_attr_updates_task() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let task = tracking::task("train").attr("best", 0).start();
        task.set_attr("best", 7);
    });
    let records = capture.records();
    let view = named(&started(&records), "train").clone();
    let update = records.iter().find_map(|record| match record {
        Record::TaskUpdate(update) => Some(update.clone()),
        _ => None,
    });
    let update = update.unwrap();
    assert_eq!(update.task(), view.id());
    assert_eq!(update.attributes().get("best"), Some(&Value::I64(7)));
    assert_eq!(attrs(&view), [("best".to_owned(), Value::I64(7))]);
}

#[test]
fn records_carry_attrs() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let _task = tracking::task("task").entered();
        tracking::metric("rows")
            .attr("file", "users.csv")
            .record(1200.0);
        tracking::event("retry").attr("attempt", 3).record();
        tracking::output("report", "out/report.html")
            .attr("format", "html")
            .record();
    });
    let records = capture.records();
    let rows = metrics(&records)[0].attributes().get("file").cloned();
    let event = records.iter().find_map(|record| match record {
        Record::Event(event) => event.attributes().get("attempt").cloned(),
        _ => None,
    });
    let output = records.iter().find_map(|record| match record {
        Record::Output(output) => output.attributes().get("format").cloned(),
        _ => None,
    });
    assert_eq!(
        (rows, event, output),
        (
            Some(string("users.csv")),
            Some(Value::I64(3)),
            Some(string("html"))
        )
    );
}

#[test]
fn output_value_converted_only_when_received() {
    struct Panics;
    impl tracking::ToValue for Panics {
        fn to_value(&self) -> Value {
            panic!("converted")
        }
    }
    let converted = panic::catch_unwind(|| tracking::output("value", Panics).record());
    assert!(converted.is_ok());
}

#[test]
fn outputs() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let _build = tracking::task("build").entered();
        tracking::output("binary", std::path::Path::new("target/release/app")).record();
        tracking::output("shard", 1u64).record();
        tracking::output("shard", 2u64).record();
    });
    let outputs: Vec<(String, Value)> = capture
        .records()
        .iter()
        .filter_map(|record| match record {
            Record::Output(output) => Some((output.name().to_owned(), output.value().clone())),
            _ => None,
        })
        .collect();
    let expected = [
        ("binary".to_owned(), string("target/release/app")),
        ("shard".to_owned(), Value::U64(1)),
        ("shard".to_owned(), Value::U64(2)),
    ];
    assert_eq!(outputs, expected);
}

#[test]
fn better_at_run_time() {
    let capture = Capture::new();
    let better = Better::Lower;
    with_subscriber(capture.clone(), || {
        tracking::metric("latency").better(better).record(3.0);
    });
    assert_eq!(metrics(&capture.records())[0].better(), Some(Better::Lower));
}

#[test]
fn scoped_subscriber_wins_over_current_task() {
    let (outer, inner) = (Capture::new(), Capture::new());
    with_subscriber(outer.clone(), || {
        let _task = tracking::task("outer").entered();
        with_subscriber(inner.clone(), || {
            let _child = tracking::task("inner").entered();
        });
    });
    assert_eq!(started(&inner.records())[0].name(), "inner");
    assert_eq!(started(&outer.records()).len(), 1);
}

#[test]
fn default_guard_restores_previous() {
    let (first, second) = (Capture::new(), Capture::new());
    let _first = set_default(first.clone());
    let second_guard = set_default(second.clone());
    tracking::task("second").start();
    drop(second_guard);
    tracking::task("first").start();
    assert_eq!(started(&second.records())[0].name(), "second");
    assert_eq!(started(&first.records())[0].name(), "first");
}

/// Starts a task and records a metric for every record it receives.
struct Reporting(Mutex<Vec<String>>);

impl Subscriber for Reporting {
    fn on_record(&self, record: &Record) {
        let task = tracking::task("inside").start();
        tracking::metric("inside").record(1.0);
        let mut seen = self.0.lock().unwrap();
        seen.push(format!(
            "{:?} {}",
            record.task().is_some(),
            task.is_disabled()
        ));
    }
}

#[test]
fn subscriber_does_not_receive_its_own_records() {
    let reporting = Arc::new(Reporting(Mutex::new(Vec::new())));
    with_subscriber(Arc::clone(&reporting), || {
        tracking::task("outside").start();
    });
    let seen = reporting.0.lock().unwrap().clone();
    assert_eq!(seen, ["true true", "true true"]);
}

#[test]
fn tuple_subscriber() {
    let (first, second) = (Capture::new(), Capture::new());
    let disabled: Option<Capture> = None;
    with_subscriber((first.clone(), second.clone(), disabled), || {
        let _task = tracking::task("task").entered();
        tracking::metric("latency").record(0.5);
        tracking::output("binary", "app").record();
    });
    assert_eq!(first.records().len(), 4);
    assert_eq!(second.records().len(), 4);
}
