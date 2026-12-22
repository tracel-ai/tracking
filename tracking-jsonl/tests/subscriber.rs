//! Tests of writing reports.

use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;
use tracking::{Value, with_subscriber};
use tracking_jsonl::format::{Better, Line, Outcome};
use tracking_jsonl::{JsonlSubscriber, Report};

/// Longer than the writer's default flush interval.
const WRITER_PERIOD_PASSED: Duration = Duration::from_millis(800);

/// A report file, removed on drop.
struct TempReport(PathBuf);

impl TempReport {
    fn new(test: &str) -> TempReport {
        let name = format!("tracking-jsonl-{}-{test}.jsonl", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_file(&path);
        TempReport(path)
    }

    fn text(&self) -> String {
        fs::read_to_string(&self.0).unwrap_or_default()
    }

    fn report(&self) -> Report {
        Report::read(&self.0).unwrap()
    }
}

impl Drop for TempReport {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[test]
fn round_trip() {
    let file = TempReport::new("tree");
    let (jsonl, guard) = JsonlSubscriber::append(&file.0).unwrap();
    with_subscriber(jsonl, || {
        let options = tracking::attrs! { batch: 500, columns: ["id", "email"] };
        let import = tracking::task!("import", database = "analytics", options)
            .total(3)
            .entered();
        for index in 0..3u64 {
            let _file = tracking::task!("file", index).entered();
            tracking::metric("rows").record(1000.0 * (index + 1) as f64);
            import.inc(1);
        }
        tracking::metric("error_rate")
            .lower_is_better()
            .record(0.01);
        tracking::event("vacuum").attr("table", "users").record();
        tracking::output("table", "analytics.users")
            .attr("rows", 6000)
            .record();
    });
    guard.flush().unwrap();

    let report = file.report();
    let import = report.roots().next().unwrap();
    let options = import.attributes.get("options").map(Value::to_string);
    assert_eq!(
        options.as_deref(),
        Some("{batch: 500, columns: [id, email]}")
    );
    assert_eq!((import.done, import.total), (3, Some(3)));
    let better = import.metric("error_rate").and_then(|metric| metric.better);
    assert_eq!(better, Some(Better::Lower));
    assert_eq!(import.events[0].name, "vacuum");
    let table = &import.outputs[0];
    assert_eq!(
        (table.value.to_string(), table.attributes.get("rows")),
        ("analytics.users".to_owned(), Some(&Value::U64(6000)))
    );
    assert_eq!(
        import.end.as_ref().map(|end| end.outcome),
        Some(Outcome::Succeeded)
    );
    let rows: usize = report.children(import).map(|task| task.metrics.len()).sum();
    assert_eq!(rows, 3);
    assert_eq!(report.skipped(), 0);
}

#[test]
fn non_finite_values() {
    let file = TempReport::new("non-finite");
    let (jsonl, guard) = JsonlSubscriber::append(&file.0).unwrap();
    with_subscriber(jsonl, || {
        let _task = tracking::task("divide").attr("ratio", f64::NAN).entered();
        tracking::metric("ratio").record(f64::NAN);
        tracking::metric("ratio").record(f64::INFINITY);
        tracking::output("ratios", [1.0, f64::NAN]).record();
    });
    guard.flush().unwrap();

    let report = file.report();
    let task = report.roots().next().unwrap();
    let ratios: Vec<f64> = task.metrics.iter().map(|metric| metric.value).collect();
    assert!(ratios[0].is_nan());
    assert_eq!(ratios[1], f64::INFINITY);
    assert_eq!(task.outputs[0].value.to_string(), "[1, NaN]");
    assert_eq!(
        task.attributes.get("ratio"),
        Some(&Value::String("NaN".into()))
    );
    assert_eq!(report.skipped(), 0);
}

#[test]
fn unit_and_message() {
    let file = TempReport::new("unit");
    let (jsonl, guard) = JsonlSubscriber::append(&file.0).unwrap();
    with_subscriber(jsonl, || {
        let download = tracking::task("download").total(4096).unit("B").entered();
        download.inc(1024);
        download.set_message("shard 1 of 4");
    });
    guard.flush().unwrap();

    let report = file.report();
    let download = report.roots().next().unwrap();
    assert_eq!(download.unit.as_deref(), Some("B"));
    assert_eq!(download.message.as_deref(), Some("shard 1 of 4"));
    let text = report.to_string();
    assert!(text.contains("1.0 KiB/4.0 KiB  · shard 1 of 4"), "{text}");
}

#[test]
fn updated_attributes() {
    let file = TempReport::new("update");
    let (jsonl, guard) = JsonlSubscriber::append(&file.0).unwrap();
    with_subscriber(jsonl, || {
        let train = tracking::task("train")
            .attr("best", 0)
            .attr("model", "mlp")
            .entered();
        train.set_attr("best", 7);
    });
    guard.flush().unwrap();

    let train = file.report().tasks().next().unwrap().clone();
    let attributes: Vec<String> = train
        .attributes
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    assert_eq!(attributes, ["best=7", "model=mlp"]);
}

#[test]
fn flush_manually() {
    let file = TempReport::new("manual");
    let builder = JsonlSubscriber::builder().flush_manually();
    let (jsonl, guard) = builder.append(&file.0).unwrap();
    with_subscriber(jsonl, || {
        let _matmul = tracking::task("matmul").attr("size", 4096).entered();
        tracking::metric("throughput").unit("TFLOP/s").record(41.5);
        thread::sleep(WRITER_PERIOD_PASSED);
        assert_eq!(file.text(), "");
    });
    guard.flush().unwrap();

    let report = file.report();
    let matmul = report.roots().next().unwrap();
    assert_eq!(
        matmul.metric("throughput").map(|metric| metric.value),
        Some(41.5)
    );
    assert!(matmul.end.as_ref().and_then(|end| end.duration).is_some());
}

#[test]
fn progress_reset() {
    let file = TempReport::new("reset");
    let builder = JsonlSubscriber::builder().flush_manually();
    let (jsonl, guard) = builder.append(&file.0).unwrap();
    with_subscriber(jsonl, || {
        let task = tracking::task("retry").entered();
        task.inc(5);
        guard.flush().unwrap();
        task.set_done(0);
    });
    drop(guard);

    let report = file.report();
    assert_eq!(report.roots().next().unwrap().done, 0);
}

#[test]
fn progress_while_running() {
    let file = TempReport::new("progress");
    let (jsonl, _guard) = JsonlSubscriber::append(&file.0).unwrap();
    with_subscriber(jsonl, || {
        let task = tracking::task("download").total(10).entered();
        task.inc(4);
        thread::sleep(WRITER_PERIOD_PASSED);
        let report: Report = file.text().parse().unwrap();
        let download = report.roots().next().unwrap();
        assert!(download.end.is_none());
        assert_eq!(download.done, 4);
    });
}

#[test]
fn the_last_progress_has_the_time_of_the_end() {
    let file = TempReport::new("last-progress");
    let (jsonl, guard) = JsonlSubscriber::append(&file.0).unwrap();
    with_subscriber(jsonl, || {
        tracking::task("load").entered().inc(1);
    });
    drop(guard);

    let text = file.text();
    let times: Vec<f64> = text
        .lines()
        .filter_map(|line| match line.parse().unwrap() {
            Line::TaskUpdate(update) => Some(update.time),
            Line::TaskEnd(end) => Some(end.time),
            _ => None,
        })
        .collect();
    assert_eq!(times[0], times[1]);
}

#[cfg(target_os = "linux")]
#[test]
fn flush_returns_the_error_of_a_full_disk() {
    let (jsonl, guard) = JsonlSubscriber::append("/dev/full").unwrap();
    with_subscriber(jsonl, || tracking::metric("rows").record(1.0));

    let flushed = guard.flush();

    assert_eq!(flushed.unwrap_err().kind(), std::io::ErrorKind::StorageFull);
}
