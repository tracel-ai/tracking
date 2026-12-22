use crate::local;
use crate::render::{self, Mode};
use crate::sources::Sources;
use crate::tree::{Notice, Tree};
use std::io::Write as _;
use tracking_core::record::Record;

/// Maximum number of lines in a live frame. Taller frames could scroll off and not be erased.
const FRAME_LINES: usize = 20;

/// The most bytes of a line held while waiting for its newline. A longer line is printed as
/// it is, followed by a newline.
const HELD_BYTES: usize = 64 * 1024;

/// The stream a program wrote text to.
#[derive(Clone, Copy, Debug)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// What the terminal shows: the open tasks, and text waiting to be printed above them.
pub struct Screen {
    tree: Tree,
    sources: Sources,
    /// Whether to draw the open tasks.
    live: bool,
    /// How many callers are writing to the terminal themselves. No frame is drawn meanwhile.
    suspended: usize,
    /// Lines in the last frame, erased before the next one.
    frame_lines: usize,
    /// Whole lines to print above the next frame.
    pending: Vec<u8>,
    /// For each stream, the start of a line whose newline hasn't come. It is printed once the
    /// newline does, so a frame is never drawn after half a line, and the text of one stream
    /// never lands in the middle of a line of the other.
    held: [Vec<u8>; 2],
}

impl Screen {
    pub fn new(live: bool) -> Screen {
        Screen {
            tree: Tree::default(),
            sources: Sources::default(),
            live,
            suspended: 0,
            frame_lines: 0,
            pending: Vec::new(),
            held: [Vec::new(), Vec::new()],
        }
    }

    /// Updates the tree. Returns `true` if there is text to print now.
    pub fn on_record(&mut self, record: &Record) -> bool {
        let notice = local::apply(&mut self.tree, record);
        self.show(notice)
    }

    /// Updates the tree with a line of a report. Returns `true` if there is text to print
    /// now.
    pub fn push(&mut self, source: &str, line: &str) -> bool {
        let notice = self.sources.apply(&mut self.tree, source, line);
        self.show(notice)
    }

    /// Forgets the tasks of a source. Returns `true` if there is text to print now.
    pub fn restart(&mut self, source: &str) -> bool {
        let notices = self.sources.restart(&mut self.tree, source);
        self.show_all(notices)
    }

    /// Ends the open tasks of a source as unfinished. Returns `true` if there is text to print
    /// now.
    pub fn close(&mut self, source: &str) -> bool {
        let notices = self.sources.close(&mut self.tree, source);
        self.show_all(notices)
    }

    /// Adds text to print above the next frame. Returns `true` if there is text to print now.
    ///
    /// Only whole lines are printed: the rest waits for its newline.
    pub fn print(&mut self, stream: Stream, bytes: &[u8]) -> bool {
        let held = &mut self.held[stream as usize];
        held.extend_from_slice(bytes);
        match held.iter().rposition(|&byte| byte == b'\n') {
            Some(newline) => self.pending.extend(held.drain(..=newline)),
            None if held.len() > HELD_BYTES => {
                self.pending.append(held);
                self.pending.push(b'\n');
            }
            None => {}
        }
        !self.pending.is_empty()
    }

    /// Draws no frame until [`resume`](Screen::resume) is called as many times. Returns the
    /// text that erases the last one, with the pending text.
    pub fn suspend(&mut self) -> Vec<u8> {
        self.suspended += 1;
        self.draw()
    }

    /// Ends one [`suspend`](Screen::suspend). Returns the text that draws the frame again.
    pub fn resume(&mut self) -> Vec<u8> {
        self.suspended -= 1;
        self.draw()
    }

    /// Returns the text that replaces the last frame with the pending text and a new frame.
    pub fn draw(&mut self) -> Vec<u8> {
        let mut text = self.erase();
        text.append(&mut self.pending);
        let drawn = self.live && self.suspended == 0;
        let frame = if drawn { self.frame() } else { Vec::new() };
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

    /// Returns the text that replaces the last frame with everything waiting to be printed:
    /// the trees of the tasks still open, as unfinished, and the held start of each stream's
    /// line. Nothing is drawn after it.
    pub fn finish(&mut self) -> Vec<u8> {
        let notices = self.sources.close_all(&mut self.tree);
        self.show_all(notices);
        self.live = false;
        let mut text = self.erase();
        text.append(&mut self.pending);
        let [stdout, stderr] = &mut self.held;
        let separator: &[u8] = if stdout.is_empty() || stderr.is_empty() {
            b""
        } else {
            b"\n"
        };
        text.append(stdout);
        text.extend_from_slice(separator);
        text.append(stderr);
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

    fn show_all(&mut self, notices: Vec<Notice>) -> bool {
        for notice in notices {
            self.show(Some(notice));
        }
        !self.pending.is_empty()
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
    use super::{FRAME_LINES, HELD_BYTES, Screen, Stream};
    use crate::render::{self, Mode};
    use crate::testing::{self, plain, untimed};

    fn drawn(screen: &mut Screen) -> String {
        plain(&screen.draw())
    }

    fn live_frame(screen: &Screen) -> String {
        let roots = screen.tree.roots().iter();
        let lines: Vec<String> = roots
            .flat_map(|&root| render::tree(&screen.tree, root, Mode::Live))
            .collect();
        untimed(&lines.join("\n"))
    }

    fn with_open_task(live: bool) -> Screen {
        let mut screen = Screen::new(live);
        screen.push("job", &testing::start("a.1", None, "build"));
        screen
    }

    #[test]
    fn a_line_without_its_newline_is_held() {
        let mut screen = Screen::new(true);
        screen.print(Stream::Stdout, b"abc");

        assert_eq!(drawn(&mut screen), "");
    }

    #[test]
    fn a_held_line_is_printed_once_its_newline_comes() {
        let mut screen = Screen::new(true);
        screen.print(Stream::Stdout, b"ab");
        screen.print(Stream::Stdout, b"c\nde");

        assert_eq!(drawn(&mut screen), "abc\n");
    }

    #[test]
    fn print_of_a_partial_line_has_nothing_to_write() {
        let mut screen = Screen::new(true);

        assert!(!screen.print(Stream::Stdout, b"abc"));
    }

    #[test]
    fn print_of_a_whole_line_has_text_to_write() {
        let mut screen = Screen::new(true);

        assert!(screen.print(Stream::Stdout, b"abc\n"));
    }

    #[test]
    fn a_line_over_the_limit_is_printed_with_a_newline() {
        let mut screen = Screen::new(true);
        screen.print(Stream::Stdout, &vec![b'x'; HELD_BYTES + 1]);

        assert_eq!(
            drawn(&mut screen),
            format!("{}\n", "x".repeat(HELD_BYTES + 1))
        );
    }

    #[test]
    fn bytes_that_are_not_text_are_kept() {
        let mut screen = Screen::new(true);
        screen.print(Stream::Stdout, b"\xff\xfe\n");

        assert_eq!(screen.draw(), b"\xff\xfe\n");
    }

    #[test]
    fn the_held_line_of_one_stream_does_not_hold_back_the_other() {
        let mut screen = Screen::new(true);
        screen.print(Stream::Stdout, b"ab");

        screen.print(Stream::Stderr, b"cd\n");

        assert_eq!(drawn(&mut screen), "cd\n");
    }

    #[test]
    fn the_lines_of_two_streams_are_not_spliced() {
        let mut screen = Screen::new(true);
        screen.print(Stream::Stdout, b"a");
        screen.print(Stream::Stderr, b"x\n");

        screen.print(Stream::Stdout, b"b\n");

        assert_eq!(drawn(&mut screen), "x\nab\n");
    }

    #[test]
    fn open_tasks_are_drawn_as_a_frame() {
        let mut screen = with_open_task(true);

        assert_eq!(untimed(&drawn(&mut screen)), live_frame(&screen));
    }

    #[test]
    fn a_frame_without_open_tasks_is_empty() {
        let mut screen = Screen::new(true);

        assert_eq!(screen.draw(), b"");
    }

    #[test]
    fn a_frame_replaces_the_last_one() {
        let mut screen = with_open_task(true);
        screen.push("job", &testing::start("a.2", Some("a.1"), "compile"));
        screen.draw();

        let text = screen.draw();

        assert!(text.starts_with(b"\x1b[2A\r\x1b[J"));
    }

    #[test]
    fn the_erase_counts_the_frame_and_not_the_text_printed_since() {
        let mut screen = with_open_task(true);
        screen.draw();
        screen.print(Stream::Stdout, b"one\ntwo\nthree\n");

        let text = screen.draw();

        assert!(text.starts_with(b"\x1b[1A\r\x1b[J"));
    }

    #[test]
    fn suspend_erases_the_frame() {
        let mut screen = with_open_task(true);
        screen.draw();

        assert_eq!(screen.suspend(), b"\x1b[1A\r\x1b[J");
    }

    #[test]
    fn no_frame_is_drawn_while_suspended() {
        let mut screen = with_open_task(true);
        screen.suspend();

        assert_eq!(screen.draw(), b"");
    }

    #[test]
    fn an_ended_root_is_printed_while_suspended() {
        let mut screen = with_open_task(true);
        screen.suspend();
        screen.push("job", &testing::end("a.1"));

        assert!(drawn(&mut screen).contains("build"));
    }

    #[test]
    fn resume_draws_the_frame_again() {
        let mut screen = with_open_task(true);
        screen.suspend();

        let text = plain(&screen.resume());

        assert!(text.contains("build"));
    }

    #[test]
    fn the_frame_waits_for_everyone_who_suspended_it() {
        let mut screen = with_open_task(true);
        screen.suspend();
        screen.suspend();

        assert_eq!(screen.resume(), b"");
    }

    #[test]
    fn a_frame_with_too_many_lines_is_cut_short() {
        let mut screen = Screen::new(true);
        for index in 0..FRAME_LINES + 5 {
            screen.push("job", &testing::start(&format!("a.{index}"), None, "task"));
        }

        let text = drawn(&mut screen);

        assert_eq!(text.lines().last(), Some("… 6 more lines"));
    }

    #[test]
    fn an_ended_root_is_printed_as_a_tree() {
        let mut screen = with_open_task(true);
        screen.push("job", &testing::end("a.1"));

        assert!(drawn(&mut screen).contains("build"));
    }

    #[test]
    fn an_ended_root_is_printed_once() {
        let mut screen = with_open_task(true);
        screen.push("job", &testing::end("a.1"));
        screen.draw();

        assert_eq!(screen.draw(), b"");
    }

    #[test]
    fn push_of_an_ended_root_has_text_to_write() {
        let mut screen = with_open_task(true);

        assert!(screen.push("job", &testing::end("a.1")));
    }

    #[test]
    fn a_metric_outside_every_task_is_printed_as_a_line() {
        let mut screen = Screen::new(true);
        screen.push("job", &testing::metric(None, "rows", 12.0));

        assert!(drawn(&mut screen).contains("rows"));
    }

    #[test]
    fn without_a_terminal_no_frame_is_drawn() {
        let mut screen = with_open_task(false);

        assert_eq!(screen.draw(), b"");
    }

    #[test]
    fn without_a_terminal_an_ended_root_is_printed() {
        let mut screen = with_open_task(false);
        screen.push("job", &testing::end("a.1"));

        assert!(drawn(&mut screen).contains("build"));
    }

    #[test]
    fn without_a_terminal_a_metric_outside_every_task_is_printed() {
        let mut screen = Screen::new(false);
        screen.push("job", &testing::metric(None, "rows", 12.0));

        assert!(drawn(&mut screen).contains("rows"));
    }

    #[test]
    fn without_a_terminal_an_output_outside_every_task_is_printed() {
        let mut screen = Screen::new(false);
        screen.push("job", &testing::output(None, "table", "users"));

        assert!(drawn(&mut screen).contains("table"));
    }

    #[test]
    fn restart_prints_the_root_that_only_waited_for_the_forgotten_tasks() {
        let mut screen = Screen::new(true);
        screen.push("host", &testing::start("a.1", None, "host"));
        screen.push("child", &testing::start("b.1", Some("a.1"), "child"));
        screen.push("host", &testing::end("a.1"));

        let print_now = screen.restart("child");

        assert!(print_now);
        assert!(drawn(&mut screen).contains("host"));
    }

    #[test]
    fn close_prints_the_open_tasks_of_the_source() {
        let mut screen = with_open_task(true);

        let print_now = screen.close("job");

        assert!(print_now);
        assert!(drawn(&mut screen).contains("build"));
    }

    #[test]
    fn finish_prints_the_tasks_still_open() {
        let mut screen = with_open_task(true);

        assert!(plain(&screen.finish()).contains("build"));
    }

    #[test]
    fn finish_erases_the_frame() {
        let mut screen = with_open_task(true);
        screen.draw();

        assert!(screen.finish().starts_with(b"\x1b[1A\r\x1b[J"));
    }

    #[test]
    fn finish_writes_the_held_line_last() {
        let mut screen = with_open_task(true);
        screen.print(Stream::Stdout, b"prompt: ");

        assert!(screen.finish().ends_with(b"prompt: "));
    }

    #[test]
    fn finish_keeps_the_held_lines_of_two_streams_apart() {
        let mut screen = Screen::new(true);
        screen.print(Stream::Stdout, b"a");
        screen.print(Stream::Stderr, b"b");

        assert_eq!(screen.finish(), b"a\nb");
    }

    #[test]
    fn nothing_is_drawn_after_finish() {
        let mut screen = Screen::new(true);
        screen.finish();
        screen.push("job", &testing::start("a.1", None, "build"));

        assert_eq!(screen.draw(), b"");
    }
}
