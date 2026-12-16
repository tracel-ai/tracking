use crate::FORMAT_VERSION;
use crate::format::{
    ArtifactLine, Better, EndLine, Line, MetricLine, PointLine, ProcessLine, ProgressLine,
    StartLine, TaskKind,
};
use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tracking_core::event::{self, Direction, Event, Outcome, TaskEnd, TaskView};
use tracking_core::process::Origin;
use tracking_core::{Progress, TaskId};

/// How often progress is read and pending lines are written.
const SAMPLE_INTERVAL: Duration = Duration::from_millis(500);

/// Pending bytes that trigger a write before the next interval.
const PENDING_LIMIT: usize = 64 * 1024;

pub(crate) enum Message {
    Event(Event),
    /// Write everything, then send on the channel.
    Flush(SyncSender<()>),
    Stop,
}

/// Runs on its own thread, turning events into lines and writing them.
pub(crate) struct Writer {
    file: File,
    origin: &'static Origin,
    /// Lines not written yet, each ending in a newline.
    pending: String,
    open: HashMap<TaskId, OpenTask>,
    /// Number of open measured regions. Nothing is written while it is above zero.
    measuring: usize,
    introduced: bool,
}

struct OpenTask {
    view: TaskView,
    written: Option<(Progress, Option<Arc<str>>)>,
}

impl Writer {
    pub(crate) fn new(file: File) -> Writer {
        Writer {
            file,
            origin: Origin::current(),
            pending: String::new(),
            open: HashMap::new(),
            measuring: 0,
            introduced: false,
        }
    }

    pub(crate) fn run(mut self, messages: Receiver<Message>) {
        let mut next_sample = Instant::now() + SAMPLE_INTERVAL;
        loop {
            let received = if self.measuring > 0 {
                // Block instead of waking up every interval, to stay out of the way of the
                // measurement.
                messages.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                messages.recv_timeout(next_sample.saturating_duration_since(Instant::now()))
            };
            match received {
                Ok(Message::Event(event)) => self.on_event(event),
                Ok(Message::Flush(done)) => {
                    self.sample();
                    self.write();
                    let _ = done.send(());
                }
                Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if self.measuring == 0 && Instant::now() >= next_sample {
                self.sample();
                self.write();
                next_sample = Instant::now() + SAMPLE_INTERVAL;
            }
        }
        self.sample();
        self.write();
    }

    fn on_event(&mut self, event: Event) {
        if !self.introduced {
            self.introduce();
        }
        match event {
            Event::Start(view) => self.start(view),
            Event::End(end) => self.end(&end),
            Event::Metric(metric) => self.push(Line::Metric(self.metric(metric))),
            Event::Point(point) => self.push(Line::Point(self.point(point))),
            Event::Artifact(artifact) => self.push(Line::Artifact(self.artifact(artifact))),
            _ => {}
        }
        if self.measuring == 0 && self.pending.len() >= PENDING_LIMIT {
            self.write();
        }
    }

    fn introduce(&mut self) {
        self.introduced = true;
        self.push(Line::Process(ProcessLine {
            version: FORMAT_VERSION,
            origin: self.origin.tag().to_owned(),
            pid: std::process::id(),
            parent: self.origin.parent().map(str::to_owned),
            time: unix_seconds(SystemTime::now()),
        }));
    }

    fn start(&mut self, view: TaskView) {
        let kind = match view.kind() {
            event::TaskKind::Measure => {
                self.measuring += 1;
                TaskKind::Measure
            }
            _ => TaskKind::Work,
        };
        let fields = view.fields().iter();
        let fields = fields.map(|field| (field.name.to_string(), (&field.value).into()));
        self.push(Line::Start(StartLine {
            id: self.global_id(view.id()),
            parent: view.parent().map(|parent| self.global_id(parent)),
            name: view.name().to_owned(),
            kind,
            fields: fields.collect(),
            unit: view.unit().map(str::to_owned),
            time: unix_seconds(view.started_at()),
        }));
        self.open.insert(
            view.id(),
            OpenTask {
                view,
                written: None,
            },
        );
    }

    fn end(&mut self, end: &TaskEnd) {
        if let Some(mut task) = self.open.remove(&end.task) {
            self.progress(&mut task);
            if task.view.kind() == event::TaskKind::Measure {
                self.measuring -= 1;
            }
        }
        let (outcome, reason) = match &end.outcome {
            Outcome::Succeeded => (crate::format::Outcome::Succeeded, None),
            Outcome::Failed { reason } => (crate::format::Outcome::Failed, Some(reason.clone())),
            Outcome::Panicked => (crate::format::Outcome::Panicked, None),
            Outcome::Cancelled => (crate::format::Outcome::Cancelled, None),
            _ => (crate::format::Outcome::Unknown, None),
        };
        self.push(Line::End(EndLine {
            id: self.global_id(end.task),
            outcome,
            reason,
            time: unix_seconds(end.time),
        }));
    }

    /// Queues the progress of open tasks that changed since the last sample.
    fn sample(&mut self) {
        let mut open = std::mem::take(&mut self.open);
        for task in open.values_mut() {
            self.progress(task);
        }
        self.open = open;
    }

    fn progress(&mut self, task: &mut OpenTask) {
        let now = (task.view.progress(), task.view.message());
        let unmoved = now == (Progress::default(), None);
        if unmoved || task.written.as_ref() == Some(&now) {
            return;
        }
        let (progress, message) = &now;
        let line = ProgressLine {
            id: self.global_id(task.view.id()),
            done: progress.done,
            total: progress.total,
            message: message.as_deref().map(str::to_owned),
            time: unix_seconds(SystemTime::now()),
        };
        task.written = Some(now);
        self.push(Line::Progress(line));
    }

    fn metric(&self, metric: event::Metric) -> MetricLine {
        let better = metric.direction.map(|direction| match direction {
            Direction::HigherIsBetter => Better::Higher,
            Direction::LowerIsBetter => Better::Lower,
        });
        MetricLine {
            task: metric.task.map(|task| self.global_id(task)),
            name: metric.name.into_owned(),
            value: metric.value,
            unit: metric.unit.map(|unit| unit.into_owned()),
            better,
            time: unix_seconds(metric.time),
        }
    }

    fn point(&self, point: event::Point) -> PointLine {
        PointLine {
            task: point.task.map(|task| self.global_id(task)),
            series: point.series.into_owned(),
            step: point.step,
            value: point.value,
            time: unix_seconds(point.time),
        }
    }

    fn artifact(&self, artifact: event::Artifact) -> ArtifactLine {
        ArtifactLine {
            task: artifact.task.map(|task| self.global_id(task)),
            path: artifact.path.display().to_string(),
            time: unix_seconds(artifact.time),
        }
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
