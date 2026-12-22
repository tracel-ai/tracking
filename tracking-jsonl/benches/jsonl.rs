//! Benchmarks of `tracking-jsonl`: the cost on the caller's thread of reporting to the
//! subscriber, flushing, writing and reading lines, and reading and printing a report.

#![allow(missing_docs)]

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use std::fs;
use std::hint::black_box;
use std::path::PathBuf;
use std::time::Duration;
use tracking_jsonl::format::{Better, Line, MetricLine, TaskStartLine};
use tracking_jsonl::{JsonlSubscriber, Report};

struct TempFile(PathBuf);

impl TempFile {
    fn new(label: &str) -> TempFile {
        let name = format!("tracking-bench-{}-{label}.jsonl", std::process::id());
        let path = std::env::temp_dir().join(name);
        let _ = fs::remove_file(&path);
        TempFile(path)
    }

    fn truncate(&self) {
        let _ = fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&self.0);
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Generates a realistic hierarchical JSONL report with `groups * children` leaf tasks.
fn generate_report_jsonl(groups: usize, children_per_group: usize, out_of_order: bool) -> String {
    let mut lines = Vec::with_capacity(groups * (children_per_group * 4 + 4) + 4);
    lines.push(
        r#"{"type":"process","version":1,"origin":"3e56eb84a1c0d27f","pid":4120,"cwd":"/work","time":1764770000.0}"#
            .to_owned(),
    );
    lines.push(
        r#"{"type":"task_start","task":"3e56eb84a1c0d27f.1","name":"pipeline","attributes":{"env":"bench","version":"1.0"},"time":1764770000.01}"#
            .to_owned(),
    );
    let mut next_id = 2u64;
    let mut time = 1764770000.02f64;

    for g in 0..groups {
        let group_id = next_id;
        next_id += 1;
        let group_start = format!(
            r#"{{"type":"task_start","task":"3e56eb84a1c0d27f.{group_id}","parent":"3e56eb84a1c0d27f.1","name":"stage","attributes":{{"index":{g},"kind":"import"}},"time":{time:.6}}}"#
        );
        if !out_of_order {
            lines.push(group_start.clone());
        }
        for c in 0..children_per_group {
            let child_id = next_id;
            next_id += 1;
            time += 0.001;
            lines.push(format!(
                r#"{{"type":"task_start","task":"3e56eb84a1c0d27f.{child_id}","parent":"3e56eb84a1c0d27f.{group_id}","name":"shard","attributes":{{"shard":{c},"file":"part_{c}.parquet","compressed":true}},"unit":"rows","time":{time:.6}}}"#
            ));
            lines.push(format!(
                r#"{{"type":"task_update","task":"3e56eb84a1c0d27f.{child_id}","done":1000,"total":1000,"time":{:.6}}}"#,
                time + 0.0002
            ));
            lines.push(format!(
                r#"{{"type":"metric","task":"3e56eb84a1c0d27f.{child_id}","name":"throughput","value":{:.2},"unit":"rows/s","better":"higher","attributes":{{"shard":{c}}},"time":{:.6}}}"#,
                45_000.0 + (c as f64) * 12.5,
                time + 0.0004
            ));
            if c % 5 == 0 {
                lines.push(format!(
                    r#"{{"type":"event","task":"3e56eb84a1c0d27f.{child_id}","name":"skipped_row","attributes":{{"line":{c}}},"time":{:.6}}}"#,
                    time + 0.0005
                ));
            }
            lines.push(format!(
                r#"{{"type":"task_end","task":"3e56eb84a1c0d27f.{child_id}","outcome":"succeeded","duration":0.001,"time":{:.6}}}"#,
                time + 0.0008
            ));
        }
        if out_of_order {
            lines.push(group_start);
        }
        lines.push(format!(
            r#"{{"type":"output","task":"3e56eb84a1c0d27f.{group_id}","name":"table","value":"stage_{g}","time":{:.6}}}"#,
            time + 0.0009
        ));
        lines.push(format!(
            r#"{{"type":"task_end","task":"3e56eb84a1c0d27f.{group_id}","outcome":"succeeded","duration":0.05,"time":{:.6}}}"#,
            time + 0.001
        ));
    }
    lines.push(format!(
        r#"{{"type":"task_end","task":"3e56eb84a1c0d27f.1","outcome":"succeeded","duration":1.0,"time":{:.6}}}"#,
        time + 0.01
    ));
    lines.join("\n")
}

fn bench_subscriber(c: &mut Criterion) {
    let mut group = c.benchmark_group("jsonl_subscriber");
    const BATCH: u64 = 100;
    group.throughput(Throughput::Elements(BATCH));

    // The file is flushed and emptied between batches, so it stays small.
    group.bench_function("emit_100_metrics_auto_flush", |b| {
        let file = TempFile::new("auto-metrics");
        let (jsonl, guard) = JsonlSubscriber::builder()
            .flush_every(Duration::from_secs(60))
            .append(&file.0)
            .unwrap();
        tracking::with_subscriber(jsonl, || {
            let task = tracking::task("train").entered();
            b.iter_batched(
                || {
                    guard.flush().unwrap();
                    file.truncate();
                },
                |()| {
                    for step in 0..BATCH {
                        task.metric("loss")
                            .attr("step", black_box(step))
                            .record(black_box(0.5));
                    }
                },
                BatchSize::SmallInput,
            );
            drop(task);
        });
        drop(guard);
    });

    group.bench_function("emit_100_metrics_manual_flush", |b| {
        let file = TempFile::new("manual-metrics");
        let (jsonl, guard) = JsonlSubscriber::builder()
            .flush_manually()
            .append(&file.0)
            .unwrap();
        tracking::with_subscriber(jsonl, || {
            let task = tracking::task("train").entered();
            b.iter_batched(
                || {
                    guard.flush().unwrap();
                    file.truncate();
                },
                |()| {
                    for step in 0..BATCH {
                        task.metric("loss")
                            .attr("step", black_box(step))
                            .record(black_box(0.5));
                    }
                },
                BatchSize::SmallInput,
            );
            drop(task);
        });
        drop(guard);
    });

    group.bench_function("emit_100_tasks_auto_flush", |b| {
        let file = TempFile::new("auto-tasks");
        let (jsonl, guard) = JsonlSubscriber::builder()
            .flush_every(Duration::from_secs(60))
            .append(&file.0)
            .unwrap();
        tracking::with_subscriber(jsonl, || {
            let _root = tracking::task("root").entered();
            b.iter_batched(
                || {
                    guard.flush().unwrap();
                    file.truncate();
                },
                |()| {
                    for i in 0..BATCH {
                        let task = tracking::task!("shard", index = black_box(i)).start();
                        black_box(task);
                    }
                },
                BatchSize::SmallInput,
            );
        });
        drop(guard);
    });

    group.finish();

    let mut flush_group = c.benchmark_group("jsonl_flush");
    flush_group.throughput(Throughput::Elements(1000));

    flush_group.bench_function("flush_1000_records", |b| {
        let file = TempFile::new("flush-1000");
        let (jsonl, guard) = JsonlSubscriber::builder()
            .flush_manually()
            .append(&file.0)
            .unwrap();
        tracking::with_subscriber(jsonl, || {
            let root = tracking::task("root").entered();
            guard.flush().unwrap();
            b.iter_batched(
                || {
                    file.truncate();
                    for i in 0..250u64 {
                        let child = tracking::task!("shard", index = i, split = "train").start();
                        child
                            .metric("throughput")
                            .unit("rows/s")
                            .higher_is_better()
                            .record(48_000.0);
                        child.event("checkpoint").attr("step", i).record();
                    }
                },
                |()| {
                    guard.flush().unwrap();
                },
                BatchSize::SmallInput,
            );
            drop(root);
        });
        drop(guard);
    });

    flush_group.finish();
}

fn bench_format(c: &mut Criterion) {
    let mut group = c.benchmark_group("jsonl_format");

    let metric_json = r#"{"type":"metric","task":"3e56eb84a1c0d27f.42","name":"rows_per_second","value":48123.5,"unit":"rows/s","better":"higher","attributes":{"file":"orders.csv","shard":7},"time":1764770001.25}"#;
    let metric_line: Line = metric_json.parse().unwrap();
    assert!(matches!(
        &metric_line,
        Line::Metric(MetricLine {
            better: Some(Better::Higher),
            ..
        })
    ));

    let start_json = r#"{"type":"task_start","task":"3e56eb84a1c0d27f.42","parent":"3e56eb84a1c0d27f.1","name":"import","attributes":{"database":"analytics","batch":500,"upsert":true,"columns":["id","email","created_at"],"retry":{"max":3,"backoff_ms":250}},"unit":"rows","time":1764770000.13}"#;
    let start_line: Line = start_json.parse().unwrap();
    assert!(matches!(&start_line, Line::TaskStart(TaskStartLine { .. })));

    group.bench_function("serialize_metric_line", |b| {
        b.iter(|| black_box(black_box(&metric_line).to_string()));
    });

    group.bench_function("parse_metric_line", |b| {
        b.iter(|| black_box(black_box(metric_json).parse::<Line>().unwrap()));
    });

    group.bench_function("serialize_task_start_line", |b| {
        b.iter(|| black_box(black_box(&start_line).to_string()));
    });

    group.bench_function("parse_task_start_line", |b| {
        b.iter(|| black_box(black_box(start_json).parse::<Line>().unwrap()));
    });

    group.finish();
}

fn bench_report(c: &mut Criterion) {
    let in_order = generate_report_jsonl(20, 50, false);
    let out_of_order = generate_report_jsonl(20, 50, true);
    let parsed: Report = in_order.parse().unwrap();
    assert_eq!(parsed.skipped(), 0);
    assert_eq!(parsed.len(), 1 + 20 + 20 * 50);

    let mut parse_group = c.benchmark_group("jsonl_report_parse");
    parse_group.throughput(Throughput::Bytes(in_order.len() as u64));

    parse_group.bench_function("in_order_1k_tasks", |b| {
        b.iter(|| black_box(black_box(in_order.as_str()).parse::<Report>().unwrap()));
    });

    parse_group.bench_function("out_of_order_1k_tasks", |b| {
        b.iter(|| black_box(black_box(out_of_order.as_str()).parse::<Report>().unwrap()));
    });

    parse_group.finish();

    let mut render_group = c.benchmark_group("jsonl_report_render");
    render_group.throughput(Throughput::Elements(parsed.len() as u64));

    render_group.bench_function("display_1k_tasks", |b| {
        b.iter(|| black_box(black_box(&parsed).to_string()));
    });

    render_group.finish();
}

criterion_group!(benches, bench_subscriber, bench_format, bench_report);
criterion_main!(benches);
