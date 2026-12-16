use crate::writer::{Message, Writer};
use std::fs::OpenOptions;
use std::io;
use std::path::Path;
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};
use tracking_core::Subscriber;
use tracking_core::event::Event;

/// A subscriber that appends the task tree to a JSON Lines file.
///
/// Events are sent over a channel to a background thread, which writes them to the file.
/// The thread also writes the progress of open tasks every 500 ms. It writes nothing while
/// a measured region is open.
///
/// Several processes can append to the same file. Use
/// [`Task::propagate`](tracking_core::Task::propagate) to link a child process's tasks to its
/// parent's.
#[derive(Clone, Debug)]
pub struct JsonlSubscriber {
    sender: Sender<Message>,
}

impl JsonlSubscriber {
    /// Returns a subscriber that appends to `path`, creating the file if needed.
    ///
    /// Keep the guard alive until the program ends. Dropping it flushes the file and stops
    /// the writer thread.
    ///
    /// ```no_run
    /// use tracking_jsonl::JsonlSubscriber;
    ///
    /// let (jsonl, _guard) = JsonlSubscriber::append("report.jsonl")?;
    /// tracking::set_global_subscriber(jsonl).unwrap();
    /// # Ok::<_, std::io::Error>(())
    /// ```
    pub fn append(path: impl AsRef<Path>) -> io::Result<(JsonlSubscriber, WriterGuard)> {
        let file = OpenOptions::new().append(true).create(true).open(path)?;
        let (sender, messages) = mpsc::channel();
        let writer = Writer::new(file);
        let thread = thread::Builder::new()
            .name("tracking-jsonl".to_owned())
            .spawn(move || writer.run(messages))?;
        let guard = WriterGuard {
            sender: sender.clone(),
            thread: Some(thread),
        };
        Ok((JsonlSubscriber { sender }, guard))
    }

    /// Like [`append`](JsonlSubscriber::append), with the path read from the environment
    /// variable `var`. Returns `None` if the variable is unset or empty.
    ///
    /// This lets whatever runs the program, like a job runner, decide whether to collect a
    /// report.
    ///
    /// ```no_run
    /// use tracking_jsonl::JsonlSubscriber;
    ///
    /// let (jsonl, _guard) = JsonlSubscriber::from_env("TRACKING_REPORT")?.unzip();
    /// tracking::set_global_subscriber(jsonl).unwrap();
    /// # Ok::<_, std::io::Error>(())
    /// ```
    pub fn from_env(var: &str) -> io::Result<Option<(JsonlSubscriber, WriterGuard)>> {
        match std::env::var_os(var) {
            Some(path) if !path.is_empty() => JsonlSubscriber::append(path).map(Some),
            _ => Ok(None),
        }
    }
}

impl Subscriber for JsonlSubscriber {
    fn on_event(&self, event: &Event) {
        // Fails once the guard is dropped.
        let _ = self.sender.send(Message::Event(event.clone()));
    }
}

/// Keeps the writer thread of a [`JsonlSubscriber`] running.
///
/// Dropping the guard writes any pending lines and waits for the thread to exit. Declare it
/// before the program's tasks so that it is dropped after them.
#[must_use = "dropping the guard stops the writer"]
#[derive(Debug)]
pub struct WriterGuard {
    sender: Sender<Message>,
    thread: Option<JoinHandle<()>>,
}

impl WriterGuard {
    /// Writes all pending lines, even inside a measured region, and waits until they are
    /// written.
    pub fn flush(&self) {
        let (done, wait) = mpsc::sync_channel(1);
        if self.sender.send(Message::Flush(done)).is_ok() {
            let _ = wait.recv();
        }
    }
}

impl Drop for WriterGuard {
    fn drop(&mut self) {
        let _ = self.sender.send(Message::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
