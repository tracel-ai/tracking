//! A fake job: training with nested epochs, an autotune spread over two threads, a measured
//! region, and a child process whose tasks nest under the task that started it.
//!
//! ```text
//! cargo run -p tally-jsonl --example job
//! TALLY_REPORT=report.jsonl cargo run -p tally-jsonl --example job
//! cargo run -p tally-jsonl --example print report.jsonl
//! ```
//!
//! Set `TALLY_DEMO_SPEED=10` to run it ten times faster.

use std::process::Command;
use std::time::{Duration, Instant};
use std::{env, fs, io, thread};
use tally_jsonl::JsonlSubscriber;
use tally_term::TerminalSubscriber;

const CHILD_ARG: &str = "--child";

fn main() -> io::Result<()> {
    let child = env::args().any(|arg| arg == CHILD_ARG);
    let (jsonl, _guard) = JsonlSubscriber::from_env("TALLY_REPORT")?.unzip();
    // Only the parent draws in the terminal.
    let terminal = (!child).then(TerminalSubscriber::stderr);
    tally::set_global_subscriber((terminal, jsonl)).unwrap();

    if child { write_shards() } else { job() }
}

fn job() -> io::Result<()> {
    let _job = tally::task!("job", demo = "tally").entered();
    train();
    autotune_matmul();
    benchmark();
    export()
}

fn train() {
    let (epochs, batches) = (3, 40);
    let train = tally::task!("train", backend = "cuda", epochs = epochs)
        .total(epochs)
        .entered();
    let mut step = 0;
    for epoch in 0..epochs {
        let current = tally::task!("epoch", index = epoch)
            .total(batches)
            .entered();
        for _ in 0..batches {
            pause(25);
            step += 1;
            let loss = 2.0 / (1.0 + step as f64 / 20.0);
            tally::point("loss").step(step).record(loss);
            current.inc(1);
        }
        let accuracy = 0.7 + 0.08 * epoch as f64;
        tally::metric("val_accuracy")
            .higher_is_better()
            .record(accuracy);
        train.inc(1);
    }
}

fn autotune_matmul() {
    let candidates = ["tile8", "tile16", "tile32", "tile64", "vec4", "vec8"];
    let autotune = tally::task!("autotune", op = "matmul")
        .total(candidates.len() as u64)
        .start();
    thread::scope(|scope| {
        for chunk in candidates.chunks(3) {
            let autotune = autotune.clone();
            scope.spawn(move || autotune.in_scope(|| try_candidates(&autotune, chunk)));
        }
    });
}

fn try_candidates(autotune: &tally::Task, names: &[&'static str]) {
    for (i, &name) in names.iter().enumerate() {
        let candidate = tally::task!("candidate", name = name).entered();
        pause(300);
        if name == "tile64" {
            candidate.fail("not enough shared memory");
        } else {
            let millis = 1.2 + i as f64 * 0.4;
            candidate
                .metric("time")
                .unit("ms")
                .lower_is_better()
                .record(millis);
        }
        autotune.inc(1);
    }
}

fn benchmark() {
    let size = 4096u64;
    let matmul = tally::measure!("matmul", size = size).entered();
    let start = Instant::now();
    pause(1200);
    let flops = 2.0 * (size as f64).powi(3);
    let tflops = flops / start.elapsed().as_secs_f64() / 1e12;
    matmul
        .metric("throughput")
        .unit("TFLOP/s")
        .higher_is_better()
        .record(tflops);
}

fn export() -> io::Result<()> {
    let export = tally::task("export").entered();
    let mut command = Command::new(env::current_exe()?);
    command.arg(CHILD_ARG);
    export.propagate(&mut command);
    let status = command.status()?;
    if !status.success() {
        export.fail(format!("child exited with {status}"));
    }
    Ok(())
}

fn write_shards() -> io::Result<()> {
    let shards = 8;
    let write = tally::task!("write-shards", format = "safetensors")
        .total(shards)
        .entered();
    for _ in 0..shards {
        pause(150);
        write.inc(1);
    }
    let path = env::temp_dir().join("tally-demo-model.safetensors");
    fs::write(&path, b"not a real model")?;
    tally::artifact(path);
    Ok(())
}

fn pause(millis: u64) {
    let speed = env::var("TALLY_DEMO_SPEED")
        .ok()
        .and_then(|speed| speed.parse().ok());
    let speed: u64 = speed.filter(|&speed| speed > 0).unwrap_or(1);
    thread::sleep(Duration::from_millis(millis / speed));
}
