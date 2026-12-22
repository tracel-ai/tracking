use crate::screen::Screen;
use std::io::Write;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

const REDRAW_INTERVAL: Duration = Duration::from_millis(100);

/// A screen and the stream it is drawn on.
pub struct Surface {
    pub screen: Mutex<Screen>,
    /// Held while text is written, so frames are written in the order they were drawn. It is
    /// taken before `screen`, never while holding it.
    out: Mutex<Box<dyn Write + Send>>,
}

impl Surface {
    pub fn new(out: Box<dyn Write + Send>, live: bool) -> Arc<Surface> {
        Arc::new(Surface {
            screen: Mutex::new(Screen::new(live)),
            out: Mutex::new(out),
        })
    }

    /// Writes the pending text and a new frame.
    pub fn write(&self) {
        self.flush(Screen::draw);
    }

    /// Erases the last frame and writes everything still waiting. Nothing is drawn after it.
    pub fn finish(&self) {
        self.flush(Screen::finish);
    }

    /// Erases the frame, and draws it again once the guard is dropped. No lock is held in
    /// between.
    pub fn suspend(&self) -> Suspended<'_> {
        self.flush(Screen::suspend);
        Suspended(self)
    }

    /// Takes the text from the screen under its lock, then writes it with only the output's
    /// lock held.
    fn flush(&self, text: impl FnOnce(&mut Screen) -> Vec<u8>) {
        let mut out = lock(&self.out);
        let text = text(&mut lock(&self.screen));
        if !text.is_empty() {
            let _ = out.write_all(&text);
            let _ = out.flush();
        }
    }

    /// Redraws every 100 ms until the last clone of `surface` is dropped.
    pub fn spawn_redraw(surface: &Arc<Surface>) {
        let surface = Arc::downgrade(surface);
        let redraw = move || {
            while let Some(surface) = surface.upgrade() {
                surface.write();
                drop(surface);
                thread::sleep(REDRAW_INTERVAL);
            }
        };
        // If the thread can't be spawned, nothing is redrawn but text is still written.
        let _ = thread::Builder::new()
            .name("tracking-term".to_owned())
            .spawn(redraw);
    }
}

/// Keeps the frame of a [`Surface`] off the terminal until dropped.
pub struct Suspended<'a>(&'a Surface);

impl Drop for Suspended<'_> {
    fn drop(&mut self) {
        self.0.flush(Screen::resume);
    }
}

pub fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::{Surface, lock};
    use crate::screen::Stream;
    use crate::testing::{self, Captured};
    use std::sync::{Arc, Mutex};
    use std::thread;

    fn surface(live: bool) -> (Arc<Surface>, Captured) {
        let out = Captured::default();
        (Surface::new(Box::new(out.clone()), live), out)
    }

    #[test]
    fn write_writes_the_text_the_screen_draws() {
        let (surface, out) = surface(true);
        lock(&surface.screen).print(Stream::Stdout, b"one\n");

        surface.write();

        assert_eq!(out.take(), b"one\n");
    }

    #[test]
    fn write_writes_nothing_when_the_screen_draws_nothing() {
        let (surface, out) = surface(true);

        surface.write();

        assert_eq!(out.take(), b"");
    }

    #[test]
    fn text_is_written_once() {
        let (surface, out) = surface(true);
        lock(&surface.screen).print(Stream::Stdout, b"one\n");
        surface.write();
        out.take();

        surface.write();

        assert_eq!(out.take(), b"");
    }

    #[test]
    fn finish_writes_what_is_still_held() {
        let (surface, out) = surface(true);
        lock(&surface.screen).print(Stream::Stdout, b"prompt: ");

        surface.finish();

        assert_eq!(out.take(), b"prompt: ");
    }

    #[test]
    fn finish_writes_the_tasks_still_open() {
        let (surface, out) = surface(true);
        lock(&surface.screen).push("job", &testing::start("a.1", None, "build"));

        surface.finish();

        assert!(out.take_plain().contains("build"));
    }

    #[test]
    fn nothing_is_drawn_after_finish() {
        let (surface, out) = surface(true);
        surface.finish();
        lock(&surface.screen).push("job", &testing::start("a.1", None, "build"));

        surface.write();

        assert_eq!(out.take(), b"");
    }

    #[test]
    fn a_mutex_poisoned_by_a_panic_can_still_be_locked() {
        let mutex = Arc::new(Mutex::new(1));
        let poisoner = Arc::clone(&mutex);
        let _ = thread::spawn(move || {
            let _guard = poisoner.lock();
            panic!("poisoning the mutex");
        })
        .join();

        assert_eq!(*lock(&mutex), 1);
    }
}
