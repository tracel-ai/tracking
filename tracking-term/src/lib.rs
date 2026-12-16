//! A [tracking](https://github.com/jwric/tracking) subscriber that shows the task tree in the
//! terminal.
//!
//! ```no_run
//! use tracking_term::TerminalSubscriber;
//!
//! tracking::set_global_subscriber(TerminalSubscriber::stderr()).unwrap();
//!
//! let train = tracking::task("train").total(3).entered();
//! for epoch in 0..3u64 {
//!     let _epoch = tracking::task!("epoch", index = epoch).entered();
//!     tracking::point("loss").step(epoch).record(1.0 / (epoch + 1) as f64);
//!     train.inc(1);
//! }
//! ```
//!
//! When stderr is a terminal, the open tasks are drawn below the program's output and
//! redrawn every 100 ms:
//!
//! ```text
//! train  … 4.12s  █████████████░░░░░░░ 2/3
//! ├─ ✓ 1 done
//! ├─ epoch index=1  ✓ 1.37s  loss 0.5@1
//! └─ epoch index=2  … 0.21s
//! ```
//!
//! Only the last two finished children of a task are shown. When a top-level task ends, its
//! full tree is printed once, with long lists of children shortened. When stderr is not a
//! terminal, only these final trees are printed.
//!
//! Nothing is drawn while a measured region is open.

mod render;
mod screen;
mod tree;

use screen::Screen;
use std::fmt;
use std::io::{self, IsTerminal};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;
use tracking_core::Subscriber;
use tracking_core::event::Event;

const REDRAW_INTERVAL: Duration = Duration::from_millis(100);

/// A subscriber that shows the task tree on stderr.
///
/// Clones share the same output.
#[derive(Clone)]
pub struct TerminalSubscriber {
    screen: Arc<Mutex<Screen>>,
}

impl TerminalSubscriber {
    /// Returns a subscriber that writes to stderr.
    ///
    /// If stderr is a terminal, a background thread redraws the open tasks until the last
    /// clone of the subscriber is dropped.
    pub fn stderr() -> TerminalSubscriber {
        let live = io::stderr().is_terminal();
        let screen = Screen::new(Box::new(io::stderr()), live);
        let subscriber = TerminalSubscriber {
            screen: Arc::new(Mutex::new(screen)),
        };
        if live {
            subscriber.spawn_redraw();
        }
        subscriber
    }

    fn spawn_redraw(&self) {
        let screen = Arc::downgrade(&self.screen);
        let redraw = move || {
            while let Some(screen) = screen.upgrade() {
                lock(&screen).write();
                drop(screen);
                thread::sleep(REDRAW_INTERVAL);
            }
        };
        // If the thread can't be spawned, final trees are still printed.
        let _ = thread::Builder::new()
            .name("tracking-term".to_owned())
            .spawn(redraw);
    }
}

impl Default for TerminalSubscriber {
    fn default() -> TerminalSubscriber {
        TerminalSubscriber::stderr()
    }
}

impl fmt::Debug for TerminalSubscriber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TerminalSubscriber").finish_non_exhaustive()
    }
}

impl Subscriber for TerminalSubscriber {
    fn on_event(&self, event: &Event) {
        lock(&self.screen).on_event(event);
    }
}

fn lock(screen: &Mutex<Screen>) -> MutexGuard<'_, Screen> {
    screen.lock().unwrap_or_else(PoisonError::into_inner)
}
