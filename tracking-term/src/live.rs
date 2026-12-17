use crate::screen::Stream;
use crate::surface::{Surface, lock};
use std::fmt;
use std::io::{self, IsTerminal};
use std::sync::Arc;

/// A task tree drawn from the lines of reports, below text the program prints.
///
/// A host that runs a job and reads the job's report as it grows hands each line of the
/// report to [`push`](LiveTree::push), and what the job writes to stdout and stderr to
/// [`print_stdout`](LiveTree::print_stdout) and [`print_stderr`](LiveTree::print_stderr).
/// Everything is written to stderr. When stderr is a terminal, the open tasks of every process
/// that wrote to the report are drawn below the printed text, in the same shape as
/// [`TerminalSubscriber`](crate::TerminalSubscriber) draws them, and the tree of a top-level
/// task is printed in place once it and everything under it has ended. When stderr is not a
/// terminal, no frame is drawn, and only those trees, failures, and metrics and outputs
/// outside every task are printed, as `TerminalSubscriber` prints them.
///
/// Tasks nest by the `parent` ids their lines carry, across processes and across sources. A
/// task whose parent hasn't started yet is a top-level task until it does. The lines of a
/// source must arrive in the order they were written to its report.
///
/// Anything else that writes to stderr while a frame is drawn lands inside it, so text goes
/// through the print methods. Text that ends before its newline waits until the newline
/// arrives, or until it is 64 KiB long, so the frame is never drawn after half a line. Each
/// stream waits on its own, so a line of one never lands in the middle of a line of the
/// other.
///
/// A process that dies leaves its tasks open: [`close`](LiveTree::close) prints them as
/// unfinished. When the last clone is dropped, the tasks still open are printed the same way,
/// the frame is erased, and text still waiting for its newline is written.
///
/// A `LiveTree` is `Send` and `Sync`, and its clones share the same output.
///
/// # Examples
///
/// ```
/// use tracking_term::LiveTree;
///
/// let tree = LiveTree::stderr();
/// tree.push("report", r#"{"type":"task_start","task":"a.1","name":"build","time":0}"#);
/// tree.print_stdout(b"compiling...\n");
/// tree.push("report", r#"{"type":"task_end","task":"a.1","outcome":"succeeded","time":1}"#);
///
/// // The report was rewritten from its first line.
/// tree.restart("report");
/// ```
#[derive(Clone)]
pub struct LiveTree {
    inner: Arc<Inner>,
}

struct Inner {
    surface: Arc<Surface>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.surface.finish();
    }
}

impl LiveTree {
    /// Returns a view that writes to stderr.
    ///
    /// The open tasks are drawn only if stderr is a terminal.
    pub fn stderr() -> LiveTree {
        LiveTree::new(io::stderr(), io::stderr().is_terminal())
    }

    /// Returns a view that writes to `out`.
    ///
    /// The open tasks are drawn below the printed text only if `terminal` is `true`, which the
    /// caller knows of `out`. Otherwise only the finished trees, the failures, and the metrics
    /// and outputs outside every task are written, as lines. If the tasks are drawn, a
    /// background thread redraws them until the last clone is dropped.
    pub fn new(out: impl io::Write + Send + 'static, terminal: bool) -> LiveTree {
        let tree = LiveTree::with_surface(Box::new(out), terminal);
        if terminal {
            Surface::spawn_redraw(&tree.inner.surface);
        }
        tree
    }

    fn with_surface(out: Box<dyn io::Write + Send>, live: bool) -> LiveTree {
        LiveTree {
            inner: Arc::new(Inner {
                surface: Surface::new(out, live),
            }),
        }
    }

    /// Adds one line of a report, without its newline, as [`Report::push`] takes it.
    ///
    /// `source` names the report the line comes from. A line that can't be read, or that
    /// belongs to a process writing a newer version of the format, is ignored. Pass only
    /// whole lines: the last line of a file being written may not be finished yet.
    ///
    /// [`Report::push`]: tracking_jsonl::Report::push
    pub fn push(&self, source: &str, line: &str) {
        let print_now = lock(&self.inner.surface.screen).push(source, line);
        self.write_if(print_now);
    }

    /// Forgets the tasks of `source`, for a report that starts over from its first line.
    ///
    /// Tasks of other sources that were under them become top-level tasks until the tasks
    /// start again. A task that was waiting only for them to end is printed.
    pub fn restart(&self, source: &str) {
        let print_now = lock(&self.inner.surface.screen).restart(source);
        self.write_if(print_now);
    }

    /// Ends the tasks of `source` that are still open, for a report whose process died, and
    /// prints them as unfinished.
    pub fn close(&self, source: &str) {
        let print_now = lock(&self.inner.surface.screen).close(source);
        self.write_if(print_now);
    }

    /// Prints what a program wrote to its stdout above the tree.
    ///
    /// The bytes may be anything, and may end in the middle of a line. They are printed once
    /// their line is complete, in the order the lines were completed.
    pub fn print_stdout(&self, bytes: &[u8]) {
        self.print(Stream::Stdout, bytes);
    }

    /// Prints what a program wrote to its stderr above the tree. See
    /// [`print_stdout`](LiveTree::print_stdout).
    pub fn print_stderr(&self, bytes: &[u8]) {
        self.print(Stream::Stderr, bytes);
    }

    fn print(&self, stream: Stream, bytes: &[u8]) {
        let print_now = lock(&self.inner.surface.screen).print(stream, bytes);
        self.write_if(print_now);
    }

    fn write_if(&self, print_now: bool) {
        if print_now {
            self.inner.surface.write();
        }
    }
}

impl fmt::Debug for LiveTree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveTree").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::LiveTree;
    use crate::testing::{self, Captured};

    fn view(live: bool) -> (LiveTree, Captured) {
        let out = Captured::default();
        (LiveTree::with_surface(Box::new(out.clone()), live), out)
    }

    fn send_and_sync<T: Send + Sync>() {}

    #[test]
    fn a_live_tree_can_be_shared_between_threads() {
        send_and_sync::<LiveTree>();
    }

    #[test]
    fn a_pushed_line_reaches_the_screen() {
        let (tree, out) = view(true);
        tree.push("job", &testing::start("a.1", None, "build"));

        tree.inner.surface.write();

        assert_ne!(out.take(), b"");
    }

    #[test]
    fn a_pushed_line_with_nothing_to_print_writes_nothing_at_once() {
        let (tree, out) = view(true);

        tree.push("job", &testing::start("a.1", None, "build"));

        assert_eq!(out.take(), b"");
    }

    #[test]
    fn a_pushed_line_that_ends_a_root_is_written_at_once() {
        let (tree, out) = view(true);
        tree.push("job", &testing::start("a.1", None, "build"));

        tree.push("job", &testing::end("a.1"));

        assert_ne!(out.take(), b"");
    }

    #[test]
    fn a_line_that_cannot_be_read_is_ignored() {
        let (tree, out) = view(true);

        tree.push("job", "not json");

        tree.inner.surface.write();
        assert_eq!(out.take(), b"");
    }

    #[test]
    fn restart_reaches_the_screen() {
        let (tree, out) = view(true);
        tree.push("host", &testing::start("a.1", None, "host"));
        tree.push("child", &testing::start("b.1", Some("a.1"), "child"));
        tree.push("host", &testing::end("a.1"));

        tree.restart("child");

        assert_ne!(out.take(), b"");
    }

    #[test]
    fn close_reaches_the_screen() {
        let (tree, out) = view(true);
        tree.push("job", &testing::start("a.1", None, "build"));

        tree.close("job");

        assert_ne!(out.take(), b"");
    }

    #[test]
    fn stdout_is_printed() {
        let (tree, out) = view(true);

        tree.print_stdout(b"one\n");

        assert_eq!(out.take(), b"one\n");
    }

    #[test]
    fn stderr_is_printed() {
        let (tree, out) = view(true);

        tree.print_stderr(b"two\n");

        assert_eq!(out.take(), b"two\n");
    }

    #[test]
    fn a_line_without_its_newline_is_not_printed_yet() {
        let (tree, out) = view(true);

        tree.print_stdout(b"one");

        assert_eq!(out.take(), b"");
    }

    #[test]
    fn a_line_of_one_stream_does_not_wait_for_the_other() {
        let (tree, out) = view(true);
        tree.print_stdout(b"one");

        tree.print_stderr(b"two\n");

        assert_eq!(out.take(), b"two\n");
    }

    #[test]
    fn held_text_is_written_when_the_last_clone_is_dropped() {
        let (tree, out) = view(true);
        let other = tree.clone();
        tree.print_stdout(b"prompt: ");
        drop(tree);
        assert_eq!(out.take(), b"");

        drop(other);

        assert_eq!(out.take(), b"prompt: ");
    }

    #[test]
    fn open_tasks_are_written_when_the_last_clone_is_dropped() {
        let (tree, out) = view(true);
        tree.push("job", &testing::start("a.1", None, "build"));

        drop(tree);

        assert_ne!(out.take(), b"");
    }
}
