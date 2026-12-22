# tracking

[![crates.io](https://img.shields.io/crates/v/tracking.svg)](https://crates.io/crates/tracking)
[![docs.rs](https://img.shields.io/docsrs/tracking)](https://docs.rs/tracking)
[![CI](https://github.com/tracel-ai/tracking/actions/workflows/ci.yml/badge.svg)](https://github.com/tracel-ai/tracking/actions/workflows/ci.yml)

Report what a program is doing as a tree of tasks: their progress, the numbers measured
while they run, what happened along the way, what they produced, and how they ended.

```rust
#[tracking::instrument(attrs(database), total = files.len())]
fn import(database: &str, files: &[&str]) -> Result<(), Error> {
    for file in files {
        import_file(database, file)?;
        tracking::inc(1);
    }
    tracking::output("tables", files.len()).record();
    Ok(())
}

#[tracking::instrument(name = "file", attrs(name = file), ret(metric = "rows_per_second", higher_is_better))]
fn import_file(database: &str, file: &str) -> Result<f64, Error> {
    let start = Instant::now();
    let mut rows = 0;
    for row in read_rows(file)? {
        match row {
            Ok(row) => rows += insert(database, row)?,
            Err(bad) => tracking::event("skipped_row").attr("line", bad.line).record(),
        }
    }
    Ok(rows as f64 / start.elapsed().as_secs_f64())
}
```

Each call to `import` and `import_file` is a task, and the files nest under the import.
A task fails if its function returns `Err`, and the value `import_file` returns is
recorded as a metric.

Libraries report through `tracking`, and the program decides where the reports go by
installing a subscriber, like with `log` or `tracing`. If no subscriber is installed,
nothing is recorded, and attribute values are not even converted.

```rust
use tracking_jsonl::JsonlSubscriber;
use tracking_term::TerminalSubscriber;

let (jsonl, _guard) = JsonlSubscriber::from_env()?.unzip();
tracking::set_global_subscriber((TerminalSubscriber::stderr(), jsonl))?;
```

This program shows its tasks in the terminal, and also writes them to a file when the
`TRACKING_REPORT` environment variable holds a path.

## Installation

A library only needs `tracking`. A program also needs a subscriber, or several:

```toml
[dependencies]
tracking = "0.2"
tracking-term = "0.2"  # shows the tasks in the terminal
tracking-jsonl = "0.2" # writes them to a file, and reads it back
```

The `macros` feature of `tracking`, on by default, provides `#[tracking::instrument]`. The
`serde` feature turns any `Serialize` type into an attribute.

The crates need Rust 1.85 or later.

## The model

| | |
| --- | --- |
| Task | A unit of work: a build, a download, a migration, a test, a deploy. Tasks nest, within a process and across processes. |
| Attributes | What a task is: its inputs and settings. Named values that can be numbers, strings, booleans, lists or maps, nested like JSON. |
| Progress | Steps done out of a total, in a unit like bytes or rows, and a message with the latest status. |
| Metric | A number measured while a task runs, with a unit, whether higher or lower is better, and attributes. A metric recorded several times is a series. |
| Event | Something that happened along the way, like a retry or a skipped row, with attributes. |
| Output | Something a task produced: a file, a URL, an id, a version. It has a name, a value of any kind, and attributes. |
| Outcome | How a task ended: succeeded, failed with a reason, panicked or cancelled, and how long it took by a monotonic clock. |

## Crates

| Crate | |
| --- | --- |
| [`tracking`](https://docs.rs/tracking) | The API for reporting. Programs and libraries depend on this. |
| [`tracking-core`](https://docs.rs/tracking-core) | The task handle, the records, attribute values and the `Subscriber` trait. Subscribers depend on this. |
| [`tracking-macros`](https://docs.rs/tracking-macros) | The `#[instrument]` attribute. `tracking` re-exports it. |
| [`tracking-term`](https://docs.rs/tracking-term) | Shows the tree in the terminal, from this process or from the reports of others. |
| [`tracking-jsonl`](https://docs.rs/tracking-jsonl) | Writes the tree to a JSON Lines file and reads it back. See [FORMAT.md](https://github.com/tracel-ai/tracking/blob/main/FORMAT.md). |

`tracking` re-exports `tracking-core`, the same way `tracing` re-exports `tracing-core`. The
global subscriber and the current task live in `tracking-core`, so two versions of `tracking` in
one build still report to the same place, as long as they use the same minor version of
`tracking-core`.

## Functions

`#[tracking::instrument]` runs a function inside a task named after it.

- `attrs(arg, key = expr)` records arguments or expressions as attributes.
- `total = expr` sets the number of steps, and `tracking::inc(n)` advances it.
  `unit = "..."` sets their unit, like `"B"` for bytes.
- `ret(output = "...")` records the return value as an output, and
  `ret(metric = "...")` records it as a metric. For a `Result`, the `Ok` value is
  recorded.
- `name = "..."` renames the task, and `parent = task` picks its parent.
- `result = false` stops `Err` from failing the task. `ret` still records only the `Ok`
  value.

A function that returns a `Result` fails its task when it returns `Err`, with the error's
`Display` output, or its `Debug` output if it has no `Display`. In a generic function, the
bounds on the error type decide which. An `async fn` starts its task when it's first
polled, and its task is cancelled if the future is dropped first.

## Tasks

Each thread has a current task, and a new task's parent is the current task. Besides
`#[instrument]`, tasks can be started with a builder. `entered()` starts a task and makes
it current until it's dropped. `start()` starts it without making it current.

```rust
let deploy = tracking::task("deploy")
    .attr("service", "api")
    .attr("rollout", tracking::attrs! { strategy: "canary", steps: [10, 50, 100] })
    .total(3)
    .entered();
deploy.set_message("waiting for health checks");
tracking::output("revision", "api-00042").record();
```

`tracking::task!("shard", index, bucket = "s3://exports")` is a shorter way to add
attributes, and `tracking::task!("shard", parent = upload, index)` also sets the parent.
With the `serde` feature, `tracking::value::serde(&config)` turns any `Serialize` type into
an attribute.

A `Task` is a cheap handle that can be cloned and sent to other threads:

- On another thread, `task.in_scope(|| ...)` or `task.enter()` continues the tree.
- In async code, `future.in_task(task)` makes the task current while the future runs. It comes
  from the `tracking::TrackFuture` trait.
- For a child process, `task.propagate(&mut command)` sets `TRACKING_PARENT`. In a report
  written by both processes, the child's tasks appear under `task`.

A task ends when its last handle is dropped. It panicked if the thread was panicking,
failed if `fail(reason)` was called, was cancelled if `cancel()` was called, and succeeded
otherwise.

A loop can run inside a task, with a step for each item:

```rust
use tracking::TrackIterator;

for shard in shards.iter().track("write-shards") {
    write(shard)?;
}
```

Progress is kept in atomics, and subscribers read it when they need it, so calling `inc`
in a hot loop is cheap. On the caller's thread, `JsonlSubscriber` only sends on a channel, and
writes the file on a thread of its own. To keep even that out of timed code,
`JsonlSubscriber::builder().flush_manually()` writes only when told to. `TerminalSubscriber`
redraws the open tasks on a thread of its own too, but prints the final tree of a top-level task
on the thread that ends it.

## In the terminal

While tasks run, `TerminalSubscriber` draws them at the bottom of the terminal, and each redraw
erases what else was written there since the last one. Keep a clone of the subscriber, and print
through `suspend`:

```rust
let terminal = TerminalSubscriber::stderr();
tracking::set_global_subscriber(terminal.clone())?;

terminal.suspend(|| println!("reading users.csv"));
```

## Reports

A report is a file with one JSON object per line. `Report` reads it back:

```rust
let report = tracking_jsonl::Report::read("report.jsonl")?;
for task in report.tasks() {
    if let Some(latency) = task.metric("latency") {
        println!("{}: {}", task.name, latency.value);
    }
}
print!("{report}");
```

Printing it draws the same tree as the terminal, with every event and output. The guard returned
with the subscriber writes what is left when it is dropped, and `guard.flush()` returns any error
met while writing.

## Example

In a clone of the repository:

```sh
cargo run -p tracking-term --example import
TRACKING_REPORT=report.jsonl cargo run -p tracking-jsonl --example job
cargo run -p tracking-jsonl --example print report.jsonl
```

```text
release version=1.4.0  ✓ 7.71s
├─ build  ✓ 1.61s  2/2
│  ├─ compile target=x86_64-linux  ✓ 1.61s  40/40 crates
│  │    → binary target/x86_64-linux/release/app
│  └─ compile target=aarch64-linux  ✓ 1.61s  40/40 crates
│       → binary target/aarch64-linux/release/app
├─ test  ✓ 3.56s  3/3
│  ├─ suite name=unit  ✓ 1.00s  120/120
│  ├─ suite name=integration  ✓ 1.16s  24/24
│  └─ suite name=e2e  ✓ 1.40s  6/6
│       ! retry case=login_flow reason=timed out
├─ package format=tar.gz  ✓ 0.40s
│    → archive /tmp/app-1.4.0.tar.gz
├─ smoke-bench requests=200  ✓ 0.80s
│    = p99_latency=41 ms ↓
│    = throughput=2350 req/s ↑
└─ upload  ✓ 1.31s
   ├─ push registry=primary  ✓ 0.96s  18.0 MiB/18.0 MiB
   │    → url https://primary.example.com/releases/app-1.4.0.tar.gz
   └─ push registry=backup  ✗ 0.36s (connection reset)  5.6 MiB/18.0 MiB
```

`upload` runs in a child process.

## Experiment tracking

A training run fits the same model: the run is a task, its hyperparameters are
attributes, a curve is a metric recorded with a `step` attribute, a checkpoint is an
event or an output, and the trained model is an output.

```rust
let _run = tracking::task("train")
    .attr("optimizer", tracking::attrs! { name: "adamw", lr: 3e-4 })
    .entered();
for step in 0..steps {
    let loss = train_step()?;
    tracking::metric("loss").attr("step", step).lower_is_better().record(loss);
}
tracking::output("model", Path::new("model.safetensors")).record();
```

## Writing a subscriber

Depend on `tracking-core` and implement `Subscriber`:

```rust
use tracking_core::Subscriber;
use tracking_core::record::Record;

struct Printer;

impl Subscriber for Printer {
    fn on_record(&self, record: &Record) {
        match record {
            Record::TaskStart(task) => eprintln!("started {} {}", task.name(), task.attributes()),
            Record::Output(output) => eprintln!("{} = {}", output.name(), output.value()),
            _ => {}
        }
    }
}
```

`on_record` runs on the thread that made the record, so do slow work on another thread.
Records made inside `on_record` are dropped, so a subscriber can call code that reports.
To read progress, keep the `TaskView` from `Record::TaskStart` and call `progress()` on it.

## Compared to tracing

`tracing` is for diagnostics: spans and events with levels, mostly read as logs. `tracking` is
for work and its results: progress with totals, measurements with units and a direction,
events, outputs and outcomes, stored so a program or a person can read them back.
`tracking` has no log lines of its own: a task's message is only its latest status.

A program can use both. They don't know of each other: a `tracing` span is not a task, and a
`tracing` event doesn't say which task it came from.

## Versions

[CHANGELOG.md](https://github.com/tracel-ai/tracking/blob/main/CHANGELOG.md)
lists the changes of each release. Until 1.0, a new minor version, like 0.3, may break the API,
and a patch version doesn't. Version 1 of the report format stays readable by later versions.

[CONTRIBUTING.md](https://github.com/tracel-ai/tracking/blob/main/CONTRIBUTING.md)
covers the repository tasks, CI and releases.

## License

Apache-2.0 or MIT, at your option.
