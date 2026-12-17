//! Benchmarks of `tracking-term`: the tree the subscriber keeps while tasks run, and a tree
//! read from the lines of a report and printed.
//!
//! The subscriber writes to stderr. Run the benchmarks with stderr redirected, so no frame is
//! drawn. The top-level task of each subscriber benchmark stays open while it is measured,
//! so its tree is printed once, after the measurement.

#![allow(missing_docs)]

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use std::hint::black_box;
use std::io;
use tracking_term::{LiveTree, TerminalSubscriber};

fn bench_terminal_subscriber(c: &mut Criterion) {
    let mut group = c.benchmark_group("term_subscriber");

    group.throughput(Throughput::Elements(100));
    group.bench_function("100_children_under_root", |b| {
        tracking::with_subscriber(TerminalSubscriber::stderr(), || {
            let _root = tracking::task("job").entered();
            b.iter(|| {
                for index in 0..100u64 {
                    let child = tracking::task!("shard", index = black_box(index)).start();
                    black_box(child);
                }
            });
        });
    });

    group.throughput(Throughput::Elements(80));
    group.bench_function("deep_tree_4_levels", |b| {
        tracking::with_subscriber(TerminalSubscriber::stderr(), || {
            let _root = tracking::task("pipeline").entered();
            b.iter(|| {
                for stage in 0..2u64 {
                    let _stage = tracking::task!("stage", stage).entered();
                    for batch in 0..2u64 {
                        let _batch = tracking::task!("batch", batch).entered();
                        for item in 0..20u64 {
                            let leaf = tracking::task!("item", item = black_box(item)).start();
                            black_box(leaf);
                        }
                    }
                }
            });
        });
    });

    group.throughput(Throughput::Elements(100));
    group.bench_function("100_metric_updates", |b| {
        tracking::with_subscriber(TerminalSubscriber::stderr(), || {
            let task = tracking::task("train").entered();
            const NAMES: [&str; 4] = ["loss", "acc", "lr", "grad_norm"];
            b.iter(|| {
                for index in 0..100usize {
                    task.metric(NAMES[index % NAMES.len()])
                        .record(black_box(index as f64));
                }
            });
        });
    });

    group.throughput(Throughput::Elements(100));
    group.bench_function("100_events", |b| {
        tracking::with_subscriber(TerminalSubscriber::stderr(), || {
            let task = tracking::task("import").entered();
            b.iter(|| {
                for index in 0..100u64 {
                    task.event("skipped_row")
                        .attr("line", black_box(index))
                        .record();
                }
            });
        });
    });

    group.finish();
}

/// The lines of a report where task `a.<first>` runs 20 children that each record progress, a
/// metric, an event and an output, then ends.
fn report(first: u64) -> Vec<String> {
    let root = format!("a.{first}");
    let mut lines = vec![format!(
        r#"{{"type":"task_start","task":"{root}","name":"import","attributes":{{"database":"analytics"}},"unit":"B","time":0}}"#
    )];
    for index in 1..=20 {
        let child = format!("a.{}", first + index);
        lines.extend([
            format!(
                r#"{{"type":"task_start","task":"{child}","parent":"{root}","name":"file","attributes":{{"index":{index}}},"unit":"B","time":0}}"#
            ),
            format!(r#"{{"type":"task_update","task":"{child}","done":1024,"total":1024,"time":0}}"#),
            format!(
                r#"{{"type":"metric","task":"{child}","name":"throughput","value":120.5,"unit":"MB/s","better":"higher","time":0}}"#
            ),
            format!(r#"{{"type":"event","task":"{child}","name":"row","time":0}}"#),
            format!(
                r#"{{"type":"output","task":"{child}","name":"table","value":"users","time":0}}"#
            ),
            format!(r#"{{"type":"task_end","task":"{child}","outcome":"succeeded","time":1}}"#),
        ]);
    }
    lines.push(format!(
        r#"{{"type":"task_end","task":"{root}","outcome":"succeeded","time":1}}"#
    ));
    lines
}

fn bench_live_tree(c: &mut Criterion) {
    let mut group = c.benchmark_group("live_tree");

    group.throughput(Throughput::Elements(20));
    group.bench_function("final_tree_20_children", |b| {
        let tree = LiveTree::new(io::sink(), false);
        tree.push(
            "report",
            r#"{"type":"process","version":1,"origin":"a","pid":1,"time":0}"#,
        );
        let mut first = 0;
        b.iter_batched(
            || {
                first += 21;
                report(first)
            },
            |lines| {
                for line in &lines {
                    tree.push("report", line);
                }
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

criterion_group!(benches, bench_terminal_subscriber, bench_live_tree);
criterion_main!(benches);
