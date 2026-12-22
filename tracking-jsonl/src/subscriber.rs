use crate::REPORT_ENV;
use crate::writer::{Held, Message, Writer};
use std::fs::OpenOptions;
use std::io;
use std::path::Path;
use std::sync::PoisonError;
use std::sync::mpsc::{self, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use tracking_core::Subscriber;
use tracking_core::record::Record;

/// How often the writer writes, unless told otherwise.
const DEFAULT_FLUSH_INTERVAL: Duration = Duration::from_millis(500);

/// A subscriber that appends the task tree to a JSON Lines file.
///
/// On the caller's thread, it only sends each record on a channel. A thread of its own turns
/// records into lines and writes them, together with the progress of open tasks, every
/// 500 ms. Use [`JsonlSubscriber::builder`] to write at another interval, or to hold records
/// in memory until told to write.
///
/// Several processes can append to the same file. Use
/// [`Task::propagate`](tracking_core::Task::propagate) to link a child process's tasks to its
/// parent's.
#[derive(Clone, Debug)]
pub struct JsonlSubscriber {
    sender: Sender<Message>,
    /// Set when flushing manually: records wait here instead of waking the writer.
    held: Option<Held>,
}

impl JsonlSubscriber {
    /// Returns a builder, to choose when the file is written.
    pub fn builder() -> JsonlBuilder {
        JsonlBuilder {
            flush: Flush::Every(DEFAULT_FLUSH_INTERVAL),
        }
    }

    /// Returns a subscriber that appends to `path`, creating the file if needed.
    ///
    /// Keep the guard alive until the program ends. Dropping it writes what is left and
    /// stops the writer thread.
    ///
    /// ```no_run
    /// use tracking_jsonl::JsonlSubscriber;
    ///
    /// let (jsonl, _guard) = JsonlSubscriber::append("report.jsonl")?;
    /// tracking::set_global_subscriber(jsonl).unwrap();
    /// # Ok::<_, std::io::Error>(())
    /// ```
    pub fn append(path: impl AsRef<Path>) -> io::Result<(JsonlSubscriber, WriterGuard)> {
        JsonlSubscriber::builder().append(path)
    }

    /// Like [`append`](JsonlSubscriber::append), with the path read from [`REPORT_ENV`].
    /// Returns `None` if the variable is unset or empty.
    ///
    /// ```no_run
    /// use tracking_jsonl::JsonlSubscriber;
    ///
    /// let (jsonl, _guard) = JsonlSubscriber::from_env()?.unzip();
    /// tracking::set_global_subscriber(jsonl).unwrap();
    /// # Ok::<_, std::io::Error>(())
    /// ```
    pub fn from_env() -> io::Result<Option<(JsonlSubscriber, WriterGuard)>> {
        JsonlSubscriber::builder().from_env()
    }
}

impl Subscriber for JsonlSubscriber {
    fn on_record(&self, record: &Record) {
        match &self.held {
            Some(held) => {
                let mut held = held.lock().unwrap_or_else(PoisonError::into_inner);
                held.push(record.clone());
            }
            None => {
                // Fails once the guard is dropped.
                let _ = self.sender.send(Message::Record(record.clone()));
            }
        }
    }
}

/// Builds a [`JsonlSubscriber`]. Returned by [`JsonlSubscriber::builder`].
///
/// ```no_run
/// use tracking_jsonl::JsonlSubscriber;
///
/// // Write only between timed sections, so the writer thread doesn't run during them.
/// let (jsonl, guard) = JsonlSubscriber::builder().flush_manually().append("report.jsonl")?;
/// tracking::set_global_subscriber(jsonl).unwrap();
/// for size in [1024, 2048, 4096] {
///     let _matmul = tracking::task("matmul").attr("size", size).entered();
///     // ... timed code ...
///     drop(_matmul);
///     guard.flush()?;
/// }
/// # Ok::<_, std::io::Error>(())
/// ```
#[derive(Clone, Debug)]
#[must_use = "the builder does nothing until `append` or `from_env` is called"]
pub struct JsonlBuilder {
    flush: Flush,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Flush {
    Every(Duration),
    Manually,
}

impl JsonlBuilder {
    /// Writes pending lines and the progress of open tasks every `interval`. The default
    /// is 500 ms.
    pub fn flush_every(mut self, interval: Duration) -> JsonlBuilder {
        self.flush = Flush::Every(interval);
        self
    }

    /// Writes only when [`WriterGuard::flush`] is called and when the guard is dropped.
    /// Until then, each record is only pushed to a list in memory, and the writer thread
    /// stays asleep.
    pub fn flush_manually(mut self) -> JsonlBuilder {
        self.flush = Flush::Manually;
        self
    }

    /// Returns a subscriber that appends to `path`. See [`JsonlSubscriber::append`].
    pub fn append(self, path: impl AsRef<Path>) -> io::Result<(JsonlSubscriber, WriterGuard)> {
        let file = OpenOptions::new().append(true).create(true).open(path)?;
        let (sender, messages) = mpsc::channel();
        let held = matches!(self.flush, Flush::Manually).then(Held::default);
        let writer = Writer::new(file, self.flush, held.clone());
        let thread = thread::Builder::new()
            .name("tracking-jsonl".to_owned())
            .spawn(move || writer.run(messages))?;
        let guard = WriterGuard {
            sender: sender.clone(),
            thread: Some(thread),
        };
        Ok((JsonlSubscriber { sender, held }, guard))
    }

    /// Like [`append`](JsonlBuilder::append), with the path read from [`REPORT_ENV`].
    /// Returns `None` if the variable is unset or empty.
    pub fn from_env(self) -> io::Result<Option<(JsonlSubscriber, WriterGuard)>> {
        match std::env::var_os(REPORT_ENV) {
            Some(path) if !path.is_empty() => self.append(path).map(Some),
            _ => Ok(None),
        }
    }
}

/// Keeps the writer thread of a [`JsonlSubscriber`] running.
///
/// Dropping the guard writes any pending lines and waits for the thread to exit. Declare it
/// before the program's tasks so that it is dropped after them.
///
/// Dropping it ignores write errors, as a report that can't be written shouldn't stop the
/// program. To know that the report was written, call [`flush`](WriterGuard::flush) first.
#[must_use = "dropping the guard stops the writer"]
#[derive(Debug)]
pub struct WriterGuard {
    sender: Sender<Message>,
    thread: Option<JoinHandle<()>>,
}

impl WriterGuard {
    /// Writes all pending lines and the progress of open tasks, and waits until they are
    /// written.
    ///
    /// # Errors
    ///
    /// Returns the first error of any write since the last call, including those the writer
    /// thread made in between. The lines of a failed write are lost, and later ones are still
    /// written.
    pub fn flush(&self) -> io::Result<()> {
        let stopped = || io::Error::other("the thread that writes the report stopped");
        let (done, wait) = mpsc::sync_channel(1);
        self.sender
            .send(Message::Flush(done))
            .map_err(|_| stopped())?;
        wait.recv().map_err(|_| stopped())?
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
