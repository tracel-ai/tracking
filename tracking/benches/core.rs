//! Benchmarks of `tracking` with a global subscriber that does nothing, so they measure the
//! library and not a subscriber.

#![allow(missing_docs)]

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use std::hint::black_box;
use std::sync::{Arc, Barrier, OnceLock};
use std::thread;
use tracking::record::Record;
use tracking::{Attributes, Subscriber, Task, TrackIterator};

#[cfg(feature = "macros")]
use std::future::Future;
#[cfg(feature = "macros")]
use std::pin::Pin;
#[cfg(feature = "macros")]
use std::task::{Context, Poll, Waker};

struct Noop;

impl Subscriber for Noop {
    fn on_record(&self, record: &Record) {
        black_box(record);
    }
}

fn ensure_global_noop() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        let _ = tracking::set_global_subscriber(Noop);
    });
}

#[cfg(feature = "macros")]
#[tracking::instrument]
fn instrumented_bare(x: u64) -> u64 {
    black_box(x).wrapping_add(1)
}

#[cfg(feature = "macros")]
#[tracking::instrument(attrs(x, tag), ret(metric = "val"))]
fn instrumented_result(x: u64, tag: &str, fail: bool) -> Result<u64, &'static str> {
    if black_box(fail) {
        return Err("failed");
    }
    Ok(black_box(x).wrapping_add(tag.len() as u64))
}

#[cfg(feature = "macros")]
struct YieldN(usize);

#[cfg(feature = "macros")]
impl Future for YieldN {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        if self.0 == 0 {
            Poll::Ready(())
        } else {
            self.0 -= 1;
            Poll::Pending
        }
    }
}

#[cfg(feature = "macros")]
#[tracking::instrument]
async fn instrumented_async(yields: usize) -> usize {
    YieldN(yields).await;
    yields
}

#[cfg(feature = "macros")]
fn poll_to_completion<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let mut cx = Context::from_waker(Waker::noop());
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
            return output;
        }
    }
}

fn bench_task_lifecycle(c: &mut Criterion) {
    ensure_global_noop();
    let mut group = c.benchmark_group("task_lifecycle");

    group.bench_function("start_drop_bare", |b| {
        b.iter(|| {
            let task = tracking::task("work").start();
            black_box(task);
        });
    });

    group.bench_function("entered_drop_bare", |b| {
        b.iter(|| {
            let task = tracking::task("work").entered();
            drop(black_box(task));
        });
    });

    group.bench_function("entered_nested_depth_8", |b| {
        let mut guards = Vec::with_capacity(8);
        for _ in 0..8 {
            guards.push(tracking::task("level").entered());
        }
        b.iter(|| {
            let leaf = tracking::task("leaf").entered();
            drop(black_box(leaf));
        });
        drop(guards);
    });

    group.bench_function("entered_with_4_attrs", |b| {
        let mut index = 0u64;
        b.iter(|| {
            index = index.wrapping_add(1);
            let task = tracking::task!(
                "shard",
                index = black_box(index),
                bucket = black_box("s3://exports"),
                rows = black_box(12_000u64),
                cached = black_box(true),
            )
            .total(100)
            .entered();
            drop(black_box(task));
        });
    });

    group.bench_function("enter_exit_existing", |b| {
        let task = tracking::task("work").start();
        b.iter(|| {
            let guard = task.enter();
            drop(black_box(guard));
        });
    });

    group.bench_function("child_of_explicit", |b| {
        let parent = tracking::task("parent").start();
        let _other = tracking::task("other").entered();
        b.iter(|| {
            let child = tracking::task("child").child_of(&parent).start();
            black_box(child);
        });
    });

    group.bench_function("scoped_subscriber_start_drop", |b| {
        tracking::with_subscriber(Noop, || {
            b.iter(|| {
                let task = tracking::task("work").start();
                black_box(task);
            });
        });
    });

    group.finish();
}

fn bench_progress(c: &mut Criterion) {
    ensure_global_noop();
    let mut group = c.benchmark_group("progress");
    group.throughput(Throughput::Elements(1000));

    group.bench_function("task_inc_1000", |b| {
        let task = tracking::task("work").total(1000).start();
        b.iter(|| {
            for _ in 0..1000 {
                task.inc(black_box(1));
            }
        });
    });

    group.bench_function("current_inc_1000", |b| {
        let _task = tracking::task("work").total(1000).entered();
        b.iter(|| {
            for _ in 0..1000 {
                tracking::inc(black_box(1));
            }
        });
    });

    group.bench_function("iter_track_1000", |b| {
        b.iter_batched(
            || 0..black_box(1000u64),
            |range| black_box(range.track("loop").sum::<u64>()),
            BatchSize::SmallInput,
        );
    });

    group.finish();

    let mut updates = c.benchmark_group("task_updates");

    updates.bench_function("set_message_static", |b| {
        let task = tracking::task("work").start();
        b.iter(|| {
            task.set_message(black_box("compiling crate 12 of 40"));
        });
    });

    updates.bench_function("set_attr_update", |b| {
        let task = tracking::task("work").attr("best", 0u64).start();
        let mut best = 0u64;
        b.iter(|| {
            best = best.wrapping_add(1);
            task.set_attr("best", black_box(best));
        });
    });

    updates.finish();
}

fn bench_records(c: &mut Criterion) {
    ensure_global_noop();
    let mut group = c.benchmark_group("records");
    let task = tracking::task("train").entered();

    group.bench_function("metric_handle_bare", |b| {
        b.iter(|| {
            task.metric("loss").record(black_box(0.5));
        });
    });

    group.bench_function("metric_current_bare", |b| {
        b.iter(|| {
            tracking::metric("loss").record(black_box(0.5));
        });
    });

    group.bench_function("metric_current_with_attrs", |b| {
        let mut step = 0u64;
        b.iter(|| {
            step = step.wrapping_add(1);
            tracking::metric("loss")
                .unit("nats")
                .lower_is_better()
                .attr("step", black_box(step))
                .attr("split", black_box("train"))
                .record(black_box(0.5));
        });
    });

    group.bench_function("event_current_with_attrs", |b| {
        b.iter(|| {
            tracking::event("retry")
                .attr("attempt", black_box(2u64))
                .attr("reason", black_box("timeout"))
                .record();
        });
    });

    group.bench_function("output_current_with_attrs", |b| {
        b.iter(|| {
            tracking::output("artifact", black_box("target/release/app"))
                .attr("size", black_box(4096u64))
                .record();
        });
    });

    drop(task);
    group.finish();
}

fn bench_attributes(c: &mut Criterion) {
    ensure_global_noop();
    let mut group = c.benchmark_group("attributes");

    const KEYS_32: [&str; 32] = [
        "k00", "k01", "k02", "k03", "k04", "k05", "k06", "k07", "k08", "k09", "k10", "k11", "k12",
        "k13", "k14", "k15", "k16", "k17", "k18", "k19", "k20", "k21", "k22", "k23", "k24", "k25",
        "k26", "k27", "k28", "k29", "k30", "k31",
    ];

    group.bench_function("insert_8_unique", |b| {
        b.iter(|| {
            let mut attrs = Attributes::new();
            for (i, &key) in KEYS_32[..8].iter().enumerate() {
                attrs.insert(key, black_box(i as u64));
            }
            black_box(attrs)
        });
    });

    group.bench_function("insert_32_unique", |b| {
        b.iter(|| {
            let mut attrs = Attributes::new();
            for (i, &key) in KEYS_32.iter().enumerate() {
                attrs.insert(key, black_box(i as u64));
            }
            black_box(attrs)
        });
    });

    group.bench_function("overwrite_in_8", |b| {
        let mut attrs = Attributes::new();
        for (i, &key) in KEYS_32[..8].iter().enumerate() {
            attrs.insert(key, i as u64);
        }
        let mut v = 0u64;
        b.iter(|| {
            v = v.wrapping_add(1);
            attrs.insert("k07", black_box(v));
        });
    });

    group.bench_function("get_in_8", |b| {
        let mut attrs = Attributes::new();
        for (i, &key) in KEYS_32[..8].iter().enumerate() {
            attrs.insert(key, i as u64);
        }
        b.iter(|| {
            black_box(attrs.get(black_box("k07")));
        });
    });

    group.bench_function("nested_attrs_macro", |b| {
        b.iter(|| {
            let attrs = tracking::attrs! {
                strategy: black_box("canary"),
                lr: black_box(3e-4f64),
                steps: [10u64, 50, 100],
                active: true,
            };
            black_box(attrs)
        });
    });

    #[cfg(feature = "serde")]
    group.bench_function("serde_struct_to_value", |b| {
        #[derive(serde::Serialize)]
        struct Config {
            model: &'static str,
            lr: f64,
            batch_size: usize,
            layers: [u32; 4],
            mixed_precision: bool,
        }
        let config = Config {
            model: "resnet50",
            lr: 3e-4,
            batch_size: 256,
            layers: [64, 128, 256, 512],
            mixed_precision: true,
        };
        b.iter(|| black_box(tracking::value::serde(black_box(&config))));
    });

    group.finish();
}

#[cfg(feature = "macros")]
fn bench_instrumentation(c: &mut Criterion) {
    ensure_global_noop();
    let mut group = c.benchmark_group("instrumentation");

    group.bench_function("sync_fn_bare", |b| {
        let mut i = 0u64;
        b.iter(|| {
            i = i.wrapping_add(1);
            black_box(instrumented_bare(black_box(i)));
        });
    });

    group.bench_function("sync_fn_result_ok", |b| {
        let mut i = 0u64;
        b.iter(|| {
            i = i.wrapping_add(1);
            let _ = black_box(instrumented_result(black_box(i), "shard", false));
        });
    });

    group.bench_function("sync_fn_result_err", |b| {
        let mut i = 0u64;
        b.iter(|| {
            i = i.wrapping_add(1);
            let _ = black_box(instrumented_result(black_box(i), "shard", true));
        });
    });

    group.bench_function("async_fn_ready", |b| {
        b.iter(|| black_box(poll_to_completion(instrumented_async(0))));
    });

    group.bench_function("async_fn_10_polls", |b| {
        b.iter(|| black_box(poll_to_completion(instrumented_async(10))));
    });

    group.finish();
}

fn bench_contention(c: &mut Criterion) {
    ensure_global_noop();
    const THREADS: usize = 4;
    const OPS_PER_THREAD: u64 = 1000;

    let mut group = c.benchmark_group("contention_4_threads");
    group.throughput(Throughput::Elements(THREADS as u64 * OPS_PER_THREAD));

    group.bench_function("task_start_drop", |b| {
        b.iter(|| {
            let barrier = Arc::new(Barrier::new(THREADS));
            thread::scope(|scope| {
                for _ in 0..THREADS {
                    let barrier = Arc::clone(&barrier);
                    scope.spawn(move || {
                        barrier.wait();
                        for _ in 0..OPS_PER_THREAD {
                            let task = tracking::task("worker").start();
                            black_box(task);
                        }
                    });
                }
            });
        });
    });

    group.bench_function("metric_record", |b| {
        b.iter(|| {
            let barrier = Arc::new(Barrier::new(THREADS));
            thread::scope(|scope| {
                for _ in 0..THREADS {
                    let barrier = Arc::clone(&barrier);
                    scope.spawn(move || {
                        let task = tracking::task("worker").start();
                        barrier.wait();
                        for i in 0..OPS_PER_THREAD {
                            task.metric("loss").record(black_box(i as f64));
                        }
                    });
                }
            });
        });
    });

    group.bench_function("inc_shared_task", |b| {
        let shared = tracking::task("shared")
            .total(THREADS as u64 * OPS_PER_THREAD)
            .start();
        b.iter(|| {
            let barrier = Arc::new(Barrier::new(THREADS));
            thread::scope(|scope| {
                for _ in 0..THREADS {
                    let barrier = Arc::clone(&barrier);
                    let task: Task = shared.clone();
                    scope.spawn(move || {
                        barrier.wait();
                        for _ in 0..OPS_PER_THREAD {
                            task.inc(black_box(1));
                        }
                    });
                }
            });
        });
    });

    group.finish();
}

#[cfg(feature = "macros")]
criterion_group!(
    benches,
    bench_task_lifecycle,
    bench_progress,
    bench_records,
    bench_attributes,
    bench_instrumentation,
    bench_contention,
);

#[cfg(not(feature = "macros"))]
criterion_group!(
    benches,
    bench_task_lifecycle,
    bench_progress,
    bench_records,
    bench_attributes,
    bench_contention,
);

criterion_main!(benches);
