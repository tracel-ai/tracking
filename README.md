# tally

Report progress, metrics and files from a program as a tree of tasks.

```rust
let train = tally::task!("train", backend = "cuda").total(epochs).entered();
for epoch in 0..epochs {
    let _epoch = tally::task!("epoch", index = epoch).entered();
    for (step, loss) in run_epoch(epoch) {
        tally::point("loss").step(step).record(loss);
    }
    tally::metric("val_accuracy").higher_is_better().record(accuracy);
    train.inc(1);
}
```

Libraries report through `tally`, and the program decides where the reports go by
installing a subscriber, like with `log` or `tracing`. If no subscriber is installed,
nothing is recorded.

```rust
let (jsonl, _guard) = JsonlSubscriber::from_env("TALLY_REPORT")?.unzip();
tally::set_global_subscriber((TerminalSubscriber::stderr(), jsonl))?;
```

## Crates

| Crate | |
| --- | --- |
| [`tally`](tally) | The API for reporting. Programs and libraries depend on this. |
| [`tally-core`](tally-core) | The `Subscriber` trait, events and the task handle. Subscribers depend on this. |
| [`tally-term`](tally-term) | Shows the tree in the terminal. |
| [`tally-jsonl`](tally-jsonl) | Writes the tree to a JSON Lines file and reads it back. See [FORMAT.md](FORMAT.md). |

`tally` re-exports `tally-core`, the same way `tracing` re-exports `tracing-core`. The
global subscriber and the current task live in `tally-core`, so two versions of `tally` in
one build still report to the same place, as long as they use the same `tally-core`.

## Tasks

Each thread has a current task, and a new task's parent is the current task. `entered()`
starts a task and makes it current until it's dropped. `start()` starts it without making
it current.

A `Task` is a cheap handle that can be cloned and sent to other threads:

- On another thread, `task.in_scope(|| ...)` or `task.enter()` continues the tree.
- In async code, `future.instrument(task)` makes the task current while the future runs.
- For a child process, `task.propagate(&mut command)` sets `TALLY_PARENT`. In a report
  written by both processes, the child's tasks appear under `task`.

A task ends when its last handle is dropped. It fails if `fail(reason)` was called, panics
if the thread was panicking, and succeeds otherwise.

Progress is kept in atomics, and subscribers read it when they need it. Calling `inc` in a
hot loop is cheap.

`tally::measure` starts a task for code being timed. Subscribers don't draw or write
anything until it ends.

## Example

```sh
cargo run -p tally-jsonl --example job
TALLY_REPORT=report.jsonl cargo run -p tally-jsonl --example job
cargo run -p tally-jsonl --example print report.jsonl
```

```text
job demo=tally  ✓ 9.84s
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
        + /tmp/tally-demo-model.safetensors
```

`write-shards` runs in a child process.

## Writing a subscriber

Depend on `tally-core` and implement `Subscriber`:

```rust
use tally_core::Subscriber;
use tally_core::event::Event;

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

`tracing` is for diagnostics: spans and events with levels, mostly read as logs. `tally` is
for progress and results: totals, metrics with units and a direction, series and files,
stored so they can be compared between runs. A `tracing` layer that turns spans into tasks
could be added later.

## Status

Prototype. The API may change. Nothing is published, and the `tally` name is taken on
crates.io.

## License

Apache-2.0 or MIT, at your option.
