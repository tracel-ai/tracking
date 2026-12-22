//! Report what a program is doing as a tree of tasks: their progress, the numbers measured
//! while they run, what happened along the way, what they produced, and how they ended.
//!
//! A task is a unit of work, like a build, a download, a database migration or a test.
//! Tasks nest and carry attributes that describe them. While a task runs it reports
//! progress, [metrics](metric) and [events](event), and it records its [outputs](output).
//!
//! ```
//! use std::path::Path;
//!
//! let files = ["users.csv", "orders.csv"];
//! let import = tracking::task("import")
//!     .attr("database", "analytics")
//!     .attr("options", tracking::attrs! { batch: 500, upsert: true })
//!     .total(files.len() as u64)
//!     .entered();
//! for file in files {
//!     let _file = tracking::task!("file", name = file).entered();
//!     tracking::metric("rows_per_second").record(52_000.0);
//!     tracking::event("skipped_row").attr("line", 18).attr("reason", "bad date").record();
//!     import.inc(1);
//! }
//! tracking::output("table", "analytics.users").record();
//! tracking::output("log", Path::new("import.log")).record();
//! ```
//!
//! `tracking` doesn't output anything by itself. The program installs a [`Subscriber`] in
//! `main`, and libraries only report. `tracking-term` shows the tree in a terminal, and
//! `tracking-jsonl` writes it to a file.
//!
//! ```
//! # struct TerminalSubscriber;
//! # impl tracking::Subscriber for TerminalSubscriber {
//! #     fn on_record(&self, _: &tracking::record::Record) {}
//! # }
//! tracking::set_global_subscriber(TerminalSubscriber).unwrap();
//! ```
//!
//! If no subscriber is installed, or the one installed is `None`, reporting does nothing, and
//! attribute values are not even converted.
//!
//! # What a task reports
//!
//! | | |
//! | --- | --- |
//! | Attributes | What the task is: its inputs and settings. They can change while it runs, with [`Task::set_attr`]. |
//! | Progress | Steps done out of a total, and a message with the latest status. |
//! | [Metrics](metric) | Numbers measured while it runs, with a unit and whether higher or lower is better. A metric recorded several times is a series. |
//! | [Events](event) | Things that happened, like a retry or a skipped row. |
//! | [Outputs](output) | What it produced: a file, a URL, an id, a version. |
//! | Outcome | Whether it succeeded, failed, panicked or was cancelled, and how long it took. |
//!
//! # Tasks
//!
//! Each thread has a current task, and a new task's parent is the current task. A library
//! can therefore nest its tasks under its caller's without being passed anything.
//!
//! - [`TaskBuilder::entered`] starts a task and makes it current until it is dropped.
//! - [`TaskBuilder::start`] starts a task without making it current. [`Task::enter`] and
//!   [`Task::in_scope`] make it current later, on any thread.
//! - [`TrackFuture::in_task`] makes a task current while a future is polled.
//! - [`Task::propagate`] passes a task to a child process.
//!
//! A task ends when its last handle is dropped. It panicked if the thread was panicking,
//! failed if [`Task::fail`] was called, was cancelled if [`Task::cancel`] was called, and
//! succeeded otherwise. A parent can end before its children.
//!
//! # Attributes
//!
//! Attributes are named values that can be numbers, strings, booleans, lists or maps,
//! nested like JSON. Metrics, events and outputs carry them too. Any type that implements
//! [`ToValue`] can be one, and with the `serde` feature, so can any type that implements
//! `Serialize`, through [`value::serde`](crate::value).
//!
//! # Functions and loops
//!
//! [`#[instrument]`](instrument) runs a function inside a task. The task fails if the
//! function returns `Err`, and the return value can be recorded as a metric or an output.
//! [`TrackIterator::track`] runs a loop inside a task, with a step for each item.
//!
//! ```
//! use std::path::PathBuf;
//! use tracking::TrackIterator;
//!
//! #[tracking::instrument(attrs(name), ret(output = "archive"))]
//! fn package(name: &str) -> PathBuf {
//!     PathBuf::from(format!("dist/{name}.tar.gz"))
//! }
//!
//! for name in ["server", "cli"].into_iter().track("package-all") {
//!     package(name);
//! }
//! ```
//!
//! The attribute needs the `macros` feature, which is on by default.
//!
//! # Cost
//!
//! [`Task::inc`] is a single atomic add, and [`inc`] looks up the current task first, so both
//! can be called in a hot loop. Subscribers read progress when they need it. Starting a task,
//! or recording a metric, an event or an output, calls the subscriber on the caller's thread.
//! `tracking-jsonl` only sends on a channel there, and writes on a thread of its own.
//! `tracking-term` updates its tree there, and writes the finished tree of a top-level task on
//! the thread that ends it.
//!
//! # tracking-core
//!
//! [`Task`], [`Subscriber`], [`Value`] and the [`record`] types are defined in
//! `tracking-core` and re-exported here. Subscribers can depend on `tracking-core` alone.

#![cfg_attr(docsrs, feature(doc_cfg))]

#[doc(hidden)]
#[path = "private.rs"]
pub mod __private;
mod future;
mod iter;
mod macros;
pub mod subscriber;

use std::borrow::Cow;

pub use future::{InTask, TrackFuture};
pub use iter::{TrackIterator, Tracked};
pub use subscriber::{
    DefaultGuard, SetGlobalSubscriberError, Subscriber, set_default, set_global_subscriber,
    with_subscriber,
};
pub use tracking_core::{
    Attributes, Entered, EnteredTask, EventBuilder, MetricBuilder, MetricValue, OutputBuilder,
    Progress, Str, Task, TaskBuilder, TaskId, ToValue, Value, process, record, value,
};
#[cfg(feature = "macros")]
pub use tracking_macros::instrument;

/// Returns a builder for a task named `name`, a child of the current task.
///
/// The [`task!`] macro adds attributes in a shorter way.
///
/// ```
/// let download = tracking::task("download").attr("shard", 3).total(12).entered();
/// download.inc(1);
/// ```
pub fn task(name: impl Into<Cow<'static, str>>) -> TaskBuilder {
    TaskBuilder::new(name)
}

/// Adds `delta` to the steps done by the current task.
///
/// It finds the current task in a thread-local and does one atomic add. In a very hot loop,
/// [`Task::inc`] on a handle skips the lookup.
///
/// In a function marked with `#[tracking::instrument]`, this advances the function's task.
///
/// ```
/// let _download = tracking::task("download").total(12).entered();
/// tracking::inc(1);
/// ```
pub fn inc(delta: u64) {
    tracking_core::__private::inc_current(delta);
}

/// Sets the message of the current task. See [`Task::set_message`].
///
/// ```
/// let _build = tracking::task("build").entered();
/// tracking::set_message("compiling 12 of 40 crates");
/// ```
#[inline]
pub fn set_message(message: impl AsRef<str>) {
    tracking_core::__private::set_message_current(message);
}

/// Returns a builder for a metric of the current task.
///
/// ```
/// tracking::metric("latency").unit("ms").lower_is_better().record(3.2);
/// tracking::metric("throughput").unit("MB/s").attr("chunk", 4).record(118.0);
/// ```
#[inline]
pub fn metric(name: impl Into<Cow<'static, str>>) -> MetricBuilder {
    tracking_core::__private::metric_current(name)
}

/// Returns a builder for an event of the current task.
///
/// ```
/// tracking::event("retry").attr("attempt", 2).attr("error", "timed out").record();
/// ```
#[inline]
pub fn event(name: impl Into<Cow<'static, str>>) -> EventBuilder {
    tracking_core::__private::event_current(name)
}

/// Returns a builder for something the current task produced. See [`OutputBuilder`].
///
/// ```
/// use std::path::Path;
///
/// tracking::output("image", "registry.example.com/app:1.4").record();
/// tracking::output("report", Path::new("out/report.html")).attr("format", "html").record();
/// ```
#[inline]
pub fn output(name: impl Into<Cow<'static, str>>, value: impl ToValue) -> OutputBuilder {
    tracking_core::__private::output_current(name, value)
}
