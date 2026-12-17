//! A [tracking](https://github.com/jwric/tracking) subscriber that shows the task tree in the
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
//! When stderr is a terminal, the open tasks are drawn below the program's output and
//! redrawn every 100 ms:
//!
//! ```text
//! import  … 4.12s  █████████████░░░░░░░ 2/3
//! ├─ ✓ 1 done
//! ├─ file name=orders.csv  ✓ 1.37s  rows=12000
//! └─ file name=events.csv  … 0.21s
//! ```
//!
//! Only the last two finished children of a task are shown. When a top-level task ends, its
//! full tree is printed once, with long lists of children shortened. When stderr is not a
//! terminal, only these final trees are printed.
//!
//! The subscriber keeps the first and last few finished children of each task, and counts
//! the others, so a long run with many small tasks uses little memory. On the caller's
//! thread it only updates that tree; the redraws happen on a thread of its own. A final tree
//! is written on the thread that ends the top-level task.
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
//!     tree.print(chunk);
//! }
//! ```

mod live;
mod local;
mod render;
mod screen;
mod shared;
mod sources;
mod tree;

pub use live::LiveTree;

use shared::{Shared, lock};
use std::fmt;
use std::io::{self, IsTerminal};
use std::sync::Arc;
use tracking_core::Subscriber;
use tracking_core::record::Record;

/// A subscriber that shows the task tree on stderr.
///
/// Clones share the same output.
#[derive(Clone)]
pub struct TerminalSubscriber {
    shared: Arc<Shared>,
}

impl TerminalSubscriber {
    /// Returns a subscriber that writes to stderr.
    ///
    /// If stderr is a terminal, a background thread redraws the open tasks until the last
    /// clone of the subscriber is dropped.
    pub fn stderr() -> TerminalSubscriber {
        let live = io::stderr().is_terminal();
        let subscriber = TerminalSubscriber::new(Box::new(io::stderr()), live);
        if live {
            Shared::spawn_redraw(&subscriber.shared);
        }
        subscriber
    }

    pub(crate) fn new(out: Box<dyn io::Write + Send>, live: bool) -> TerminalSubscriber {
        TerminalSubscriber {
            shared: Shared::new(out, live),
        }
    }
}

impl fmt::Debug for TerminalSubscriber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TerminalSubscriber").finish_non_exhaustive()
    }
}

impl Subscriber for TerminalSubscriber {
    fn on_record(&self, record: &Record) {
        let print_now = lock(&self.shared.screen).on_record(record);
        if print_now {
            self.shared.write();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TerminalSubscriber;
    use std::io::{self, Write};
    use std::sync::{Arc, Mutex, PoisonError};

    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);

    impl Shared {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    impl Write for Shared {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let mut buffer = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            buffer.write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn root_waits_for_open_children() {
        let out = Shared::default();
        let subscriber = TerminalSubscriber::new(Box::new(out.clone()), false);
        tracking::with_subscriber(subscriber, || {
            let job = tracking::task("job").start();
            let step = tracking::task("step").child_of(&job).start();
            drop(job);
            let _inner = tracking::task("inner").child_of(&step).start();
            step.metric("loss").record(0.5);
        });
        let text = out.text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert!(lines[0].starts_with("job  ✓ "), "{text}");
        assert!(lines[1].starts_with("└─ step  ✓ "), "{text}");
        assert!(lines[1].ends_with("loss=0.5"), "{text}");
        assert!(lines[2].starts_with("   └─ inner  ✓ "), "{text}");
    }

    #[test]
    fn prints_tree_when_root_ends() {
        let out = Shared::default();
        let subscriber = TerminalSubscriber::new(Box::new(out.clone()), false);
        tracking::with_subscriber(subscriber, || {
            let _job = tracking::task("job")
                .attr("config", tracking::attrs! { lr: 0.1 })
                .entered();
            let _step = tracking::task!("step", index = 1).entered();
            tracking::metric("accuracy").higher_is_better().record(0.9);
        });
        let text = out.text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].starts_with("job config={…}  ✓ "), "{text}");
        assert!(lines[1].starts_with("└─ step index=1  ✓ "), "{text}");
        assert!(lines[1].ends_with("accuracy=0.9 ↑"), "{text}");
    }

    #[test]
    fn nothing_written_until_drawn() {
        let out = Shared::default();
        let subscriber = TerminalSubscriber::new(Box::new(out.clone()), true);
        tracking::with_subscriber(subscriber.clone(), || {
            let _task = tracking::task("train").entered();
            assert_eq!(out.text(), "");
            subscriber.shared.write();
            assert!(out.text().contains("train  … "), "{}", out.text());
        });
    }
}
