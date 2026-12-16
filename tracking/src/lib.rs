//! Report what a program is doing as a tree of tasks.
//!
//! A task is a unit of work, like a training run, an epoch or a benchmark. Tasks nest, and
//! each one can report progress, [metrics](metric), [points](point) of a series and
//! [files](artifact).
//!
//! ```
//! let train = tracking::task("train").total(3).entered();
//! for epoch in 0..3u64 {
//!     let _epoch = tracking::task!("epoch", index = epoch).entered();
//!     tracking::point("loss").step(epoch).record(1.0 / (epoch + 1) as f64);
//!     train.inc(1);
//! }
//! tracking::metric("accuracy").higher_is_better().record(0.93);
//! ```
//!
//! `tracking` doesn't output anything by itself. The program installs a [`Subscriber`] in
//! `main`, and libraries only report. `tracking-term` shows the tree in a terminal, and
//! `tracking-jsonl` writes it to a file.
//!
//! ```
//! # struct TerminalSubscriber;
//! # impl tracking::Subscriber for TerminalSubscriber {
//! #     fn on_event(&self, _: &tracking::event::Event) {}
//! # }
//! tracking::set_global_subscriber(TerminalSubscriber).unwrap();
//! ```
//!
//! If no subscriber is installed, reporting does nothing.
//!
//! # Tasks
//!
//! Each thread has a current task, and a new task's parent is the current task. A library
//! can therefore nest its tasks under its caller's without being passed anything.
//!
//! - [`TaskBuilder::entered`] starts a task and makes it current until it is dropped.
//! - [`TaskBuilder::start`] starts a task without making it current. [`Task::enter`] and
//!   [`Task::in_scope`] make it current later, on any thread.
//! - [`Instrument::instrument`] makes a task current while a future is polled.
//! - [`Task::propagate`] passes a task to a child process.
//!
//! A task ends when its last handle is dropped. It fails if [`Task::fail`] was called,
//! panics if the thread was panicking, and succeeds otherwise.
//!
//! # Functions and loops
//!
//! [`#[instrument]`](instrument) runs a function inside a task. The task fails if the
//! function returns `Err`, and the return value can be recorded as a metric.
//! [`IteratorExt::track`] runs a loop inside a task, with a step for each item.
//!
//! ```
//! use tracking::IteratorExt;
//!
//! #[tracking::instrument(fields(epoch), ret(metric = "accuracy", higher_is_better))]
//! fn evaluate(epoch: u64) -> f64 {
//!     0.5 + epoch as f64 / 10.0
//! }
//!
//! for epoch in (0..3).track("train") {
//!     evaluate(epoch);
//! }
//! ```
//!
//! The attribute needs the `macros` feature, which is on by default.
//!
//! # Progress
//!
//! [`Task::inc`] is a single atomic add. Subscribers read progress when they need it, so
//! `inc` can be called in a hot loop.
//!
//! # Measured regions
//!
//! Tasks started with [`measure`](measure()) mark code being timed. Subscribers don't draw or
//! write anything while one is open.
//!
//! # tracking-core
//!
//! [`Task`], [`Subscriber`] and the [`event`] types are defined in `tracking-core` and
//! re-exported here. Subscribers can depend on `tracking-core` alone.

#[doc(hidden)]
#[path = "private.rs"]
pub mod __private;
mod instrument;
mod iter;
mod macros;
pub mod subscriber;

use std::borrow::Cow;
use std::path::PathBuf;
use tracking_core::event::TaskKind;

pub use instrument::{Instrument, Instrumented};
pub use iter::{IteratorExt, Tracked};
pub use subscriber::{
    SetGlobalSubscriberError, Subscriber, set_global_subscriber, with_subscriber,
};
pub use tracking_core::{
    Entered, EnteredTask, Field, MetricBuilder, PointBuilder, Progress, Task, TaskBuilder, TaskId,
    Value, event, process,
};
#[cfg(feature = "macros")]
pub use tracking_macros::instrument;

/// Returns a builder for a task named `name`, a child of the current task.
///
/// Use the [`task!`] macro to add fields.
///
/// ```
/// let download = tracking::task("download").total(12).entered();
/// download.inc(1);
/// ```
pub fn task(name: impl Into<Cow<'static, str>>) -> TaskBuilder {
    TaskBuilder::new(name)
}

/// Returns a builder for a measured region named `name`, a child of the current task.
///
/// Subscribers don't do any work while a measured region is open.
///
/// ```
/// let matmul = tracking::measure("matmul").entered();
/// // code being timed
/// matmul.metric("throughput").unit("TFLOP/s").higher_is_better().record(41.5);
/// ```
pub fn measure(name: impl Into<Cow<'static, str>>) -> TaskBuilder {
    TaskBuilder::new(name).kind(TaskKind::Measure)
}

/// Adds `delta` to the steps done by the current task.
///
/// In a function marked with `#[tracking::instrument]`, this advances the function's task.
///
/// ```
/// let _download = tracking::task("download").total(12).entered();
/// tracking::inc(1);
/// ```
pub fn inc(delta: u64) {
    Task::current().inc(delta);
}

/// Sets the message of the current task. See [`Task::set_message`].
///
/// ```
/// let _build = tracking::task("build").entered();
/// tracking::set_message("compiling burn-cuda");
/// ```
pub fn set_message(message: impl Into<String>) {
    Task::current().set_message(message);
}

/// Returns a builder for a metric of the current task.
///
/// ```
/// tracking::metric("latency").unit("ms").lower_is_better().record(3.2);
/// ```
pub fn metric(name: impl Into<Cow<'static, str>>) -> MetricBuilder {
    Task::current().metric(name)
}

/// Returns a builder for a point of one of the current task's series.
///
/// ```
/// tracking::point("loss").step(10).record(0.4);
/// ```
pub fn point(series: impl Into<Cow<'static, str>>) -> PointBuilder {
    Task::current().point(series)
}

/// Reports a file produced by the current task.
pub fn artifact(path: impl Into<PathBuf>) {
    Task::current().artifact(path);
}
