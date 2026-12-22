use crate::surface::{Surface, lock};
use std::fmt;
use std::io::{self, IsTerminal};
use std::sync::Arc;
use tracking_core::Subscriber;
use tracking_core::record::Record;

/// A subscriber that shows the task tree on stderr.
///
/// Clones share the same output, so a program can install one and keep another.
///
/// While tasks are drawn, anything else written to the terminal is lost: the next redraw
/// erases it. Write through [`suspend`](TerminalSubscriber::suspend) to keep it.
#[derive(Clone)]
pub struct TerminalSubscriber {
    surface: Arc<Surface>,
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
            Surface::spawn_redraw(&subscriber.surface);
        }
        subscriber
    }

    /// Calls `f` with the tasks off the terminal, so that what it prints stays above them.
    ///
    /// `f` can write to stdout and stderr as usual, run a child process that does, or ask a
    /// question. End the last line with a newline, or the tasks are drawn over it. They are
    /// drawn again when `f` returns, and keep reporting in the meantime. Without a terminal to
    /// draw on, this only calls `f`.
    ///
    /// ```
    /// use tracking_term::TerminalSubscriber;
    ///
    /// let terminal = TerminalSubscriber::stderr();
    /// tracking::set_global_subscriber(terminal.clone()).unwrap();
    ///
    /// let _import = tracking::task("import").entered();
    /// terminal.suspend(|| println!("reading users.csv"));
    /// ```
    pub fn suspend<T>(&self, f: impl FnOnce() -> T) -> T {
        let _suspended = self.surface.suspend();
        f()
    }

    fn new(out: Box<dyn io::Write + Send>, live: bool) -> TerminalSubscriber {
        TerminalSubscriber {
            surface: Surface::new(out, live),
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
        let print_now = lock(&self.surface.screen).on_record(record);
        if print_now {
            self.surface.write();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TerminalSubscriber;
    use crate::testing::{Captured, untimed};

    fn subscriber(live: bool) -> (TerminalSubscriber, Captured) {
        let out = Captured::default();
        (TerminalSubscriber::new(Box::new(out.clone()), live), out)
    }

    #[test]
    fn root_waits_for_open_children() {
        let (subscriber, out) = subscriber(false);

        tracking::with_subscriber(subscriber, || {
            let job = tracking::task("job").start();
            let step = tracking::task("step").child_of(&job).start();
            drop(job);
            let _inner = tracking::task("inner").child_of(&step).start();
            step.metric("loss").record(0.5);
        });

        assert_eq!(
            untimed(&out.take_plain()),
            "job  ✓ T\n└─ step  ✓ T  loss=0.5\n   └─ inner  ✓ T"
        );
    }

    #[test]
    fn tree_is_printed_when_root_ends() {
        let (subscriber, out) = subscriber(false);

        tracking::with_subscriber(subscriber, || {
            let _job = tracking::task("job")
                .attr("config", tracking::attrs! { lr: 0.1 })
                .entered();
            let _step = tracking::task!("step", index = 1).entered();
            tracking::metric("accuracy").higher_is_better().record(0.9);
        });

        assert_eq!(
            untimed(&out.take_plain()),
            "job config={…}  ✓ T\n└─ step index=1  ✓ T  accuracy=0.9 ↑"
        );
    }

    #[test]
    fn nothing_is_written_until_drawn() {
        let (subscriber, out) = subscriber(true);

        let written = tracking::with_subscriber(subscriber, || {
            let _task = tracking::task("train").entered();
            out.take()
        });

        assert_eq!(written, b"");
    }

    #[test]
    fn open_tasks_are_drawn_on_demand() {
        let (subscriber, out) = subscriber(true);

        let drawn = tracking::with_subscriber(subscriber.clone(), || {
            let _task = tracking::task("train").entered();
            subscriber.surface.write();
            out.take_plain()
        });

        assert_eq!(untimed(&drawn), "train  … T");
    }

    #[test]
    fn a_suspended_call_runs_with_the_tasks_erased() {
        let (subscriber, out) = subscriber(true);

        let written = tracking::with_subscriber(subscriber.clone(), || {
            let _task = tracking::task("train").entered();
            subscriber.surface.write();
            out.take();
            subscriber.suspend(|| out.take())
        });

        assert_eq!(written, b"\x1b[1A\r\x1b[J");
    }

    #[test]
    fn the_tasks_are_drawn_again_after_a_suspended_call() {
        let (subscriber, out) = subscriber(true);

        let written = tracking::with_subscriber(subscriber.clone(), || {
            let _task = tracking::task("train").entered();
            subscriber.suspend(|| ());
            out.take_plain()
        });

        assert_eq!(untimed(&written), "train  … T");
    }

    #[test]
    fn a_task_can_end_in_a_suspended_call() {
        let (subscriber, out) = subscriber(true);

        tracking::with_subscriber(subscriber.clone(), || {
            subscriber.suspend(|| drop(tracking::task("train").start()));
        });

        assert_eq!(untimed(&out.take_plain()), "train  ✓ T");
    }
}
