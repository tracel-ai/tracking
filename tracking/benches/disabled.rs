//! Overhead of `tracking` when no subscriber is installed.
//!
//! They have a binary of their own, where no other benchmark can install a subscriber.

#![allow(missing_docs)]

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use std::hint::black_box;
use tracking::{Task, TrackIterator};

#[cfg(feature = "macros")]
#[tracking::instrument(attrs(index, label))]
fn instrumented_work(index: u64, label: &str) -> u64 {
    black_box(index).wrapping_add(black_box(label.len() as u64))
}

#[cfg(feature = "macros")]
#[tracking::instrument(attrs(index), ret(metric = "result"))]
fn instrumented_result(index: u64) -> Result<u64, &'static str> {
    if black_box(index) == u64::MAX {
        return Err("max");
    }
    Ok(index.wrapping_add(1))
}

fn bench_disabled(c: &mut Criterion) {
    let mut group = c.benchmark_group("disabled");

    group.bench_function("task_start_drop", |b| {
        b.iter(|| {
            let task = tracking::task("work").start();
            black_box(task);
        });
    });

    group.bench_function("task_entered_drop", |b| {
        b.iter(|| {
            let task = tracking::task("work").entered();
            drop(black_box(task));
        });
    });

    group.bench_function("task_macro_with_attrs", |b| {
        let mut index = 0u64;
        b.iter(|| {
            index = index.wrapping_add(1);
            let task = tracking::task!(
                "shard",
                index = black_box(index),
                bucket = black_box("s3://exports"),
                size = black_box(4096u64),
            )
            .total(100)
            .entered();
            drop(black_box(task));
        });
    });

    group.bench_function("task_builder_with_attrs", |b| {
        let mut index = 0u64;
        b.iter(|| {
            index = index.wrapping_add(1);
            let task = tracking::task("shard")
                .attr("index", black_box(index))
                .attr("bucket", black_box("s3://exports"))
                .attr("size", black_box(4096u64))
                .total(100)
                .entered();
            drop(black_box(task));
        });
    });

    group.bench_function("inc_handle", |b| {
        let task = Task::none();
        b.iter(|| {
            task.inc(black_box(1));
        });
    });

    group.bench_function("inc_current", |b| {
        b.iter(|| {
            tracking::inc(black_box(1));
        });
    });

    group.bench_function("metric_record", |b| {
        let mut step = 0u64;
        b.iter(|| {
            step = step.wrapping_add(1);
            tracking::metric("latency")
                .unit("ms")
                .lower_is_better()
                .attr("step", black_box(step))
                .record(black_box(3.2));
        });
    });

    group.bench_function("event_record", |b| {
        b.iter(|| {
            tracking::event("retry")
                .attr("attempt", black_box(2u64))
                .attr("reason", black_box("timeout"))
                .record();
        });
    });

    group.bench_function("output_record", |b| {
        b.iter(|| {
            tracking::output("binary", black_box("target/release/app"))
                .attr("size", black_box(4096u64))
                .record();
        });
    });

    #[cfg(feature = "macros")]
    group.bench_function("instrument_fn", |b| {
        let mut i = 0u64;
        b.iter(|| {
            i = i.wrapping_add(1);
            black_box(instrumented_work(black_box(i), black_box("shard")));
        });
    });

    #[cfg(feature = "macros")]
    group.bench_function("instrument_result_ok", |b| {
        let mut i = 0u64;
        b.iter(|| {
            i = i.wrapping_add(1);
            let _ = black_box(instrumented_result(black_box(i)));
        });
    });

    group.finish();

    let mut iter_group = c.benchmark_group("disabled_iter");
    iter_group.throughput(Throughput::Elements(1000));

    iter_group.bench_function("raw_sum_1000", |b| {
        b.iter_batched(
            || 0..black_box(1000u64),
            |range| black_box(range.sum::<u64>()),
            BatchSize::SmallInput,
        );
    });

    iter_group.bench_function("tracked_sum_1000", |b| {
        b.iter_batched(
            || 0..black_box(1000u64),
            |range| black_box(range.track("loop").sum::<u64>()),
            BatchSize::SmallInput,
        );
    });

    iter_group.finish();
}

criterion_group!(benches, bench_disabled);
criterion_main!(benches);
