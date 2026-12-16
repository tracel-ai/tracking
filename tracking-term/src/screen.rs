use crate::render::{self, Mode};
use crate::tree::Tree;
use std::fmt::Write as _;
use std::io::Write;
use tracking_core::event::Event;

/// Maximum number of lines in a live frame. Taller frames could scroll off and not be erased.
const FRAME_LINES: usize = 20;

pub(crate) struct Screen {
    tree: Tree,
    out: Box<dyn Write + Send>,
    /// Whether to draw the open tasks.
    live: bool,
    /// Lines in the last frame, erased before the next write.
    frame_lines: usize,
    /// Lines to print once no measured region is open.
    pending: Vec<String>,
}

impl Screen {
    pub(crate) fn new(out: Box<dyn Write + Send>, live: bool) -> Screen {
        Screen {
            tree: Tree::default(),
            out,
            live,
            frame_lines: 0,
            pending: Vec::new(),
        }
    }

    pub(crate) fn on_event(&mut self, event: &Event) {
        match event {
            Event::Start(view) => self.tree.start(view),
            Event::End(end) => {
                if self.tree.end(end) {
                    let lines = render::tree(&self.tree, end.task, Mode::Final);
                    self.tree.remove_root(end.task);
                    self.pending.extend(lines);
                }
            }
            Event::Metric(metric) => {
                if !self.tree.metric(metric) {
                    self.pending.push(render::loose_metric(metric));
                }
            }
            Event::Point(point) => self.tree.point(point),
            Event::Artifact(artifact) => self.tree.artifact(artifact),
            _ => {}
        }
        if !self.pending.is_empty() {
            self.write();
        }
    }

    /// Replaces the last frame with the pending lines and a new frame. Does nothing while a
    /// measured region is open.
    pub(crate) fn write(&mut self) {
        if self.tree.is_measuring() {
            return;
        }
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
        if text.is_empty() {
            return;
        }
        let _ = self.out.write_all(text.as_bytes());
        let _ = self.out.flush();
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
    use super::Screen;
    use std::io::{self, Write};
    use std::sync::{Arc, Mutex, PoisonError};
    use tracking::Subscriber;
    use tracking::event::Event;

    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct Fixture(Mutex<Screen>);

    impl Subscriber for Fixture {
        fn on_event(&self, event: &Event) {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .on_event(event);
        }
    }

    #[test]
    fn prints_tree_when_root_ends() {
        let out = Shared::default();
        let screen = Screen::new(Box::new(out.clone()), false);
        tracking::with_subscriber(Fixture(Mutex::new(screen)), || {
            let _job = tracking::task("job").entered();
            let _step = tracking::task("step").entered();
            tracking::metric("accuracy").higher_is_better().record(0.9);
        });
        let text = String::from_utf8(out.0.lock().unwrap().clone()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(lines[0].starts_with("job  ✓ "), "{text}");
        assert!(lines[1].starts_with("└─ step  ✓ "), "{text}");
        assert!(lines[1].ends_with("accuracy=0.9 ↑"), "{text}");
    }

    #[test]
    fn quiet_while_measuring() {
        let out = Shared::default();
        let screen = Screen::new(Box::new(out.clone()), true);
        tracking::with_subscriber(Fixture(Mutex::new(screen)), || {
            let measured = tracking::measure("matmul").entered();
            tracking::metric("loose").record(1.0);
            assert!(out.0.lock().unwrap().is_empty());
            drop(measured);
            assert!(!out.0.lock().unwrap().is_empty());
        });
    }
}
