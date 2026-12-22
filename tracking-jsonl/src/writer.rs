use crate::format::{Better, Outcome, VERSION};
use crate::json;
use crate::subscriber::Flush;
use serde::Serialize;
use serde::ser::Serializer;
use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tracking_core::process::Origin;
use tracking_core::record::{self, Record, TaskEnd, TaskUpdate, TaskView};
use tracking_core::{Attributes, Progress, TaskId, Value};

/// Pending bytes that trigger a write before the next interval, unless flushing manually.
const PENDING_LIMIT: usize = 64 * 1024;

/// Records taken from the channel without waiting before the flush deadline is checked again.
const DRAIN_BATCH: usize = 64;

/// Records held on the caller's side until a flush, when flushing manually.
pub(crate) type Held = Arc<Mutex<Vec<Record>>>;

pub(crate) enum Message {
    Record(Record),
    /// Write everything, then send the first write error since the last flush.
    Flush(SyncSender<io::Result<()>>),
    Stop,
}

/// Runs on its own thread, turning records into lines and writing them.
pub(crate) struct Writer<W> {
    out: W,
    flush: Flush,
    /// Set when flushing manually.
    held: Option<Held>,
    origin: &'static Origin,
    /// Lines not written yet, each ending in a newline.
    pending: Vec<u8>,
    open: HashMap<TaskId, OpenTask>,
    introduced: bool,
    /// The first write error since the last [`Message::Flush`].
    error: Option<io::Error>,
    /// Set after a write fails: the file may end in the middle of a line.
    torn: bool,
}

struct OpenTask {
    view: TaskView,
    /// The progress and message last written.
    written: Option<(Progress, Option<String>)>,
}

/// Serializes `<origin>.<task_id>` directly into the JSON output without allocating a `String`.
struct GlobalId<'a>(&'a str, TaskId);

impl Serialize for GlobalId<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&format_args!("{}.{}", self.0, self.1))
    }
}

#[derive(Serialize)]
struct BorrowedProcess<'a> {
    r#type: &'static str,
    version: u32,
    origin: &'a str,
    pid: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cwd: Option<&'a str>,
    time: f64,
}

#[derive(Serialize)]
struct BorrowedTaskStart<'a> {
    r#type: &'static str,
    task: GlobalId<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    parent: Option<GlobalId<'a>>,
    name: &'a str,
    #[serde(
        skip_serializing_if = "Attributes::is_empty",
        serialize_with = "json::serialize_attributes"
    )]
    attributes: &'a Attributes,
    #[serde(skip_serializing_if = "Option::is_none")]
    unit: Option<&'a str>,
    time: f64,
}

#[derive(Serialize)]
struct BorrowedTaskUpdate<'a> {
    r#type: &'static str,
    task: GlobalId<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    done: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<&'a str>,
    #[serde(
        skip_serializing_if = "Attributes::is_empty",
        serialize_with = "json::serialize_attributes"
    )]
    attributes: &'a Attributes,
    time: f64,
}

#[derive(Serialize)]
struct BorrowedMetric<'a> {
    r#type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    task: Option<GlobalId<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<&'a str>,
    name: &'a str,
    #[serde(serialize_with = "json::serialize_number")]
    value: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    unit: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    better: Option<Better>,
    #[serde(
        skip_serializing_if = "Attributes::is_empty",
        serialize_with = "json::serialize_attributes"
    )]
    attributes: &'a Attributes,
    time: f64,
}

#[derive(Serialize)]
struct BorrowedEvent<'a> {
    r#type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    task: Option<GlobalId<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<&'a str>,
    name: &'a str,
    #[serde(
        skip_serializing_if = "Attributes::is_empty",
        serialize_with = "json::serialize_attributes"
    )]
    attributes: &'a Attributes,
    time: f64,
}

#[derive(Serialize)]
struct BorrowedOutput<'a> {
    r#type: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    task: Option<GlobalId<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<&'a str>,
    name: &'a str,
    #[serde(serialize_with = "json::serialize_value")]
    value: &'a Value,
    #[serde(
        skip_serializing_if = "Attributes::is_empty",
        serialize_with = "json::serialize_attributes"
    )]
    attributes: &'a Attributes,
    time: f64,
}

#[derive(Serialize)]
struct BorrowedTaskEnd<'a> {
    r#type: &'static str,
    task: GlobalId<'a>,
    outcome: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration: Option<f64>,
    time: f64,
}

impl<W: Write> Writer<W> {
    pub(crate) fn new(out: W, flush: Flush, held: Option<Held>) -> Writer<W> {
        Writer {
            out,
            flush,
            held,
            origin: Origin::current(),
            pending: Vec::with_capacity(PENDING_LIMIT),
            open: HashMap::new(),
            introduced: false,
            error: None,
            torn: false,
        }
    }

    pub(crate) fn run(mut self, messages: Receiver<Message>) {
        let mut next_flush = match self.flush {
            Flush::Every(interval) => Some(Instant::now() + interval),
            Flush::Manually => None,
        };
        'outer: loop {
            let received = match next_flush {
                Some(at) => messages.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match received {
                Ok(Message::Record(record)) => {
                    self.on_record(record);
                    for _ in 0..DRAIN_BATCH {
                        match messages.try_recv() {
                            Ok(Message::Record(record)) => self.on_record(record),
                            Ok(Message::Flush(done)) => {
                                let _ = done.send(self.flush_all());
                                break;
                            }
                            Ok(Message::Stop) | Err(TryRecvError::Disconnected) => break 'outer,
                            Err(TryRecvError::Empty) => break,
                        }
                    }
                }
                Ok(Message::Flush(done)) => {
                    let _ = done.send(self.flush_all());
                }
                Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if let (Some(at), Flush::Every(interval)) = (next_flush, self.flush) {
                let now = Instant::now();
                if now >= at {
                    self.flush();
                    next_flush = Some(now + interval);
                }
            }
        }
        let _ = self.flush_all();
    }

    /// Writes everything, held records included. Returns the first write error since the last
    /// call.
    fn flush_all(&mut self) -> io::Result<()> {
        self.take_held();
        self.flush();
        self.error.take().map_or(Ok(()), Err)
    }

    /// Turns the records held on the caller's side into lines.
    fn take_held(&mut self) {
        let Some(held) = &self.held else {
            return;
        };
        let records = std::mem::take(&mut *held.lock().unwrap_or_else(PoisonError::into_inner));
        for record in records {
            self.on_record(record);
        }
    }

    fn on_record(&mut self, record: Record) {
        if !self.introduced {
            self.introduce();
        }
        match record {
            Record::TaskStart(view) => self.start(view),
            Record::TaskUpdate(update) => self.update(&update),
            Record::TaskEnd(end) => self.end(&end),
            Record::Metric(metric) => self.write_metric(&metric),
            Record::Event(event) => self.write_event(&event),
            Record::Output(output) => self.write_output(&output),
            _ => {}
        }
        if matches!(self.flush, Flush::Every(_)) && self.pending.len() >= PENDING_LIMIT {
            self.write();
        }
    }

    fn introduce(&mut self) {
        self.introduced = true;
        let cwd = std::env::current_dir()
            .ok()
            .map(|cwd| cwd.display().to_string());
        let line = BorrowedProcess {
            r#type: "process",
            version: VERSION,
            origin: self.origin.id(),
            pid: std::process::id(),
            parent: self.origin.parent(),
            cwd: cwd.as_deref(),
            time: unix_seconds(SystemTime::now()),
        };
        self.push_json(&line);
    }

    fn start(&mut self, view: TaskView) {
        let origin = self.origin.id();
        let id = view.id();
        let parent = view.parent().map(|parent| GlobalId(origin, parent));
        let name = view.name();
        let unit = view.unit();
        let time = unix_seconds(view.started_at());
        view.with_attributes(|attributes| {
            let line = BorrowedTaskStart {
                r#type: "task_start",
                task: GlobalId(origin, id),
                parent,
                name,
                attributes,
                unit,
                time,
            };
            self.push_json(&line);
        });
        let task = OpenTask {
            view,
            written: None,
        };
        self.open.insert(id, task);
    }

    fn update(&mut self, update: &TaskUpdate) {
        let line = BorrowedTaskUpdate {
            r#type: "task_update",
            task: self.global_id(update.task()),
            done: None,
            total: None,
            message: None,
            attributes: update.attributes(),
            time: unix_seconds(update.time()),
        };
        self.push_json(&line);
    }

    fn end(&mut self, end: &TaskEnd) {
        if let Some(mut task) = self.open.remove(&end.task()) {
            self.progress(&mut task, end.time());
        }
        let (outcome, reason) = match end.outcome() {
            record::Outcome::Succeeded => (Outcome::Succeeded, None),
            record::Outcome::Failed { reason, .. } => (Outcome::Failed, Some(reason.as_str())),
            record::Outcome::Panicked => (Outcome::Panicked, None),
            record::Outcome::Cancelled => (Outcome::Cancelled, None),
            _ => (Outcome::Unknown, None),
        };
        let line = BorrowedTaskEnd {
            r#type: "task_end",
            task: self.global_id(end.task()),
            outcome,
            reason,
            duration: Some(end.duration().as_secs_f64()),
            time: unix_seconds(end.time()),
        };
        self.push_json(&line);
    }

    /// Queues the progress of open tasks that changed since it was last written, then
    /// writes everything.
    fn flush(&mut self) {
        let mut open = std::mem::take(&mut self.open);
        for task in open.values_mut() {
            self.progress(task, SystemTime::now());
        }
        self.open = open;
        self.write();
    }

    /// Queues the progress of a task, as it is at `time`, if it changed since it was last
    /// written.
    fn progress(&mut self, task: &mut OpenTask, time: SystemTime) {
        let progress = task.view.progress();
        let origin = self.origin.id();
        let id = task.view.id();
        let changed = task.view.with_message(|message| {
            let unchanged = match &task.written {
                None => progress == Progress::default() && message.is_none(),
                Some((prev_progress, prev_message)) => {
                    *prev_progress == progress && prev_message.as_deref() == message
                }
            };
            if unchanged {
                return None;
            }
            let empty = Attributes::new();
            let line = BorrowedTaskUpdate {
                r#type: "task_update",
                task: GlobalId(origin, id),
                done: Some(progress.done),
                total: progress.total,
                message,
                attributes: &empty,
                time: unix_seconds(time),
            };
            self.push_json(&line);
            Some((progress, message.map(str::to_owned)))
        });
        if let Some(written) = changed {
            task.written = Some(written);
        }
    }

    fn write_metric(&mut self, metric: &record::Metric) {
        let better = match metric.better() {
            Some(record::Better::Higher) => Some(Better::Higher),
            Some(record::Better::Lower) => Some(Better::Lower),
            _ => None,
        };
        let line = BorrowedMetric {
            r#type: "metric",
            task: metric.task().map(|task| self.global_id(task)),
            origin: self.loose_origin(metric.task()),
            name: metric.name(),
            value: metric.value(),
            unit: metric.unit(),
            better,
            attributes: metric.attributes(),
            time: unix_seconds(metric.time()),
        };
        self.push_json(&line);
    }

    fn write_event(&mut self, event: &record::Event) {
        let line = BorrowedEvent {
            r#type: "event",
            task: event.task().map(|task| self.global_id(task)),
            origin: self.loose_origin(event.task()),
            name: event.name(),
            attributes: event.attributes(),
            time: unix_seconds(event.time()),
        };
        self.push_json(&line);
    }

    fn write_output(&mut self, output: &record::Output) {
        let line = BorrowedOutput {
            r#type: "output",
            task: output.task().map(|task| self.global_id(task)),
            origin: self.loose_origin(output.task()),
            name: output.name(),
            value: output.value(),
            attributes: output.attributes(),
            time: unix_seconds(output.time()),
        };
        self.push_json(&line);
    }

    /// The origin, for a line with no task to carry it.
    #[inline]
    fn loose_origin(&self, task: Option<TaskId>) -> Option<&'static str> {
        task.is_none().then(|| self.origin.id())
    }

    #[inline]
    fn global_id(&self, task: TaskId) -> GlobalId<'static> {
        GlobalId(self.origin.id(), task)
    }

    #[inline]
    fn push_json(&mut self, line: &impl Serialize) {
        push_line(&mut self.pending, line);
    }

    /// Writes all pending lines in one call. With `O_APPEND`, lines from other processes
    /// can't end up in the middle.
    ///
    /// Lines that can't be written are dropped, and the error is kept for the next
    /// [`Message::Flush`].
    fn write(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        if self.torn {
            self.pending.insert(0, b'\n');
        }
        let written = self.out.write_all(&self.pending);
        self.pending.clear();
        self.torn = written.is_err();
        if let Err(error) = written {
            self.error.get_or_insert(error);
        }
    }
}

/// Appends `line` and a newline to `pending`, or nothing if `line` fails to serialize.
fn push_line(pending: &mut Vec<u8>, line: &impl Serialize) {
    let len = pending.len();
    match serde_json::to_writer(&mut *pending, line) {
        Ok(()) => pending.push(b'\n'),
        Err(_) => pending.truncate(len),
    }
}

#[inline]
fn unix_seconds(time: SystemTime) -> f64 {
    let since_epoch = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    since_epoch.as_secs_f64()
}

#[cfg(test)]
mod tests {
    use super::{
        BorrowedEvent, BorrowedMetric, BorrowedOutput, BorrowedProcess, BorrowedTaskEnd,
        BorrowedTaskStart, BorrowedTaskUpdate, GlobalId, Writer, push_line,
    };
    use crate::format::{Better, Line, Outcome};
    use crate::subscriber::Flush;
    use serde::Serialize;
    use serde::ser::{Error, SerializeStruct, Serializer};
    use std::io::{self, Write};
    use tracking_core::record::Record;
    use tracking_core::{Attributes, Subscriber, TaskBuilder, TaskId, Value, set_default};

    struct Ignore;

    impl Subscriber for Ignore {
        fn on_record(&self, _: &Record) {}
    }

    /// Fails after writing its first field.
    struct Failing;

    impl Serialize for Failing {
        fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let mut line = serializer.serialize_struct("Failing", 2)?;
            line.serialize_field("type", "event")?;
            Err(S::Error::custom("failed"))
        }
    }

    /// A file on a disk with room for `room` more bytes.
    struct Disk {
        written: Vec<u8>,
        room: usize,
    }

    impl Write for Disk {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let count = bytes.len().min(self.room);
            if count == 0 {
                return Err(io::ErrorKind::StorageFull.into());
            }
            self.written.extend_from_slice(&bytes[..count]);
            self.room -= count;
            Ok(count)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn writer_on_a_disk_with(room: usize) -> Writer<Disk> {
        let disk = Disk {
            written: Vec::new(),
            room,
        };
        Writer::new(disk, Flush::Manually, None)
    }

    fn task_id() -> TaskId {
        let _guard = set_default(Ignore);
        TaskBuilder::new("task").start().id().unwrap()
    }

    fn attributes() -> Attributes {
        let mut attributes = Attributes::new();
        attributes.insert("z", f64::NAN);
        attributes.insert("a", "x");
        attributes
    }

    fn json(line: &impl Serialize) -> String {
        serde_json::to_string(line).unwrap()
    }

    /// The line as `Line` writes it back after reading it.
    fn rewritten(text: &str) -> String {
        text.parse::<Line>().unwrap().to_string()
    }

    #[test]
    fn a_process_line_reads_back_as_written() {
        let line = |parent, cwd| BorrowedProcess {
            r#type: "process",
            version: 1,
            origin: "a",
            pid: 7,
            parent,
            cwd,
            time: 1.5,
        };
        let (full, bare) = (
            json(&line(Some("b.1"), Some("/w"))),
            json(&line(None, None)),
        );

        assert_eq!((rewritten(&full), rewritten(&bare)), (full, bare));
    }

    #[test]
    fn a_task_start_line_reads_back_as_written() {
        let (id, attributes, empty) = (task_id(), attributes(), Attributes::new());
        let line = |parent, attributes, unit| BorrowedTaskStart {
            r#type: "task_start",
            task: GlobalId("a", id),
            parent,
            name: "load",
            attributes,
            unit,
            time: 1.5,
        };
        let full = json(&line(Some(GlobalId("a", id)), &attributes, Some("B")));
        let bare = json(&line(None, &empty, None));

        assert_eq!((rewritten(&full), rewritten(&bare)), (full, bare));
    }

    #[test]
    fn a_task_update_line_reads_back_as_written() {
        let (id, attributes, empty) = (task_id(), attributes(), Attributes::new());
        let line = |done, total, message, attributes| BorrowedTaskUpdate {
            r#type: "task_update",
            task: GlobalId("a", id),
            done,
            total,
            message,
            attributes,
            time: 1.5,
        };
        let full = json(&line(Some(3), Some(9), Some("step"), &attributes));
        let bare = json(&line(None, None, None, &empty));

        assert_eq!((rewritten(&full), rewritten(&bare)), (full, bare));
    }

    #[test]
    fn a_metric_line_reads_back_as_written() {
        let (id, attributes, empty) = (task_id(), attributes(), Attributes::new());
        let line = |task, origin, unit, better, attributes| BorrowedMetric {
            r#type: "metric",
            task,
            origin,
            name: "loss",
            value: f64::INFINITY,
            unit,
            better,
            attributes,
            time: 1.5,
        };
        let full = json(&line(
            Some(GlobalId("a", id)),
            None,
            Some("ms"),
            Some(Better::Lower),
            &attributes,
        ));
        let bare = json(&line(None, Some("a"), None, None, &empty));

        assert_eq!((rewritten(&full), rewritten(&bare)), (full, bare));
    }

    #[test]
    fn an_event_line_reads_back_as_written() {
        let (id, attributes, empty) = (task_id(), attributes(), Attributes::new());
        let line = |task, origin, attributes| BorrowedEvent {
            r#type: "event",
            task,
            origin,
            name: "retry",
            attributes,
            time: 1.5,
        };
        let full = json(&line(Some(GlobalId("a", id)), None, &attributes));
        let bare = json(&line(None, Some("a"), &empty));

        assert_eq!((rewritten(&full), rewritten(&bare)), (full, bare));
    }

    #[test]
    fn an_output_line_reads_back_as_written() {
        let (id, attributes, empty) = (task_id(), attributes(), Attributes::new());
        let value = Value::List(vec![Value::F64(f64::NAN), Value::U64(1)]);
        let line = |task, origin, value, attributes| BorrowedOutput {
            r#type: "output",
            task,
            origin,
            name: "image",
            value,
            attributes,
            time: 1.5,
        };
        let full = json(&line(Some(GlobalId("a", id)), None, &value, &attributes));
        let bare = json(&line(None, Some("a"), &Value::Null, &empty));

        assert_eq!((rewritten(&full), rewritten(&bare)), (full, bare));
    }

    #[test]
    fn a_task_end_line_reads_back_as_written() {
        let id = task_id();
        let line = |outcome, reason, duration| BorrowedTaskEnd {
            r#type: "task_end",
            task: GlobalId("a", id),
            outcome,
            reason,
            duration,
            time: 1.5,
        };
        let full = json(&line(Outcome::Failed, Some("oom"), Some(0.25)));
        let bare = json(&line(Outcome::Succeeded, None, None));

        assert_eq!((rewritten(&full), rewritten(&bare)), (full, bare));
    }

    #[test]
    fn a_flush_returns_the_error_of_a_write_before_it() {
        let mut writer = writer_on_a_disk_with(0);
        writer.pending.extend_from_slice(b"{}\n");
        writer.write();
        writer.out.room = 100;

        let flushed = writer.flush_all();

        assert_eq!(flushed.unwrap_err().kind(), io::ErrorKind::StorageFull);
    }

    #[test]
    fn a_flush_does_not_return_an_error_twice() {
        let mut writer = writer_on_a_disk_with(0);
        writer.pending.extend_from_slice(b"{}\n");
        let _ = writer.flush_all();

        assert!(writer.flush_all().is_ok());
    }

    #[test]
    fn the_batch_after_a_partial_write_starts_on_a_new_line() {
        let mut writer = writer_on_a_disk_with(4);
        writer.pending.extend_from_slice(b"{\"a\":1}\n");
        writer.write();
        writer.out.room = 100;
        writer.pending.extend_from_slice(b"{}\n");

        writer.write();

        assert_eq!(writer.out.written, b"{\"a\"\n{}\n");
    }

    #[test]
    fn a_line_that_fails_to_serialize_leaves_the_pending_lines() {
        let mut pending = b"{}\n".to_vec();

        push_line(&mut pending, &Failing);

        assert_eq!(pending, b"{}\n");
    }
}
