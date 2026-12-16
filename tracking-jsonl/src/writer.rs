use crate::format::{
    Better, EventLine, Line, MetricLine, Outcome, OutputLine, ProcessLine, TaskEndLine,
    TaskStartLine, TaskUpdateLine, VERSION,
};
use crate::subscriber::Flush;
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tracking_core::process::Origin;
use tracking_core::record::{self, Record, TaskEnd, TaskUpdate, TaskView};
use tracking_core::{Attributes, Progress, TaskId};

/// Pending bytes that trigger a write before the next interval, unless flushing manually.
const PENDING_LIMIT: usize = 64 * 1024;

/// Records held on the caller's side until a flush, when flushing manually.
pub(crate) type Held = Arc<Mutex<Vec<Record>>>;

pub(crate) enum Message {
    Record(Record),
    /// Write everything, then send on the channel.
    Flush(SyncSender<()>),
    Stop,
}

/// Runs on its own thread, turning records into lines and writing them.
pub(crate) struct Writer {
    file: File,
    flush: Flush,
    /// Set when flushing manually.
    held: Option<Held>,
    origin: &'static Origin,
    /// Lines not written yet, each ending in a newline.
    pending: String,
    open: HashMap<TaskId, OpenTask>,
    introduced: bool,
}

struct OpenTask {
    view: TaskView,
    /// The progress and message last written.
    written: Option<(Progress, Option<String>)>,
}

impl Writer {
    pub(crate) fn new(file: File, flush: Flush, held: Option<Held>) -> Writer {
        Writer {
            file,
            flush,
            held,
            origin: Origin::current(),
            pending: String::new(),
            open: HashMap::new(),
            introduced: false,
        }
    }

    pub(crate) fn run(mut self, messages: Receiver<Message>) {
        let mut next_flush = match self.flush {
            Flush::Every(interval) => Some(Instant::now() + interval),
            Flush::Manually => None,
        };
        loop {
            let received = match next_flush {
                Some(at) => messages.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match received {
                Ok(Message::Record(record)) => self.on_record(record),
                Ok(Message::Flush(done)) => {
                    self.take_held();
                    self.flush();
                    let _ = done.send(());
                }
                Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if let (Some(at), Flush::Every(interval)) = (next_flush, self.flush) {
                if Instant::now() >= at {
                    self.flush();
                    next_flush = Some(Instant::now() + interval);
                }
            }
        }
        self.take_held();
        self.flush();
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
            Record::Metric(metric) => self.push(Line::Metric(self.metric(metric))),
            Record::Event(event) => self.push(Line::Event(self.event(event))),
            Record::Output(output) => self.push(Line::Output(self.output(output))),
            _ => {}
        }
        if matches!(self.flush, Flush::Every(_)) && self.pending.len() >= PENDING_LIMIT {
            self.write();
        }
    }

    fn introduce(&mut self) {
        self.introduced = true;
        let cwd = std::env::current_dir().ok();
        self.push(Line::Process(ProcessLine {
            version: VERSION,
            origin: self.origin.id().to_owned(),
            pid: std::process::id(),
            parent: self.origin.parent().map(str::to_owned),
            cwd: cwd.map(|cwd| cwd.display().to_string()),
            time: unix_seconds(SystemTime::now()),
        }));
    }

    fn start(&mut self, view: TaskView) {
        self.push(Line::TaskStart(TaskStartLine {
            task: self.global_id(view.id()),
            parent: view.parent().map(|parent| self.global_id(parent)),
            name: view.name().to_owned(),
            attributes: view.attributes(),
            unit: view.unit().map(str::to_owned),
            time: unix_seconds(view.started_at()),
        }));
        let task = OpenTask {
            view,
            written: None,
        };
        self.open.insert(task.view.id(), task);
    }

    fn update(&mut self, update: &TaskUpdate) {
        self.push(Line::TaskUpdate(TaskUpdateLine {
            task: self.global_id(update.task()),
            done: None,
            total: None,
            message: None,
            attributes: update.attributes().clone(),
            time: unix_seconds(update.time()),
        }));
    }

    fn end(&mut self, end: &TaskEnd) {
        if let Some(mut task) = self.open.remove(&end.task()) {
            self.progress(&mut task);
        }
        let (outcome, reason) = match end.outcome() {
            record::Outcome::Succeeded => (Outcome::Succeeded, None),
            record::Outcome::Failed { reason } => (Outcome::Failed, Some(reason.clone())),
            record::Outcome::Panicked => (Outcome::Panicked, None),
            record::Outcome::Cancelled => (Outcome::Cancelled, None),
            _ => (Outcome::Unknown, None),
        };
        self.push(Line::TaskEnd(TaskEndLine {
            task: self.global_id(end.task()),
            outcome,
            reason,
            duration: Some(end.duration().as_secs_f64()),
            time: unix_seconds(end.time()),
        }));
    }

    /// Queues the progress of open tasks that changed since it was last written, then
    /// writes everything.
    fn flush(&mut self) {
        let mut open = std::mem::take(&mut self.open);
        for task in open.values_mut() {
            self.progress(task);
        }
        self.open = open;
        self.write();
    }

    fn progress(&mut self, task: &mut OpenTask) {
        let now = (task.view.progress(), task.view.message());
        let unmoved = task.written.is_none() && now == (Progress::default(), None);
        if unmoved || task.written.as_ref() == Some(&now) {
            return;
        }
        let (progress, message) = &now;
        let line = TaskUpdateLine {
            task: self.global_id(task.view.id()),
            done: Some(progress.done),
            total: progress.total,
            message: message.clone(),
            attributes: Attributes::new(),
            time: unix_seconds(SystemTime::now()),
        };
        task.written = Some(now);
        self.push(Line::TaskUpdate(line));
    }

    fn metric(&self, metric: record::Metric) -> MetricLine {
        let better = metric.better().map(|better| match better {
            record::Better::Higher => Better::Higher,
            record::Better::Lower => Better::Lower,
        });
        MetricLine {
            task: metric.task().map(|task| self.global_id(task)),
            origin: self.loose_origin(metric.task()),
            name: metric.name().to_owned(),
            value: metric.value(),
            unit: metric.unit().map(str::to_owned),
            better,
            attributes: metric.attributes().clone(),
            time: unix_seconds(metric.time()),
        }
    }

    fn event(&self, event: record::Event) -> EventLine {
        EventLine {
            task: event.task().map(|task| self.global_id(task)),
            origin: self.loose_origin(event.task()),
            name: event.name().to_owned(),
            attributes: event.attributes().clone(),
            time: unix_seconds(event.time()),
        }
    }

    fn output(&self, output: record::Output) -> OutputLine {
        OutputLine {
            task: output.task().map(|task| self.global_id(task)),
            origin: self.loose_origin(output.task()),
            name: output.name().to_owned(),
            value: output.value().clone(),
            attributes: output.attributes().clone(),
            time: unix_seconds(output.time()),
        }
    }

    /// The origin, for a line with no task to carry it.
    fn loose_origin(&self, task: Option<TaskId>) -> Option<String> {
        task.is_none().then(|| self.origin.id().to_owned())
    }

    fn global_id(&self, task: TaskId) -> String {
        self.origin.global_id(task)
    }

    fn push(&mut self, line: Line) {
        self.pending.push_str(&line.to_string());
        self.pending.push('\n');
    }

    /// Writes all pending lines in one call. With `O_APPEND`, lines from other processes
    /// can't end up in the middle.
    fn write(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        // Errors are ignored: a broken report shouldn't stop the program.
        let _ = self.file.write_all(self.pending.as_bytes());
        self.pending.clear();
    }
}

fn unix_seconds(time: SystemTime) -> f64 {
    let since_epoch = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    since_epoch.as_secs_f64()
}
