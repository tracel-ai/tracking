//! Tests of `#[instrument]` and `TrackIterator`.

#![cfg(feature = "macros")]

mod common;

use common::{attrs, block_on, failed, metrics, named, outcome, progress, started, string};
use std::future::{self, Future};
use std::num::ParseIntError;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::Duration;
use tracking::record::{Better, Outcome, Record};
use tracking::subscriber::Capture;
use tracking::{Task, TaskId, TrackIterator, Value, with_subscriber};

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
    let views = started(&capture.records());
    let job = named(&views, "job");
    let branch = named(&views, "branch");
    let leaf = named(&views, "leaf");
    assert_eq!(branch.parent(), Some(job.id()));
    assert_eq!(leaf.parent(), Some(branch.id()));
    assert_eq!(current, Some(leaf.id()));
}

#[tracking::instrument(
    name = "epoch",
    attrs(index, path, label = name.as_str(), sizes = [items.len(), 1]),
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
fn attrs_and_total() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        epoch(2, Path::new("data"), "first".to_owned(), &[1, 2, 3]);
    });
    let view = started(&capture.records()).pop().unwrap();
    assert_eq!(view.name(), "epoch");
    assert_eq!(view.unit(), Some("items"));
    let expected = vec![
        ("index".to_owned(), Value::U64(2)),
        ("path".to_owned(), string("data")),
        ("label".to_owned(), string("first")),
        (
            "sizes".to_owned(),
            Value::List(vec![Value::U64(3), Value::U64(1)]),
        ),
    ];
    assert_eq!(attrs(&view), expected);
    assert_eq!(progress(view.progress()), (3, Some(3)));
}

static EVALUATED: AtomicU32 = AtomicU32::new(0);

fn count() -> u32 {
    EVALUATED.fetch_add(1, Ordering::Relaxed)
}

#[tracking::instrument(attrs(n = count()), total = count())]
fn counted() {}

#[test]
fn attrs_skipped_without_subscriber() {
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
    let records = capture.records();
    let outcomes: Vec<_> = started(&records)
        .iter()
        .map(|view| outcome(&records, view.id()))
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

#[tracking::instrument(result)]
fn alias_with_result() -> Checked<()> {
    Err("checked".to_owned())
}

#[tracking::instrument(result = false)]
fn expected_err() -> Result<(), String> {
    Err("expected".to_owned())
}

#[test]
fn result_option() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let _ = alias();
        let _ = alias_with_result();
        let _ = expected_err();
    });
    let records = capture.records();
    let views = started(&records);
    let outcome = |name| outcome(&records, named(&views, name).id());
    assert_eq!(outcome("alias"), Some(Outcome::Succeeded));
    assert_eq!(outcome("alias_with_result"), failed("checked"));
    assert_eq!(outcome("expected_err"), Some(Outcome::Succeeded));
}

#[tracking::instrument(ret(metric = "hit_rate", higher_is_better))]
fn evaluate() -> f64 {
    0.75
}

#[tracking::instrument(ret(metric = "time", unit = "s", lower_is_better))]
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
    let records = capture.records();
    let views = started(&records);
    let metrics = metrics(&records);
    let recorded: Vec<_> = metrics
        .iter()
        .map(|metric| (metric.name(), metric.value(), metric.better()))
        .collect();
    let expected = [
        ("hit_rate", 0.75, Some(Better::Higher)),
        ("time", 1.5, Some(Better::Lower)),
        ("count", 2.0, None),
    ];
    assert_eq!(recorded, expected);
    assert_eq!(metrics[0].task(), Some(views[0].id()));
    assert_eq!(metrics[1].unit(), Some("s"));
    assert_eq!(outcome(&records, views[3].id()), failed("empty"));
}

#[tracking::instrument(ret(metric = "time", unit = "ms"))]
fn bench_in_milliseconds() -> Duration {
    Duration::from_millis(1500)
}

#[test]
fn ret_converts_a_duration_to_its_unit() {
    let capture = Capture::new();

    with_subscriber(capture.clone(), bench_in_milliseconds);

    assert_eq!(metrics(&capture.records())[0].value(), 1500.0);
}

#[tracking::instrument(ret(output = "archive"))]
fn package(name: &str) -> Result<String, String> {
    match name {
        "" => Err("no name".to_owned()),
        name => Ok(format!("{name}.tar.gz")),
    }
}

#[test]
fn ret_records_output() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let _ = package("app");
        let _ = package("");
    });
    let outputs: Vec<(String, Value)> = capture
        .records()
        .iter()
        .filter_map(|record| match record {
            Record::Output(output) => Some((output.name().to_owned(), output.value().clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        outputs,
        [("archive".to_owned(), Value::String("app.tar.gz".into()))]
    );
}

#[tracking::instrument(result = false, ret(output = "archive"))]
fn package_or_skip(name: &str) -> Result<String, String> {
    match name {
        "" => Err("no name".to_owned()),
        name => Ok(format!("{name}.tar.gz")),
    }
}

#[test]
fn result_false_records_ok() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let _ = package_or_skip("app");
        let _ = package_or_skip("");
    });
    let records = capture.records();
    let outputs = records
        .iter()
        .filter(|record| matches!(record, Record::Output(_)))
        .count();
    let views = started(&records);
    assert_eq!(
        (outputs, outcome(&records, views[1].id())),
        (1, Some(Outcome::Succeeded))
    );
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
    let views = started(&capture.records());
    let job = named(&views, "job").id();
    assert_eq!(named(&views, "work").parent(), Some(job));
}

struct Counter {
    id: u32,
    value: u32,
}

impl Counter {
    #[tracking::instrument(attrs(id = self.id))]
    fn add(&mut self, delta: u32) -> Result<&mut u32, String> {
        if delta == 0 {
            return Err("nothing to add".to_owned());
        }
        self.value += delta;
        Ok(&mut self.value)
    }

    #[tracking::instrument(result)]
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
    let records = capture.records();
    let views = started(&records);
    assert_eq!(attrs(&views[0]), [("id".to_owned(), Value::U64(7))]);
    assert_eq!(outcome(&records, views[1].id()), Some(Outcome::Succeeded));
}

#[tracking::instrument(attrs(n))]
async fn fetch(n: u32) -> Result<u32, ParseIntError> {
    let text = future::ready(n.to_string()).await;
    let parsed: u32 = text.parse()?;
    let _inner = tracking::task("inner").entered();
    if parsed == 0 {
        "".parse::<u32>()?;
    }
    Ok(parsed)
}

#[tracking::instrument(attrs(url))]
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
    let records = capture.records();
    let views = started(&records);
    let job = named(&views, "job").id();
    let twice = named(&views, "fetch_twice").id();
    assert_eq!(named(&views, "fetch_twice").parent(), Some(job));
    let fetches: Vec<_> = views.iter().filter(|view| view.name() == "fetch").collect();
    assert_eq!(fetches[0].parent(), Some(twice));
    assert_eq!(fetches[2].parent(), Some(job));
    assert_eq!(named(&views, "inner").parent(), Some(fetches[0].id()));
    let reason = "cannot parse integer from empty string";
    assert_eq!(outcome(&records, fetches[2].id()), failed(reason));
    let url = named(&views, "download").attributes();
    assert_eq!(url.get("url"), Some(&string("data")));
}

#[async_trait::async_trait]
trait Store {
    async fn save(&self, key: &str) -> Result<usize, String>;
}

struct Disk {
    id: u32,
}

#[async_trait::async_trait]
impl Store for Disk {
    #[tracking::instrument(attrs(id = self.id, key), ret(metric = "written"))]
    async fn save(&self, key: &str) -> Result<usize, String> {
        YieldOnce(false).await;
        let _inner = tracking::task("inner").entered();
        match key {
            "" => Err("no key".to_owned()),
            key => Ok(key.len()),
        }
    }
}

#[test]
fn a_method_of_an_async_trait_runs_inside_its_task() {
    let capture = Capture::new();

    let _ = with_subscriber(capture.clone(), || block_on(Disk { id: 7 }.save("a")));

    let views = started(&capture.records());
    assert_eq!(views[1].parent(), Some(views[0].id()));
}

#[test]
fn a_method_of_an_async_trait_records_its_attributes() {
    let capture = Capture::new();

    let _ = with_subscriber(capture.clone(), || block_on(Disk { id: 7 }.save("a")));

    let save = &started(&capture.records())[0];
    assert_eq!(save.attributes().to_string(), "{id: 7, key: a}");
}

#[test]
fn a_method_of_an_async_trait_records_its_return_value() {
    let capture = Capture::new();

    let _ = with_subscriber(capture.clone(), || block_on(Disk { id: 7 }.save("abc")));

    assert_eq!(metrics(&capture.records())[0].value(), 3.0);
}

#[test]
fn a_method_of_an_async_trait_that_returns_err_fails_its_task() {
    let capture = Capture::new();

    let _ = with_subscriber(capture.clone(), || block_on(Disk { id: 7 }.save("")));

    let records = capture.records();
    let save = started(&records)[0].id();
    assert_eq!(outcome(&records, save), failed("no key"));
}

type Boxed<T> = Pin<Box<dyn Future<Output = T>>>;

#[tracking::instrument(result)]
fn boxed_alias() -> Boxed<Result<(), String>> {
    Box::pin(async move { Err("refused".to_owned()) })
}

#[test]
fn a_boxed_future_of_an_alias_fails_its_task_with_the_result_option() {
    let capture = Capture::new();

    let _ = with_subscriber(capture.clone(), || block_on(boxed_alias()));

    let records = capture.records();
    let boxed = started(&records)[0].id();
    assert_eq!(outcome(&records, boxed), failed("refused"));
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
    let records = capture.records();
    let views = started(&records);
    let outcome = |name| outcome(&records, named(&views, name).id());
    assert_eq!(outcome("slow"), Some(Outcome::Cancelled));
    assert_eq!(outcome("explode"), Some(Outcome::Panicked));
}

#[test]
fn iterator() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        for n in (0..4).track("loop") {
            let _item = tracking::task!("item", n).entered();
        }
    });
    let views = started(&capture.records());
    let looped = named(&views, "loop");
    assert_eq!(progress(looped.progress()), (4, Some(4)));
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
    let views = started(&capture.records());
    let looped = named(&views, "loop");
    assert_eq!(looped.progress().done, 1);
    assert_eq!(named(&views, "even").progress().done, 5);
    assert!(Task::current().is_disabled());
}

#[derive(Debug)]
struct DebugOnly;

struct Opaque;

#[tracking::instrument]
fn debug_error() -> Result<(), DebugOnly> {
    Err(DebugOnly)
}

#[tracking::instrument]
fn opaque_error() -> Result<(), Opaque> {
    Err(Opaque)
}

#[tracking::instrument]
fn generic_error<E>(error: E) -> Result<(), E> {
    Err(error)
}

#[test]
fn error_without_display() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || {
        let _ = debug_error();
        let _ = opaque_error();
        let _ = generic_error(());
    });
    let records = capture.records();
    let views = started(&records);
    let outcomes: Vec<_> = views
        .iter()
        .map(|view| outcome(&records, view.id()))
        .collect();
    let expected = [
        failed("DebugOnly"),
        failed("instrument::Opaque"),
        failed("()"),
    ];
    assert_eq!(outcomes, expected);
}

#[tracking::instrument(total = remaining)]
fn countdown(remaining: i64) {}

#[test]
fn negative_total_is_unknown() {
    let capture = Capture::new();
    with_subscriber(capture.clone(), || countdown(-3));
    let view = started(&capture.records()).pop().unwrap();
    assert_eq!(view.progress().total, None);
}
