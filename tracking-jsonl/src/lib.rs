//! A [tracking](https://github.com/tracel-ai/tracking) subscriber that writes the task tree to a
//! [JSON Lines](https://jsonlines.org) file, and a reader for those files.
//!
//! By convention, a program writes a report when the [`REPORT_ENV`] environment variable
//! holds a path, so that whoever runs it decides whether to collect one:
//!
//! ```no_run
//! use tracking_jsonl::JsonlSubscriber;
//!
//! fn main() -> std::io::Result<()> {
//!     let (jsonl, _guard) = JsonlSubscriber::from_env()?.unzip();
//!     tracking::set_global_subscriber(jsonl).unwrap();
//!
//!     let _release = tracking::task("release").entered();
//!     // ...
//!     Ok(())
//! }
//! ```
//!
//! If the variable isn't set, `jsonl` is `None`, which is a subscriber that does nothing. To
//! show the tree in the terminal as well, install a tuple:
//! `(tracking_term::TerminalSubscriber::stderr(), jsonl)`.
//!
//! Child processes started with [`Task::propagate`](tracking_core::Task::propagate) inherit the
//! variable and append to the same file. When the file is read back as a [`Report`], their
//! tasks appear under the task that started them:
//!
//! ```no_run
//! let report = tracking_jsonl::Report::read("report.jsonl")?;
//! print!("{report}");
//! # Ok::<_, std::io::Error>(())
//! ```
//!
//! ```text
//! release version=1.4.0  ✓ 7.71s
//! ├─ build  ✓ 1.61s  2/2
//! │  ├─ compile target=x86_64-linux  ✓ 1.61s  40/40 crates
//! │  │    → binary target/x86_64-linux/release/app
//! ...
//! ├─ smoke-bench requests=200  ✓ 0.80s
//! │    = p99_latency=41 ms ↓
//! └─ upload  ✓ 1.31s
//!    ├─ push registry=primary  ✓ 0.96s  18.0 MiB/18.0 MiB
//!    │    → url https://primary.example.com/releases/app-1.4.0.tar.gz
//!    └─ push registry=backup  ✗ 0.36s (connection reset)  5.6 MiB/18.0 MiB
//! ```
//!
//! The [`format`](mod@format) module has the types for each line.

pub mod format;
mod json;
mod processes;
mod render;
mod report;
mod subscriber;
mod writer;

pub use processes::{Processes, ReadLine};
pub use report::{Report, TaskRecord};
pub use subscriber::{JsonlBuilder, JsonlSubscriber, WriterGuard};

/// The environment variable that, by convention, holds the path to write a report to.
///
/// [`JsonlSubscriber::from_env`] reads it. Child processes inherit it, so they append to
/// the same report.
pub const REPORT_ENV: &str = "TRACKING_REPORT";
