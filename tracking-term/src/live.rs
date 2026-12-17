use crate::shared::{Shared, lock};
use std::fmt;
use std::io::{self, IsTerminal};
use std::sync::Arc;
use tracking_jsonl::format::Line;

/// A task tree drawn from the lines of reports, below text the program prints.
///
/// A host that runs a job and reads the job's report as it grows hands each line of the
/// report to [`push`](LiveTree::push), and each chunk of the job's output to
/// [`print`](LiveTree::print). When the output is a terminal, the open tasks of every process
/// that wrote to the report are drawn below the printed text, in the same shape as
/// [`TerminalSubscriber`](crate::TerminalSubscriber) draws them, and a tree is printed in
/// place once its top-level task and everything under it has ended. When the output is not a
/// terminal, nothing of the tree is written and printed text is passed through as it comes.
///
/// Tasks nest by the `parent` ids their lines carry, across processes and across sources. A
/// task whose parent hasn't started yet is a top-level task until it does.
///
/// Anything else that writes to the same stream while a frame is drawn lands inside it, so
/// text goes through [`print`](LiveTree::print). Text that ends before its newline is held
/// until the newline arrives, so the frame is never drawn after half a line. When the last
/// clone is dropped the frame is erased and the held text is written.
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
    shared: Arc<Shared>,
    live: bool,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.shared.finish();
    }
}

impl LiveTree {
    /// Returns a view that writes to stderr.
    ///
    /// If stderr is a terminal, a background thread redraws the open tasks until the last
    /// clone is dropped.
    pub fn stderr() -> LiveTree {
        let live = io::stderr().is_terminal();
        LiveTree::redrawn(LiveTree::new(Box::new(io::stderr()), live))
    }

    /// Returns a view that writes to stdout. See [`LiveTree::stderr`].
    pub fn stdout() -> LiveTree {
        let live = io::stdout().is_terminal();
        LiveTree::redrawn(LiveTree::new(Box::new(io::stdout()), live))
    }

    pub(crate) fn new(out: Box<dyn io::Write + Send>, live: bool) -> LiveTree {
        LiveTree {
            inner: Arc::new(Inner {
                shared: Shared::new(out, live),
                live,
            }),
        }
    }

    fn redrawn(tree: LiveTree) -> LiveTree {
        if tree.inner.live {
            Shared::spawn_redraw(&tree.inner.shared);
        }
        tree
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
        let print_now = lock(&self.inner.shared.screen).push(source, line);
        if print_now {
            self.inner.shared.write();
        }
    }

    /// Forgets the tasks of `source`, for a report that starts over from its first line.
    ///
    /// Tasks of other sources that were under them become top-level tasks until the tasks
    /// start again.
    pub fn restart(&self, source: &str) {
        if self.inner.live {
            lock(&self.inner.shared.screen).restart(source);
        }
    }

    /// Prints text above the tree.
    ///
    /// The bytes may be anything a program writes to stdout or stderr, and may end in the
    /// middle of a line. They are printed once their line is complete, in the order they were
    /// given, with the stdout and stderr of a program sharing one stream. A line of more than
    /// 64 KiB is printed without waiting for its newline.
    pub fn print(&self, bytes: &[u8]) {
        let print_now = lock(&self.inner.shared.screen).print(bytes);
        if print_now {
            self.inner.shared.write();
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
    use std::io::{self, Write};
    use std::sync::{Arc, Mutex, PoisonError};

    #[derive(Clone, Default)]
    struct Output(Arc<Mutex<Vec<u8>>>);

    impl Output {
        /// What was written since the last call, without escape sequences.
        fn plain(&self) -> String {
            let bytes = std::mem::take(&mut *self.0.lock().unwrap());
            let text = String::from_utf8_lossy(&bytes).into_owned();
            let mut plain = String::new();
            let mut chars = text.chars();
            while let Some(c) = chars.next() {
                match c {
                    '\x1b' => {
                        for c in chars.by_ref().skip(1) {
                            if ('@'..='~').contains(&c) {
                                break;
                            }
                        }
                    }
                    '\r' => {}
                    c => plain.push(c),
                }
            }
            plain
        }

        fn raw(&self) -> Vec<u8> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }
    }

    impl Write for Output {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let mut buffer = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            buffer.write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn view(live: bool) -> (LiveTree, Output) {
        let out = Output::default();
        (LiveTree::new(Box::new(out.clone()), live), out)
    }

    fn draw(tree: &LiveTree) {
        tree.inner.shared.write();
    }

    fn process(origin: &str, parent: Option<&str>) -> String {
        let parent = parent.map_or(String::new(), |parent| format!(r#","parent":"{parent}""#));
        format!(r#"{{"type":"process","version":1,"origin":"{origin}","pid":1{parent},"time":0}}"#)
    }

    fn start(task: &str, parent: Option<&str>, name: &str) -> String {
        let parent = parent.map_or(String::new(), |parent| format!(r#","parent":"{parent}""#));
        format!(r#"{{"type":"task_start","task":"{task}"{parent},"name":"{name}","time":0}}"#)
    }

    fn end(task: &str) -> String {
        format!(
            r#"{{"type":"task_end","task":"{task}","outcome":"succeeded","duration":1.5,"time":1}}"#
        )
    }

    fn push_all(tree: &LiveTree, source: &str, lines: &[String]) {
        for line in lines {
            tree.push(source, line);
        }
    }

    #[test]
    fn frame_nests_tasks_of_other_processes() {
        let (tree, out) = view(true);
        push_all(
            &tree,
            "job",
            &[process("a", None), start("a.1", None, "release")],
        );
        push_all(
            &tree,
            "job",
            &[
                process("b", Some("a.1")),
                start("b.1", None, "upload"),
                start("b.2", Some("b.1"), "push"),
            ],
        );
        draw(&tree);
        let text = out.plain();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        assert!(lines[0].starts_with("release  … "), "{text}");
        assert!(lines[1].starts_with("└─ upload  … "), "{text}");
        assert!(lines[2].starts_with("   └─ push  … "), "{text}");
    }

    #[test]
    fn frame_replaces_the_last_one() {
        let (tree, out) = view(true);
        tree.push("job", &start("a.1", None, "release"));
        draw(&tree);
        out.raw();
        draw(&tree);
        let raw = String::from_utf8(out.raw()).unwrap();
        assert!(raw.starts_with("\x1b[1A\r\x1b[J"), "{raw:?}");
    }

    #[test]
    fn task_waits_for_a_parent_from_another_source() {
        let (tree, out) = view(true);
        tree.push("child", &start("b.1", Some("a.1"), "upload"));
        draw(&tree);
        assert!(out.plain().starts_with("upload  … "));

        tree.push("host", &start("a.1", None, "release"));
        draw(&tree);
        let text = out.plain();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].starts_with("release  … "), "{text}");
        assert!(lines[1].starts_with("└─ upload  … "), "{text}");
    }

    #[test]
    fn tree_is_printed_when_its_root_ends() {
        let (tree, out) = view(true);
        push_all(
            &tree,
            "job",
            &[
                start("a.1", None, "release"),
                start("a.2", Some("a.1"), "build"),
            ],
        );
        push_all(&tree, "job", &[end("a.2"), end("a.1")]);
        let text = out.plain();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].starts_with("release  ✓ 1.50s"), "{text}");
        assert!(lines[1].starts_with("└─ build  ✓ 1.50s"), "{text}");
        draw(&tree);
        assert_eq!(out.plain(), "");
    }

    #[test]
    fn printed_text_goes_above_the_frame() {
        let (tree, out) = view(true);
        tree.push("job", &start("a.1", None, "release"));
        tree.print(b"first\nsecond\n");
        let text = out.plain();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(&lines[..2], ["first", "second"], "{text}");
        assert!(lines[2].starts_with("release  … "), "{text}");
    }

    #[test]
    fn a_line_without_its_newline_is_not_printed() {
        let (tree, out) = view(true);
        tree.push("job", &start("a.1", None, "release"));
        tree.print(b"first\nhal");
        out.plain();

        tree.print(b"f of a ");
        draw(&tree);

        let text = out.plain();
        assert!(text.starts_with("release  … "), "{text}");
        assert!(!text.contains("hal"), "{text}");
    }

    #[test]
    fn a_held_line_is_printed_with_its_newline() {
        let (tree, out) = view(true);
        tree.push("job", &start("a.1", None, "release"));
        tree.print(b"half of ");
        out.plain();

        tree.print(b"a line\nnext");

        let text = out.plain();
        assert!(text.starts_with("half of a line\nrelease  … "), "{text}");
        assert!(!text.contains("next"), "{text}");
    }

    #[test]
    fn held_text_is_written_when_the_last_clone_is_dropped() {
        let (tree, out) = view(true);
        let other = tree.clone();
        tree.push("job", &start("a.1", None, "release"));
        tree.print(b"done\nprompt: ");
        out.raw();
        drop(tree);
        assert_eq!(out.plain(), "");
        drop(other);
        let raw = String::from_utf8(out.raw()).unwrap();
        assert_eq!(raw, "\x1b[1A\r\x1b[Jprompt: ");
    }

    #[test]
    fn bytes_that_are_not_text_are_printed_as_they_are() {
        let (tree, out) = view(true);
        tree.print(b"\xc3\xa9\xc3\xa9 \xff\xfe\n");
        assert_eq!(out.raw(), b"\xc3\xa9\xc3\xa9 \xff\xfe\n");
    }

    #[test]
    fn restart_forgets_one_source() {
        let (tree, out) = view(true);
        tree.push("one", &start("a.1", None, "first"));
        tree.push("two", &start("b.1", None, "second"));

        tree.restart("one");

        draw(&tree);
        let text = out.plain();
        assert!(text.starts_with("second  … "), "{text}");
        assert_eq!(text.lines().count(), 1, "{text}");
    }

    #[test]
    fn a_source_can_start_over_with_the_same_ids() {
        let (tree, out) = view(true);
        tree.push("one", &start("a.1", None, "first"));
        tree.push("two", &start("b.1", None, "second"));
        tree.restart("one");

        tree.push("one", &start("a.1", None, "again"));

        draw(&tree);
        let text = out.plain();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].starts_with("second  … "), "{text}");
        assert!(lines[1].starts_with("again  … "), "{text}");
    }

    #[test]
    fn restart_leaves_tasks_of_other_sources_without_a_parent() {
        let (tree, out) = view(true);
        tree.push("host", &start("a.1", None, "release"));
        tree.push("child", &start("b.1", Some("a.1"), "upload"));

        tree.restart("host");

        draw(&tree);
        let text = out.plain();
        assert!(text.starts_with("upload  … "), "{text}");
        assert_eq!(text.lines().count(), 1, "{text}");
    }

    #[test]
    fn tasks_are_nested_again_when_their_parent_starts_again() {
        let (tree, out) = view(true);
        tree.push("host", &start("a.1", None, "release"));
        tree.push("child", &start("b.1", Some("a.1"), "upload"));
        tree.restart("host");

        tree.push("host", &start("a.1", None, "release"));

        draw(&tree);
        let text = out.plain();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].starts_with("release  … "), "{text}");
        assert!(lines[1].starts_with("└─ upload  … "), "{text}");
    }

    #[test]
    fn nothing_of_the_tree_is_written_without_a_terminal() {
        let (tree, out) = view(false);
        push_all(&tree, "job", &[start("a.1", None, "release"), end("a.1")]);
        draw(&tree);
        assert_eq!(out.raw(), b"");

        tree.print(b"one\ntwo");
        assert_eq!(out.raw(), b"one\ntwo");
    }

    #[test]
    fn lines_that_cannot_be_read_are_ignored() {
        let (tree, out) = view(true);
        tree.push("job", "");
        tree.push("job", "not json");
        tree.push("job", r#"{"type":"from_the_future"}"#);
        draw(&tree);
        assert_eq!(out.raw(), b"");
    }

    #[test]
    fn tasks_of_a_newer_format_are_ignored() {
        let (tree, out) = view(true);
        tree.push(
            "job",
            r#"{"type":"process","version":99,"origin":"z","pid":1,"time":0}"#,
        );
        tree.push("job", &start("z.1", None, "future"));
        tree.push("job", &start("a.1", None, "now"));
        draw(&tree);
        let text = out.plain();
        assert!(text.starts_with("now  … "), "{text}");
        assert!(!text.contains("future"), "{text}");
    }

    #[test]
    fn metrics_and_outputs_without_a_task_are_printed() {
        let (tree, out) = view(true);
        tree.push(
            "job",
            r#"{"type":"metric","origin":"a","name":"rows","value":12,"time":0}"#,
        );
        tree.push(
            "job",
            r#"{"type":"output","origin":"a","name":"table","value":"users","time":0}"#,
        );
        assert_eq!(out.plain(), "= rows=12\n→ table=users\n");
    }

    #[test]
    fn updates_metrics_and_outputs_show_on_their_task() {
        let (tree, out) = view(true);
        push_all(
            &tree,
            "job",
            &[
                start("a.1", None, "load"),
                r#"{"type":"task_update","task":"a.1","done":3,"total":12,"time":0}"#.to_owned(),
                r#"{"type":"metric","task":"a.1","name":"rows","value":12,"better":"higher","time":0}"#.to_owned(),
                r#"{"type":"output","task":"a.1","name":"table","value":"users","time":0}"#.to_owned(),
            ],
        );
        draw(&tree);
        let text = out.plain();
        assert!(
            text.trim_end()
                .ends_with("█████░░░░░░░░░░░░░░░ 3/12  rows=12 ↑  → table=users"),
            "{text}"
        );
    }

    #[test]
    fn finished_tasks_are_not_kept() {
        let (tree, out) = view(true);
        tree.push("job", &start("a.1", None, "load"));
        for index in 0..3000 {
            let task = format!("a.{}", index + 2);
            tree.push("job", &start(&task, Some("a.1"), "file"));
            tree.push("job", &end(&task));
        }
        draw(&tree);
        let text = out.plain();
        assert_eq!(text.lines().count(), 4, "{text}");
        assert!(text.contains("✓ 2998 done"), "{text}");
    }
}
