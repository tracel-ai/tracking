//! A [tracking](https://github.com/tracel-ai/tracking) subscriber that shows the task tree in the
//! terminal, and a view that shows the tasks of other processes from their reports.
//!
//! ```no_run
//! use tracking_term::TerminalSubscriber;
//!
//! tracking::set_global_subscriber(TerminalSubscriber::stderr()).unwrap();
//!
//! let files = ["users.csv", "orders.csv", "events.csv"];
//! let import = tracking::task("import").total(files.len() as u64).entered();
//! for name in files {
//!     let _file = tracking::task!("file", name).entered();
//!     tracking::metric("rows").record(12_000.0);
//!     import.inc(1);
//! }
//! ```
//!
//! When stderr is a terminal, the open tasks are drawn at its bottom and redrawn every
//! 100 ms:
//!
//! ```text
//! import  … 4.12s  █████████████░░░░░░░ 2/3
//! ├─ ✓ 1 done
//! ├─ file name=orders.csv  ✓ 1.37s  rows=12000
//! └─ file name=events.csv  … 0.21s
//! ```
//!
//! Only the last two finished children of a task are shown. When a top-level task ends, its
//! full tree is printed once, with long lists of children shortened. The first few children
//! that failed, or have a failed task under them, are always shown, and the others are counted.
//! When stderr is not a terminal, only these final trees are printed.
//!
//! # Printing while tasks are drawn
//!
//! Each redraw erases everything below the start of the last one. Text the program writes to
//! the terminal in the meantime, with `println!` or a logger, is erased with it and lost. Keep
//! a clone of the subscriber and print through [`TerminalSubscriber::suspend`], which takes the
//! tasks off the terminal for the time of a call:
//!
//! ```no_run
//! use tracking_term::TerminalSubscriber;
//!
//! let terminal = TerminalSubscriber::stderr();
//! tracking::set_global_subscriber(terminal.clone()).unwrap();
//!
//! let _import = tracking::task("import").entered();
//! terminal.suspend(|| println!("reading users.csv"));
//! ```
//!
//! # Cost
//!
//! The subscriber keeps the first and last few finished children of each task and the first
//! few with failures, and counts the others, so a long run with many small tasks uses little
//! memory. On the caller's thread it only updates that tree; the redraws happen on a thread of
//! its own. A final tree
//! is written on the thread that ends the top-level task, and a metric or output outside every
//! task on the thread that records it.
//!
//! # Tasks of other processes
//!
//! A program that runs a job can show the job's tasks too. The job writes a report, as
//! described in [`tracking-jsonl`](https://docs.rs/tracking-jsonl), and the program hands
//! each line of it to a [`LiveTree`], together with the text the job prints. The tasks of
//! every process that wrote to the report are drawn the same way, nested under the task that
//! started them, below the printed text:
//!
//! ```no_run
//! use tracking_term::LiveTree;
//!
//! let tree = LiveTree::stderr();
//! # let report_lines: Vec<String> = Vec::new();
//! # let job_output: Vec<Vec<u8>> = Vec::new();
//! for line in &report_lines {
//!     tree.push("report", line);
//! }
//! for chunk in &job_output {
//!     tree.print_stdout(chunk);
//! }
//! ```

mod clock;
mod end;
mod live;
mod local;
mod loose;
mod reading;
mod render;
mod screen;
mod sources;
mod surface;
mod task;
mod terminal;
#[cfg(test)]
mod testing;
mod tree;

pub use live::LiveTree;
pub use terminal::TerminalSubscriber;
