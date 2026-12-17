use crate::local;
use crate::render::{self, Mode};
use crate::sources::Sources;
use crate::tree::{Notice, Tree};
use std::io::Write as _;
use tracking_core::record::Record;
use tracking_jsonl::format::Line;

/// Maximum number of lines in a live frame. Taller frames could scroll off and not be erased.
const FRAME_LINES: usize = 20;

/// The most bytes of a line held while waiting for its newline. A longer line is printed as
/// it is, followed by a newline.
const HELD_BYTES: usize = 64 * 1024;

/// What the terminal shows: the open tasks, and text waiting to be printed above them.
pub struct Screen {
    tree: Tree,
    sources: Sources,
    /// Whether to draw the open tasks.
    live: bool,
    /// Lines in the last frame, erased before the next one.
    frame_lines: usize,
    /// Whole lines to print above the next frame.
    pending: Vec<u8>,
    /// The start of a line whose newline hasn't come. It is printed once it does, so a frame
    /// is never drawn after half a line.
    held: Vec<u8>,
}

impl Screen {
    pub fn new(live: bool) -> Screen {
        Screen {
            tree: Tree::default(),
            sources: Sources::default(),
            live,
            frame_lines: 0,
            pending: Vec::new(),
            held: Vec::new(),
        }
    }

    /// Updates the tree. Returns `true` if there is text to print now.
    pub fn on_record(&mut self, record: &Record) -> bool {
        let notice = local::apply(&mut self.tree, record);
        self.show(notice)
    }

    /// Updates the tree with a line of a report. Returns `true` if there is text to print
    /// now.
    pub fn push(&mut self, source: &str, line: Line) -> bool {
        let notice = self.sources.apply(&mut self.tree, source, line);
        self.show(notice)
    }

    /// Forgets the tasks of a source.
    pub fn restart(&mut self, source: &str) {
        self.sources.restart(&mut self.tree, source);
    }

    /// Adds text to print above the next frame. Returns `true` if there is text to print
    /// now.
    ///
    /// While the open tasks are drawn, only whole lines are printed: the rest waits for its
    /// newline.
    pub fn print(&mut self, bytes: &[u8]) -> bool {
        if !self.live {
            self.pending.extend_from_slice(bytes);
            return !self.pending.is_empty();
        }
        self.held.extend_from_slice(bytes);
        match self.held.iter().rposition(|&byte| byte == b'\n') {
            Some(newline) => self.pending.extend(self.held.drain(..=newline)),
            None if self.held.len() > HELD_BYTES => {
                self.pending.append(&mut self.held);
                self.pending.push(b'\n');
            }
            None => {}
        }
        !self.pending.is_empty()
    }

    /// Returns the text that replaces the last frame with the pending text and a new frame.
    pub fn draw(&mut self) -> Vec<u8> {
        let mut text = self.erase();
        text.append(&mut self.pending);
        let frame = if self.live { self.frame() } else { Vec::new() };
        if !frame.is_empty() {
            self.frame_lines = frame.len();
            // Turn off line wrapping so each line takes exactly one row.
            text.extend_from_slice(b"\x1b[?7l");
            for line in frame {
                text.extend_from_slice(line.as_bytes());
                text.push(b'\n');
            }
            text.extend_from_slice(b"\x1b[?7h");
        }
        text
    }

    /// Returns the text that replaces the last frame with everything waiting to be printed,
    /// the held start of a line included. Nothing is drawn after it.
    pub fn finish(&mut self) -> Vec<u8> {
        self.live = false;
        let mut text = self.erase();
        text.append(&mut self.pending);
        text.append(&mut self.held);
        text
    }

    /// Returns the text that moves to the start of the last frame and clears to the end of
    /// the screen.
    fn erase(&mut self) -> Vec<u8> {
        let mut text = Vec::new();
        if self.frame_lines > 0 {
            let _ = write!(text, "\x1b[{}A\r\x1b[J", self.frame_lines);
        }
        self.frame_lines = 0;
        text
    }

    fn show(&mut self, notice: Option<Notice>) -> bool {
        match notice {
            Some(Notice::Ended(root)) => {
                let lines = render::tree(&self.tree, root, Mode::Final);
                self.tree.remove_root(root);
                for line in lines {
                    self.line(&line);
                }
            }
            Some(Notice::Loose(text)) => self.line(&text),
            None => {}
        }
        !self.pending.is_empty()
    }

    fn line(&mut self, text: &str) {
        self.pending.extend_from_slice(text.as_bytes());
        self.pending.push(b'\n');
    }

    fn frame(&self) -> Vec<String> {
        let roots = self.tree.roots().iter();
        let mut lines: Vec<String> = roots
            .flat_map(|&root| render::tree(&self.tree, root, Mode::Live))
            .collect();
        if lines.len() > FRAME_LINES {
            let left_out = lines.len() - (FRAME_LINES - 1);
            lines.truncate(FRAME_LINES - 1);
            lines.push(format!("… {left_out} more lines"));
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::{FRAME_LINES, HELD_BYTES, Screen};
    use crate::testing::{self, plain, untimed};

    fn drawn(screen: &mut Screen) -> String {
        plain(&screen.draw())
    }

    #[test]
    fn a_line_without_its_newline_is_held() {
        let mut screen = Screen::new(true);
        screen.print(b"abc");

        assert_eq!(drawn(&mut screen), "");
    }

    #[test]
    fn a_held_line_is_printed_once_its_newline_comes() {
        let mut screen = Screen::new(true);
        screen.print(b"ab");
        screen.print(b"c\nde");

        assert_eq!(drawn(&mut screen), "abc\n");
    }

    #[test]
    fn print_of_a_partial_line_has_nothing_to_write() {
        let mut screen = Screen::new(true);

        assert!(!screen.print(b"abc"));
    }

    #[test]
    fn print_of_a_whole_line_has_text_to_write() {
        let mut screen = Screen::new(true);

        assert!(screen.print(b"abc\n"));
    }

    #[test]
    fn a_line_over_the_limit_is_printed_with_a_newline() {
        let mut screen = Screen::new(true);
        screen.print(&vec![b'x'; HELD_BYTES + 1]);

        assert_eq!(
            drawn(&mut screen),
            format!("{}\n", "x".repeat(HELD_BYTES + 1))
        );
    }

    #[test]
    fn without_a_terminal_text_is_passed_through_as_it_comes() {
        let mut screen = Screen::new(false);
        screen.print(b"ab");

        assert_eq!(screen.draw(), b"ab");
    }

    #[test]
    fn bytes_that_are_not_text_are_kept() {
        let mut screen = Screen::new(true);
        screen.print(b"\xff\xfe\n");

        assert_eq!(screen.draw(), b"\xff\xfe\n");
    }

    #[test]
    fn open_tasks_are_drawn_as_a_frame() {
        let mut screen = Screen::new(true);
        screen.push("job", testing::start("a.1", None, "build"));

        assert_eq!(untimed(&drawn(&mut screen)), "build  … T");
    }

    #[test]
    fn a_frame_without_open_tasks_is_empty() {
        let mut screen = Screen::new(true);

        assert_eq!(screen.draw(), b"");
    }

    #[test]
    fn a_frame_replaces_the_last_one() {
        let mut screen = Screen::new(true);
        screen.push("job", testing::start("a.1", None, "build"));
        screen.push("job", testing::start("a.2", Some("a.1"), "compile"));
        screen.draw();

        let text = screen.draw();

        assert!(text.starts_with(b"\x1b[2A\r\x1b[J"));
    }

    #[test]
    fn a_frame_with_too_many_lines_is_cut_short() {
        let mut screen = Screen::new(true);
        for index in 0..FRAME_LINES + 5 {
            screen.push("job", testing::start(&format!("a.{index}"), None, "task"));
        }

        let text = drawn(&mut screen);

        assert_eq!(text.lines().last(), Some("… 6 more lines"));
    }

    #[test]
    fn an_ended_root_is_printed_as_a_tree() {
        let mut screen = Screen::new(true);
        screen.push("job", testing::start("a.1", None, "build"));
        screen.push("job", testing::end("a.1"));

        assert_eq!(untimed(&drawn(&mut screen)), "build  ✓ T");
    }

    #[test]
    fn an_ended_root_is_printed_once() {
        let mut screen = Screen::new(true);
        screen.push("job", testing::start("a.1", None, "build"));
        screen.push("job", testing::end("a.1"));
        screen.draw();

        assert_eq!(screen.draw(), b"");
    }

    #[test]
    fn push_of_an_ended_root_has_text_to_write() {
        let mut screen = Screen::new(true);
        screen.push("job", testing::start("a.1", None, "build"));

        assert!(screen.push("job", testing::end("a.1")));
    }

    #[test]
    fn a_metric_outside_every_task_is_printed_as_a_line() {
        let mut screen = Screen::new(true);
        screen.push("job", testing::metric(None, "rows", 12.0));

        assert_eq!(drawn(&mut screen), "= rows=12\n");
    }

    #[test]
    fn finish_replaces_the_frame_with_the_held_line() {
        let mut screen = Screen::new(true);
        screen.push("job", testing::start("a.1", None, "build"));
        screen.draw();
        screen.print(b"prompt: ");

        assert_eq!(screen.finish(), b"\x1b[1A\r\x1b[Jprompt: ");
    }

    #[test]
    fn nothing_is_drawn_after_finish() {
        let mut screen = Screen::new(true);
        screen.finish();
        screen.push("job", testing::start("a.1", None, "build"));

        assert_eq!(screen.draw(), b"");
    }
}
