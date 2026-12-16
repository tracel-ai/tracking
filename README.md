# tracking

Report progress, metrics and files from a program as a tree of tasks.

```rust
#[tracking::instrument(fields(backend = device.name()), total = epochs)]
fn train(device: &Device, data: &Dataset, epochs: u64) -> Result<Model, Error> {
    let mut model = Model::new(device);
    for _ in 0..epochs {
        for batch in data.batches() {
            let loss = model.step(batch)?;
            tracking::point("loss").record(loss);
        }
        evaluate(&model, data);
        tracking::inc(1);
    }
    Ok(model)
}

#[tracking::instrument(ret(metric = "accuracy", higher_is_better))]
fn evaluate(model: &Model, data: &Dataset) -> f64 {
    model.accuracy(data.validation())
}
```

Each call to `train` and `evaluate` is a task, and `evaluate` nests under `train`. `train`
fails if it returns `Err`, and the value `evaluate` returns is recorded as a metric.

Libraries report through `tracking`, and the program decides where the reports go by
installing a subscriber, like with `log` or `tracing`. If no subscriber is installed,
nothing is recorded.

```rust
let (jsonl, _guard) = JsonlSubscriber::from_env("TRACKING_REPORT")?.unzip();
tracking::set_global_subscriber((TerminalSubscriber::stderr(), jsonl))?;
```

## Crates

| Crate | |
| --- | --- |
| [`tracking`](tracking) | The API for reporting. Programs and libraries depend on this. |
| [`tracking-core`](tracking-core) | The `Subscriber` trait, events and the task handle. Subscribers depend on this. |
| [`tracking-macros`](tracking-macros) | The `#[instrument]` attribute. `tracking` re-exports it. |
| [`tracking-term`](tracking-term) | Shows the tree in the terminal. |
| [`tracking-jsonl`](tracking-jsonl) | Writes the tree to a JSON Lines file and reads it back. See [FORMAT.md](FORMAT.md). |

`tracking` re-exports `tracking-core`, the same way `tracing` re-exports `tracing-core`. The
global subscriber and the current task live in `tracking-core`, so two versions of `tracking` in
one build still report to the same place, as long as they use the same `tracking-core`.

## Functions

`#[tracking::instrument]` runs a function inside a task named after it.

- `fields(arg, key = expr)` records arguments or expressions as fields.
- `total = expr` sets the number of steps, and `tracking::inc(n)` advances it.
- `ret(metric = "...")` records the return value as a metric. For a `Result`, the `Ok`
  value is recorded.
- `measure` marks a measured region, `name = "..."` renames the task, and
  `parent = task` picks its parent.

A function that returns a `Result` fails its task when it returns `Err`. An `async fn`
starts its task when it's first polled.

## Tasks

Each thread has a current task, and a new task's parent is the current task. Besides
`#[instrument]`, tasks can be started with a builder. `entered()` starts a task and makes
it current until it's dropped. `start()` starts it without making it current.

```rust
let train = tracking::task!("train", backend = "cuda").total(epochs).entered();
```

A `Task` is a cheap handle that can be cloned and sent to other threads:

- On another thread, `task.in_scope(|| ...)` or `task.enter()` continues the tree.
- In async code, `future.instrument(task)` makes the task current while the future runs.
- For a child process, `task.propagate(&mut command)` sets `TRACKING_PARENT`. In a report
  written by both processes, the child's tasks appear under `task`.

A task ends when its last handle is dropped. It fails if `fail(reason)` was called, panics
if the thread was panicking, and succeeds otherwise.

A loop can run inside a task, with a step for each item:

```rust
use tracking::IteratorExt;

for shard in shards.iter().track("write-shards") {
    write(shard)?;
}
```

Progress is kept in atomics, and subscribers read it when they need it. Calling `inc` in a
hot loop is cheap.

`tracking::measure` starts a task for code being timed. Subscribers don't draw or write
anything until it ends.

## Example

```sh
cargo run -p tracking-jsonl --example job
TRACKING_REPORT=report.jsonl cargo run -p tracking-jsonl --example job
cargo run -p tracking-jsonl --example print report.jsonl
```

```text
job demo=tracking  ✓ 9.84s
├─ train backend=cuda epochs=3  ✓ 3.12s  3/3
│  ├─ epoch index=0  ✓ 1.03s  40/40
│  │    = val_accuracy 0.7 (higher is better)
│  │    ~ loss: 40 points, 1.9048 → 0.6667, steps 1 → 40
│  ...
├─ autotune op=matmul  ✓ 0.92s  6/6
│  ├─ candidate name=tile64  ✗ 0.30s (not enough shared memory)
│  ...
├─ matmul [measured] size=4096  ✓ 1.20s
│    = throughput 0.1145 TFLOP/s (higher is better)
└─ export  ✓ 1.31s
   └─ write-shards format=safetensors  ✓ 1.22s  8/8
        + /tmp/tracking-demo-model.safetensors
```

`write-shards` runs in a child process.

## Writing a subscriber

Depend on `tracking-core` and implement `Subscriber`:

```rust
use tracking_core::Subscriber;
use tracking_core::event::Event;

struct Printer;

impl Subscriber for Printer {
    fn on_event(&self, event: &Event) {
        match event {
            Event::Start(task) => eprintln!("started {}", task.name()),
            Event::Metric(metric) => eprintln!("{} = {}", metric.name, metric.value),
            _ => {}
        }
    }
}
```

`on_event` runs on the thread that reported the event, so do slow work on another thread.
To read progress, keep the `TaskView` from `Event::Start` and call `progress()` on it.

## Compared to tracing

`tracing` is for diagnostics: spans and events with levels, mostly read as logs. `tracking` is
for progress and results: totals, metrics with units and a direction, series and files,
stored so they can be compared between runs. A `tracing` layer that turns spans into tasks
could be added later.

## Status

Before 0.1. The API may still change.

## License

Apache-2.0 or MIT, at your option.
