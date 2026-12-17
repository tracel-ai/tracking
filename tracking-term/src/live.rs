use crate::surface::{Surface, lock};
use std::fmt;
use std::io::{self, IsTerminal};
use std::sync::Arc;
use tracking_jsonl::format::Line;

/// A task tree drawn from the lines of reports, below text the program prints.
///
/// A host that runs a job and reads the job's report as it grows hands each line of the
/// report to [`push`](LiveTree::push), and each chunk of the job's output to
/// [`print`](LiveTree::print). When stderr is a terminal, the open tasks of every process
/// that wrote to the report are drawn below the printed text, in the same shape as
/// [`TerminalSubscriber`](crate::TerminalSubscriber) draws them, and a tree is printed in
/// place once its top-level task and everything under it has ended. When stderr is not a
/// terminal, nothing of the tree is written and printed text is passed through as it comes.
///
/// Tasks nest by the `parent` ids their lines carry, across processes and across sources. A
/// task whose parent hasn't started yet is a top-level task until it does.
///
/// Anything else that writes to stderr while a frame is drawn lands inside it, so text goes
/// through [`print`](LiveTree::print). Text that ends before its newline is held until the
/// newline arrives, so the frame is never drawn after half a line. When the last clone is
/// dropped the frame is erased and the held text is written.
///
/// Clones share the same output.
///
/// # Examples
///
/// ```
/// use tracking_term::LiveTree;
///
/// let tree = LiveTree::stderr();
/// tree.push("report", r#"{"type":"task_start","task":"a.1","name":"build","time":0}"#);
/// tree.print(b"compiling...\n");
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
    live: bool,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.surface.finish();
    }
}

impl LiveTree {
    /// Returns a view that writes to stderr.
    ///
    /// If stderr is a terminal, a background thread redraws the open tasks until the last
    /// clone is dropped.
    pub fn stderr() -> LiveTree {
        let live = io::stderr().is_terminal();
        let tree = LiveTree::new(Box::new(io::stderr()), live);
        if live {
            Surface::spawn_redraw(&tree.inner.surface);
        }
        tree
    }

    fn new(out: Box<dyn io::Write + Send>, live: bool) -> LiveTree {
        LiveTree {
            inner: Arc::new(Inner {
                surface: Surface::new(out, live),
                live,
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
        if !self.inner.live {
            return;
        }
        if let Ok(line) = line.parse() {
            self.push_line(source, line);
        }
    }

    /// Adds a line of a report that was read already. See [`LiveTree::push`].
    pub fn push_line(&self, source: &str, line: Line) {
        if !self.inner.live {
            return;
        }
        let print_now = lock(&self.inner.surface.screen).push(source, line);
        if print_now {
            self.inner.surface.write();
        }
    }

    /// Forgets the tasks of `source`, for a report that starts over from its first line.
    ///
    /// Tasks of other sources that were under them become top-level tasks until the tasks
    /// start again.
    pub fn restart(&self, source: &str) {
        lock(&self.inner.surface.screen).restart(source);
    }

    /// Prints text above the tree.
    ///
    /// The bytes may be anything a program writes to stdout or stderr, and may end in the
    /// middle of a line. They are printed once their line is complete, in the order they were
    /// given, with the stdout and stderr of a program sharing one stream. A line of more than
    /// 64 KiB is printed without waiting for its newline.
    pub fn print(&self, bytes: &[u8]) {
        let print_now = lock(&self.inner.surface.screen).print(bytes);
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
    use crate::testing::{self, Captured, untimed};

    fn view(live: bool) -> (LiveTree, Captured) {
        let out = Captured::default();
        (LiveTree::new(Box::new(out.clone()), live), out)
    }

    fn draw(tree: &LiveTree) {
        tree.inner.surface.write();
    }

    #[test]
    fn a_pushed_line_is_drawn_as_a_task() {
        let (tree, out) = view(true);
        tree.push_line("job", testing::start("a.1", None, "release"));

        draw(&tree);

        assert_eq!(untimed(&out.take_plain()), "release  … T");
    }

    #[test]
    fn a_pushed_text_line_is_read() {
        let (tree, out) = view(true);

        tree.push(
            "job",
            r#"{"type":"task_start","task":"a.1","name":"release","time":0}"#,
        );

        draw(&tree);
        assert_eq!(untimed(&out.take_plain()), "release  … T");
    }

    #[test]
    fn a_text_line_that_cannot_be_read_is_ignored() {
        let (tree, out) = view(true);

        tree.push("job", "not json");

        draw(&tree);
        assert_eq!(out.take(), b"");
    }

    #[test]
    fn nothing_of_the_tree_is_written_without_a_terminal() {
        let (tree, out) = view(false);
        tree.push_line("job", testing::start("a.1", None, "release"));
        tree.push_line("job", testing::end("a.1"));

        draw(&tree);

        assert_eq!(out.take(), b"");
    }

    #[test]
    fn printed_text_goes_above_the_frame() {
        let (tree, out) = view(true);
        tree.push_line("job", testing::start("a.1", None, "release"));

        tree.print(b"first\nsecond\n");

        assert_eq!(untimed(&out.take_plain()), "first\nsecond\nrelease  … T");
    }

    #[test]
    fn printed_text_passes_through_without_a_terminal() {
        let (tree, out) = view(false);

        tree.print(b"one\ntwo");

        assert_eq!(out.take(), b"one\ntwo");
    }

    #[test]
    fn restart_removes_the_tasks_of_a_source() {
        let (tree, out) = view(true);
        tree.push_line("job", testing::start("a.1", None, "release"));

        tree.restart("job");

        draw(&tree);
        assert_eq!(out.take(), b"");
    }

    #[test]
    fn held_text_is_written_when_the_last_clone_is_dropped() {
        let (tree, out) = view(true);
        let other = tree.clone();
        tree.print(b"prompt: ");
        drop(tree);
        assert_eq!(out.take(), b"");

        drop(other);

        assert_eq!(out.take(), b"prompt: ");
    }
}
