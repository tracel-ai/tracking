//! A fake job: training with nested epochs, an autotune spread over two threads, a measured
//! region, and a child process whose tasks nest under the task that started it.
//!
//! ```text
//! cargo run -p tracking-jsonl --example job
//! TRACKING_REPORT=report.jsonl cargo run -p tracking-jsonl --example job
//! cargo run -p tracking-jsonl --example print report.jsonl
//! ```
//!
//! Set `TRACKING_DEMO_SPEED=10` to run it ten times faster.

use std::process::Command;
use std::time::{Duration, Instant};
use std::{env, fs, io, thread};
use tracking_jsonl::JsonlSubscriber;
use tracking_term::TerminalSubscriber;

const CHILD_ARG: &str = "--child";
const SHARDS: u64 = 8;

fn main() -> io::Result<()> {
    let child = env::args().any(|arg| arg == CHILD_ARG);
    let (jsonl, _guard) = JsonlSubscriber::from_env("TRACKING_REPORT")?.unzip();
    // Only the parent draws in the terminal.
    let terminal = (!child).then(TerminalSubscriber::stderr);
    tracking::set_global_subscriber((terminal, jsonl)).unwrap();

    if child { write_shards() } else { job() }
}

fn job() -> io::Result<()> {
    let _job = tracking::task!("job", demo = "tracking").entered();
    train(3, 40);
    autotune_matmul();
    benchmark(4096);
    export()
}

#[tracking::instrument(fields(backend = "cuda", epochs), total = epochs)]
fn train(epochs: u64, batches: u64) {
    for epoch in 0..epochs {
        train_epoch(epoch, batches);
        tracking::inc(1);
    }
}

#[tracking::instrument(
    name = "epoch",
    fields(index = epoch),
    total = batches,
    ret(metric = "val_accuracy", higher_is_better)
)]
fn train_epoch(epoch: u64, batches: u64) -> f64 {
    for batch in 0..batches {
        pause(25);
        let step = epoch * batches + batch + 1;
        let loss = 2.0 / (1.0 + step as f64 / 20.0);
        tracking::point("loss").step(step).record(loss);
        tracking::inc(1);
    }
    0.7 + 0.08 * epoch as f64
}

fn autotune_matmul() {
    let candidates = ["tile8", "tile16", "tile32", "tile64", "vec4", "vec8"];
    let autotune = tracking::task!("autotune", op = "matmul")
        .total(candidates.len() as u64)
        .start();
    thread::scope(|scope| {
        for chunk in candidates.chunks(3) {
            let autotune = autotune.clone();
            scope.spawn(move || {
                for (i, name) in chunk.iter().enumerate() {
                    let _ = autotune.in_scope(|| candidate(name, i));
                    autotune.inc(1);
                }
            });
        }
    });
}

#[tracking::instrument(fields(name), ret(metric = "time", unit = "ms", lower_is_better))]
fn candidate(name: &str, index: usize) -> Result<f64, String> {
    pause(300);
    if name == "tile64" {
        return Err("not enough shared memory".to_owned());
    }
    Ok(1.2 + index as f64 * 0.4)
}

#[tracking::instrument(
    name = "matmul",
    measure,
    fields(size),
    ret(metric = "throughput", unit = "TFLOP/s", higher_is_better)
)]
fn benchmark(size: u64) -> f64 {
    let start = Instant::now();
    pause(1200);
    let flops = 2.0 * (size as f64).powi(3);
    flops / start.elapsed().as_secs_f64() / 1e12
}

fn export() -> io::Result<()> {
    let export = tracking::task("export").entered();
    let mut command = Command::new(env::current_exe()?);
    command.arg(CHILD_ARG);
    export.propagate(&mut command);
    let status = command.status()?;
    if !status.success() {
        export.fail(format!("child exited with {status}"));
    }
    Ok(())
}

#[tracking::instrument(name = "write-shards", fields(format = "safetensors"), total = SHARDS)]
fn write_shards() -> io::Result<()> {
    for _ in 0..SHARDS {
        pause(150);
        tracking::inc(1);
    }
    let path = env::temp_dir().join("tracking-demo-model.safetensors");
    fs::write(&path, b"not a real model")?;
    tracking::artifact(path);
    Ok(())
}

fn pause(millis: u64) {
    let speed = env::var("TRACKING_DEMO_SPEED")
        .ok()
        .and_then(|speed| speed.parse().ok());
    let speed: u64 = speed.filter(|&speed| speed > 0).unwrap_or(1);
    thread::sleep(Duration::from_millis(millis / speed));
}
