//! Tests of writing reports.

use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;
use tracking::with_subscriber;
use tracking_jsonl::format::{Better, Outcome, TaskKind};
use tracking_jsonl::{JsonlSubscriber, Report};

/// Longer than the writer's sample interval.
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
        let train = tracking::task!("train", backend = "cuda")
            .total(3)
            .entered();
        for epoch in 0..3u64 {
            let _epoch = tracking::task!("epoch", index = epoch).entered();
            tracking::point("loss")
                .step(epoch)
                .record(1.0 / (epoch + 1) as f64);
            train.inc(1);
        }
        tracking::metric("accuracy").higher_is_better().record(0.9);
        tracking::artifact("model.bin");
    });
    guard.flush();

    let report = Report::read(&file.0).unwrap();
    let train = report.roots().next().unwrap();
    assert_eq!(train.name, "train");
    assert_eq!(train.fields["backend"].to_string(), "cuda");
    let progress = train.progress.as_ref().unwrap();
    assert_eq!((progress.done, progress.total), (3, Some(3)));
    assert_eq!(
        train.metric("accuracy").and_then(|metric| metric.better),
        Some(Better::Higher)
    );
    assert_eq!(train.artifacts[0].path, "model.bin");
    assert_eq!(
        train.end.as_ref().map(|end| end.outcome),
        Some(Outcome::Succeeded)
    );
    let epochs: Vec<&str> = report
        .children(train)
        .map(|task| task.name.as_str())
        .collect();
    assert_eq!(epochs, ["epoch"; 3]);
    let points: usize = report.children(train).map(|task| task.points.len()).sum();
    assert_eq!(points, 3);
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
    guard.flush();

    let report = Report::read(&file.0).unwrap();
    let download = report.roots().next().unwrap();
    assert_eq!(download.unit.as_deref(), Some("B"));
    let progress = download.progress.as_ref().unwrap();
    assert_eq!(progress.message.as_deref(), Some("shard 1 of 4"));
    assert!(
        report
            .to_string()
            .contains("1.0 KiB/4.0 KiB  · shard 1 of 4")
    );
}

#[test]
fn quiet_while_measuring() {
    let file = TempReport::new("measure");
    let (jsonl, guard) = JsonlSubscriber::append(&file.0).unwrap();
    with_subscriber(jsonl, || {
        let region = tracking::measure!("matmul", size = 4096u64).entered();
        tracking::metric("tflops").unit("TFLOP/s").record(41.5);
        thread::sleep(WRITER_PERIOD_PASSED);
        assert_eq!(file.text(), "");
        drop(region);
    });
    drop(guard);

    let report = Report::read(&file.0).unwrap();
    let region = report.roots().next().unwrap();
    assert_eq!(region.kind, TaskKind::Measure);
    assert_eq!(
        region.metric("tflops").map(|metric| metric.value),
        Some(41.5)
    );
    assert!(region.end.is_some());
}

#[test]
fn progress_while_running() {
    let file = TempReport::new("progress");
    let (jsonl, _guard) = JsonlSubscriber::append(&file.0).unwrap();
    with_subscriber(jsonl, || {
        let task = tracking::task("download").total(10).entered();
        task.inc(4);
        thread::sleep(WRITER_PERIOD_PASSED);
        let report = Report::parse(&file.text());
        let download = report.roots().next().unwrap();
        assert!(download.end.is_none());
        assert_eq!(
            download.progress.as_ref().map(|progress| progress.done),
            Some(4)
        );
    });
}

#[test]
fn from_env_unset() {
    let made = JsonlSubscriber::from_env("TRACKING_JSONL_TEST_UNSET").unwrap();
    assert!(made.is_none());
}
