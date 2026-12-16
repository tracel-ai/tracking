//! Tests of `#[instrument]` and `IteratorExt`.

mod common;

use common::{block_on, named, outcome, started};
use std::future::{self, Future};
use std::num::ParseIntError;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::Duration;
use tracking::event::{Direction, Event, Metric, Outcome, TaskKind};
use tracking::subscriber::Capture;
use tracking::{IteratorExt, Progress, Task, TaskId, Value, with_subscriber};

fn metrics(events: &[Event]) -> Vec<Metric> {
    let metrics = events.iter().filter_map(|event| match event {
        Event::Metric(metric) => Some(metric.clone()),
        _ => None,
    });
    metrics.collect()
}

fn failed(reason: &str) -> Option<Outcome> {
    Some(Outcome::Failed {
        reason: reason.to_owned(),
    })
}

#[tracking::instrument]
fn leaf() -> Option<TaskId> {
    Task::current().id()
}

#[tracking::instrument]
fn branch() -> Option<TaskId> {
    leaf()
}

#[test]
fn nests_under_caller() {
    let capture = Capture::new();
    let current = with_subscriber(capture.clone(), || {
        let _job = tracking::task("job").entered();
        branch()
    });
    let views = started(&capture.events());
    let job = named(&views, "job");
    let branch = named(&views, "branch");
    let leaf = named(&views, "leaf");
    assert_eq!(branch.parent(), Some(job.id()));
    assert_eq!(leaf.parent(), Some(branch.id()));
    assert_eq!(current, Some(leaf.id()));
}

#[tracking::instrument(
    name = "epoch",
    fields(index, path, label = name.as_str()),
    total = items.len(),
    unit = "items"
)]
fn epoch(index: u64, path: &Path, name: String, items: &[u32]) -> String {
    for _ in items {
        tracking::inc(1);
    }
    name
}

#[test]
fn fields_and_total() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        epoch(2, Path::new("data"), "first".to_owned(), &[1, 2, 3]);
    });
    let view = started(&capture.events()).pop().unwrap();
    assert_eq!(view.name(), "epoch");
    assert_eq!(view.unit(), Some("items"));
    let fields: Vec<_> = view
        .fields()
        .iter()
        .map(|field| (&*field.name, field.value.clone()))
        .collect();
    let expected = [
        ("index", Value::U64(2)),
        ("path", Value::from("data")),
        ("label", Value::from("first")),
    ];
    assert_eq!(fields, expected);
    let done = Progress {
        done: 3,
        total: Some(3),
    };
    assert_eq!(view.progress(), done);
}

static EVALUATED: AtomicU32 = AtomicU32::new(0);

fn count() -> u32 {
    EVALUATED.fetch_add(1, Ordering::Relaxed)
}

#[tracking::instrument(fields(n = count()), total = count())]
fn counted() {}

#[test]
fn fields_skipped_without_subscriber() {
    counted();
    assert_eq!(EVALUATED.load(Ordering::Relaxed), 0);
    with_subscriber(Capture::new(), counted);
    assert_eq!(EVALUATED.load(Ordering::Relaxed), 2);
}

#[tracking::instrument]
fn parse(text: &str) -> Result<u32, ParseIntError> {
    if text.is_empty() {
        return Ok(0);
    }
    let number = text.parse()?;
    Ok(number)
}

#[test]
fn err_fails_task() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        assert_eq!(parse("12"), Ok(12));
        assert_eq!(parse(""), Ok(0));
        assert!(parse("x").is_err());
    });
    let events = capture.events();
    let outcomes: Vec<_> = started(&events)
        .iter()
        .map(|view| outcome(&events, view.id()))
        .collect();
    let expected = [
        Some(Outcome::Succeeded),
        Some(Outcome::Succeeded),
        failed("invalid digit found in string"),
    ];
    assert_eq!(outcomes, expected);
}

type Checked<T> = Result<T, String>;

#[tracking::instrument]
fn alias() -> Checked<()> {
    Err("unchecked".to_owned())
}

#[tracking::instrument(err)]
fn alias_with_err() -> Checked<()> {
    Err("checked".to_owned())
}

#[tracking::instrument(err = false)]
fn expected_err() -> Result<(), String> {
    Err("expected".to_owned())
}

#[test]
fn err_option() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let _ = alias();
        let _ = alias_with_err();
        let _ = expected_err();
    });
    let events = capture.events();
    let views = started(&events);
    let outcome = |name| outcome(&events, named(&views, name).id());
    assert_eq!(outcome("alias"), Some(Outcome::Succeeded));
    assert_eq!(outcome("alias_with_err"), failed("checked"));
    assert_eq!(outcome("expected_err"), Some(Outcome::Succeeded));
}

#[tracking::instrument(ret(metric = "accuracy", higher_is_better))]
fn evaluate() -> f64 {
    0.75
}

#[tracking::instrument(measure, ret(metric = "time", unit = "s", lower_is_better))]
fn bench() -> Duration {
    Duration::from_millis(1500)
}

#[tracking::instrument(ret(metric = "count"))]
fn count_lines(text: &str) -> Result<usize, String> {
    if text.is_empty() {
        return Err("empty".to_owned());
    }
    Ok(text.lines().count())
}

#[test]
fn ret_records_metric() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        evaluate();
        bench();
        let _ = count_lines("a\nb");
        let _ = count_lines("");
    });
    let events = capture.events();
    let views = started(&events);
    let metrics = metrics(&events);
    let recorded: Vec<_> = metrics
        .iter()
        .map(|metric| (&*metric.name, metric.value, metric.direction))
        .collect();
    let expected = [
        ("accuracy", 0.75, Some(Direction::HigherIsBetter)),
        ("time", 1.5, Some(Direction::LowerIsBetter)),
        ("count", 2.0, None),
    ];
    assert_eq!(recorded, expected);
    assert_eq!(metrics[0].task, Some(views[0].id()));
    assert_eq!(metrics[1].unit.as_deref(), Some("s"));
    assert_eq!(views[1].kind(), TaskKind::Measure);
    assert_eq!(outcome(&events, views[3].id()), failed("empty"));
}

#[tracking::instrument(parent = job)]
fn work(job: &Task) {}

#[test]
fn parent_option() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let job = tracking::task("job").start();
        let _other = tracking::task("other").entered();
        work(&job);
    });
    let views = started(&capture.events());
    let job = named(&views, "job").id();
    assert_eq!(named(&views, "work").parent(), Some(job));
}

struct Counter {
    id: u32,
    value: u32,
}

impl Counter {
    #[tracking::instrument(fields(id = self.id))]
    fn add(&mut self, delta: u32) -> Result<&mut u32, String> {
        if delta == 0 {
            return Err("nothing to add".to_owned());
        }
        self.value += delta;
        Ok(&mut self.value)
    }

    #[tracking::instrument(err)]
    fn evens(&self) -> Result<impl Iterator<Item = u32>, String> {
        if self.value > 100 {
            return Err("too many".to_owned());
        }
        Ok((0..self.value).filter(|n| n % 2 == 0))
    }
}

#[test]
fn methods() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let mut counter = Counter { id: 7, value: 1 };
        *counter.add(2).unwrap() += 1;
        assert_eq!(counter.value, 4);
        assert_eq!(counter.evens().unwrap().count(), 2);
    });
    let events = capture.events();
    let views = started(&events);
    assert_eq!(views[0].fields()[0].value, Value::U64(7));
    assert_eq!(outcome(&events, views[1].id()), Some(Outcome::Succeeded));
}

#[tracking::instrument(fields(n))]
async fn fetch(n: u32) -> Result<u32, ParseIntError> {
    let text = future::ready(n.to_string()).await;
    let parsed: u32 = text.parse()?;
    let _inner = tracking::task("inner").entered();
    if parsed == 0 {
        "".parse::<u32>()?;
    }
    Ok(parsed)
}

#[tracking::instrument(fields(url))]
async fn download(url: String) -> usize {
    future::ready(url).await.len()
}

#[tracking::instrument]
async fn fetch_twice() -> u32 {
    fetch(1).await.unwrap() + fetch(2).await.unwrap()
}

#[test]
fn async_fn() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let _job = tracking::task("job").entered();
        assert_eq!(block_on(fetch_twice()), 3);
        assert!(block_on(fetch(0)).is_err());
        assert_eq!(block_on(download("data".to_owned())), 4);
    });
    let events = capture.events();
    let views = started(&events);
    let job = named(&views, "job").id();
    let twice = named(&views, "fetch_twice").id();
    assert_eq!(named(&views, "fetch_twice").parent(), Some(job));
    let fetches: Vec<_> = views.iter().filter(|view| view.name() == "fetch").collect();
    assert_eq!(fetches[0].parent(), Some(twice));
    assert_eq!(fetches[2].parent(), Some(job));
    assert_eq!(named(&views, "inner").parent(), Some(fetches[0].id()));
    let reason = "cannot parse integer from empty string";
    assert_eq!(outcome(&events, fetches[2].id()), failed(reason));
    let url = &named(&views, "download").fields()[0];
    assert_eq!(url.value, Value::from("data"));
}

/// Waits once, then finishes.
struct YieldOnce(bool);

impl Future for YieldOnce {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            return Poll::Ready(());
        }
        self.0 = true;
        Poll::Pending
    }
}

#[tracking::instrument]
async fn slow() {
    YieldOnce(false).await;
}

#[tracking::instrument]
async fn explode() {
    panic!("boom");
}

#[test]
fn dropped_future() {
    let capture = Capture::new();
    let mut cx = Context::from_waker(Waker::noop());
    with_subscriber(capture.clone(), || {
        let mut slow = Box::pin(slow());
        assert!(slow.as_mut().poll(&mut cx).is_pending());
        drop(slow);
        let mut explode = Box::pin(explode());
        let polled = panic::catch_unwind(AssertUnwindSafe(|| explode.as_mut().poll(&mut cx)));
        assert!(polled.is_err());
        drop(explode);
    });
    let events = capture.events();
    let views = started(&events);
    let outcome = |name| outcome(&events, named(&views, name).id());
    assert_eq!(outcome("slow"), Some(Outcome::Cancelled));
    assert_eq!(outcome("explode"), Some(Outcome::Panicked));
}

#[test]
fn iterator() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        for n in (0..4).track("loop") {
            let _item = tracking::task!("item", n = n).entered();
        }
    });
    let views = started(&capture.events());
    let looped = named(&views, "loop");
    let done = Progress {
        done: 4,
        total: Some(4),
    };
    assert_eq!(looped.progress(), done);
    let items = views.iter().filter(|view| view.name() == "item");
    assert!(items.clone().all(|item| item.parent() == Some(looped.id())));
    assert_eq!(items.count(), 4);
    assert!(looped.is_finished());
}

#[test]
fn iterator_counts_finished_items() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        for n in ["a", "b", "c"].iter().track("loop") {
            if *n == "b" {
                break;
            }
        }
        let even = (0..10).filter(|n| n % 2 == 0);
        let even = even.track_with(tracking::task("even").total(5));
        assert_eq!(even.task().progress().total, Some(5));
        assert_eq!(even.sum::<u32>(), 20);
    });
    let views = started(&capture.events());
    let looped = named(&views, "loop");
    assert_eq!(looped.progress().done, 1);
    assert_eq!(named(&views, "even").progress().done, 5);
    assert!(Task::current().is_none());
}
