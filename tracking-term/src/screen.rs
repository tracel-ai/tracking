use crate::render::{self, Mode};
use crate::tree::Tree;
use std::fmt::Write as _;
use tracking_core::record::Record;

/// Maximum number of lines in a live frame. Taller frames could scroll off and not be erased.
const FRAME_LINES: usize = 20;

/// What the terminal shows: the open tasks, and lines waiting to be printed above them.
pub(crate) struct Screen {
    tree: Tree,
    /// Whether to draw the open tasks.
    live: bool,
    /// Lines in the last frame, erased before the next one.
    frame_lines: usize,
    /// Lines to print above the next frame.
    pending: Vec<String>,
}

impl Screen {
    pub(crate) fn new(live: bool) -> Screen {
        Screen {
            tree: Tree::default(),
            live,
            frame_lines: 0,
            pending: Vec::new(),
        }
    }

    /// Updates the tree. Returns `true` if there are lines to print now.
    pub(crate) fn on_record(&mut self, record: &Record) -> bool {
        match record {
            Record::TaskStart(view) => self.tree.start(view),
            Record::TaskEnd(end) => {
                if let Some(root) = self.tree.end(end) {
                    let lines = render::tree(&self.tree, root, Mode::Final);
                    self.tree.remove_root(root);
                    self.pending.extend(lines);
                }
            }
            Record::Metric(metric) => {
                if !self.tree.metric(metric) {
                    self.pending.push(render::loose_metric(metric));
                }
            }
            Record::Output(output) => {
                if !self.tree.output(output) {
                    self.pending.push(render::loose_output(output));
                }
            }
            Record::Event(event) => self.tree.event(event),
            _ => {}
        }
        !self.pending.is_empty()
    }

    /// Returns the text that replaces the last frame with the pending lines and a new
    /// frame.
    pub(crate) fn draw(&mut self) -> String {
        let mut text = String::new();
        if self.frame_lines > 0 {
            // Move to the start of the last frame and clear to the end of the screen.
            let _ = write!(text, "\x1b[{}A\r\x1b[J", self.frame_lines);
        }
        for line in self.pending.drain(..) {
            text.push_str(&line);
            text.push('\n');
        }
        self.frame_lines = 0;
        let frame = if self.live { self.frame() } else { Vec::new() };
        if !frame.is_empty() {
            self.frame_lines = frame.len();
            // Turn off line wrapping so each line takes exactly one row.
            text.push_str("\x1b[?7l");
            for line in frame {
                text.push_str(&line);
                text.push('\n');
            }
            text.push_str("\x1b[?7h");
        }
        text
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
