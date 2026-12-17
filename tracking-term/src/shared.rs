use crate::screen::Screen;
use std::io::Write;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

const REDRAW_INTERVAL: Duration = Duration::from_millis(100);

/// A screen and the stream it is drawn on.
pub(crate) struct Shared {
    pub(crate) screen: Mutex<Screen>,
    /// Held while text is written, so frames are written in the order they were drawn. It is
    /// taken before `screen`, never while holding it.
    out: Mutex<Box<dyn Write + Send>>,
}

impl Shared {
    pub(crate) fn new(out: Box<dyn Write + Send>, live: bool) -> Arc<Shared> {
        Arc::new(Shared {
            screen: Mutex::new(Screen::new(live)),
            out: Mutex::new(out),
        })
    }

    /// Draws under the screen's lock, then writes with only the output's lock held.
    pub(crate) fn write(&self) {
        let mut out = lock(&self.out);
        let text = lock(&self.screen).draw();
        if !text.is_empty() {
            let _ = out.write_all(&text);
            let _ = out.flush();
        }
    }

    /// Erases the last frame and writes everything still waiting. Nothing is drawn after it.
    pub(crate) fn finish(&self) {
        let mut out = lock(&self.out);
        let text = lock(&self.screen).finish();
        if !text.is_empty() {
            let _ = out.write_all(&text);
            let _ = out.flush();
        }
    }

    /// Redraws every 100 ms until the last clone of `shared` is dropped.
    pub(crate) fn spawn_redraw(shared: &Arc<Shared>) {
        let shared = Arc::downgrade(shared);
        let redraw = move || {
            while let Some(shared) = shared.upgrade() {
                shared.write();
                drop(shared);
                thread::sleep(REDRAW_INTERVAL);
            }
        };
        // If the thread can't be spawned, nothing is redrawn but text is still written.
        let _ = thread::Builder::new()
            .name("tracking-term".to_owned())
            .spawn(redraw);
    }
}

pub(crate) fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
