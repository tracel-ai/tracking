//! A [tracking](https://github.com/jwric/tracking) subscriber that writes the task tree to a
//! [JSON Lines](https://jsonlines.org) file, and a reader for those files.
//!
//! Usually the program writes a report only when whatever runs it asks for one, by setting
//! an environment variable to a path:
//!
//! ```no_run
//! use tracking_jsonl::JsonlSubscriber;
//!
//! fn main() -> std::io::Result<()> {
//!     let (jsonl, _guard) = JsonlSubscriber::from_env("TRACKING_REPORT")?.unzip();
//!     tracking::set_global_subscriber(jsonl).unwrap();
//!
//!     let _train = tracking::task("train").entered();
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
//! job demo=tracking  ✓ 9.84s
//! ├─ train backend=cuda epochs=3  ✓ 3.12s  3/3
//! │  ├─ epoch index=0  ✓ 1.03s  40/40
//! │  │    = val_accuracy 0.7 (higher is better)
//! ...
//! └─ export  ✓ 1.31s
//!    └─ write-shards format=safetensors  ✓ 1.22s  8/8
//!         + /tmp/model.safetensors
//! ```
//!
//! The [`format`](mod@format) module has the types for each line.

pub mod format;
mod render;
mod report;
mod subscriber;
mod writer;

pub use report::{Node, Report};
pub use subscriber::{JsonlSubscriber, WriterGuard};

/// The format version written in each `process` line.
pub const FORMAT_VERSION: u32 = 1;
