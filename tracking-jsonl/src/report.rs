use crate::format::{
    EventLine, Line, MetricLine, OutputLine, TaskEndLine, TaskStartLine, TaskUpdateLine, VERSION,
};
use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::Path;
use std::str::FromStr;
use tracking_core::Attributes;

/// A report read from a file, as a tree of tasks from every process that wrote to it.
///
/// [`Display`](std::fmt::Display) prints the tree as text, one task per line, and
/// [`FromStr`] reads a report from a string.
///
/// ```no_run
/// let report = tracking_jsonl::Report::read("report.jsonl")?;
/// for task in report.tasks() {
///     if let Some(latency) = task.metric("latency") {
///         println!("{}: {}", task.name, latency.value);
///     }
/// }
/// print!("{report}");
/// # Ok::<_, std::io::Error>(())
/// ```
///
/// A report can also be built while the file is written, with [`Report::push`]. The tree is
/// kept linked as lines arrive: a task whose parent hasn't started yet is a root until it
/// does.
///
/// ```
/// let mut report = tracking_jsonl::Report::new();
/// report.push(r#"{"type":"task_start","task":"b.1","parent":"a.1","name":"child","time":2}"#);
/// assert_eq!(report.roots().next().unwrap().name, "child");
/// report.push(r#"{"type":"task_start","task":"a.1","name":"parent","time":1}"#);
/// let parent = report.roots().next().unwrap();
/// assert_eq!(report.children(parent).next().unwrap().name, "child");
/// ```
#[derive(Clone, Debug, Default)]
pub struct Report {
    tasks: Vec<TaskRecord>,
    index: HashMap<String, usize>,
    roots: Vec<String>,
    loose: Loose,
    skipped: usize,
    /// Maps each process's origin to its parent task.
    processes: HashMap<String, Option<String>>,
    /// Origins of processes that write a newer version of the format.
    newer: HashSet<String>,
    /// Maps a parent that hasn't started yet to the tasks waiting for it, in start order.
    waiting: HashMap<String, Vec<String>>,
}

/// Metrics, events and outputs recorded with no task.
#[derive(Clone, Debug, Default)]
struct Loose {
    metrics: Vec<MetricLine>,
    events: Vec<EventLine>,
    outputs: Vec<OutputLine>,
}

/// A task in a report.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct TaskRecord {
    /// The task's global id.
    pub id: String,
    /// The global id of the parent task, which may be in another process. `None` for a root.
    pub parent: Option<String>,
    /// The global ids of the child tasks, in the order they started.
    pub children: Vec<String>,
    /// The task's name.
    pub name: String,
    /// The task's attributes, with every update applied.
    pub attributes: Attributes,
    /// The unit of the task's steps, like `"B"`.
    pub unit: Option<String>,
    /// Start time, in seconds since the Unix epoch.
    pub started_at: f64,
    /// Steps done, as last written.
    pub done: u64,
    /// Total number of steps, if known.
    pub total: Option<u64>,
    /// What the task was doing, as last written.
    pub message: Option<String>,
    /// The task's metrics, in the order they were recorded.
    pub metrics: Vec<MetricLine>,
    /// The task's events.
    pub events: Vec<EventLine>,
    /// What the task produced.
    pub outputs: Vec<OutputLine>,
    /// How the task ended. `None` if it is still running or its process died.
    pub end: Option<TaskEndLine>,
}

impl TaskRecord {
    /// Returns how long the task ran, in seconds, if it has ended.
    pub fn duration(&self) -> Option<f64> {
        let end = self.end.as_ref()?;
        let from_times = (end.time - self.started_at).max(0.0);
        Some(end.duration.unwrap_or(from_times))
    }

    /// Returns the last value of the metric named `name`.
    pub fn metric(&self, name: &str) -> Option<&MetricLine> {
        self.metrics.iter().rev().find(|metric| metric.name == name)
    }

    fn new(start: TaskStartLine) -> TaskRecord {
        TaskRecord {
            id: start.task,
            parent: None,
            children: Vec::new(),
            name: start.name,
            attributes: start.attributes,
            unit: start.unit,
            started_at: start.time,
            done: 0,
            total: None,
            message: None,
            metrics: Vec::new(),
            events: Vec::new(),
            outputs: Vec::new(),
            end: None,
        }
    }

    fn update(&mut self, update: TaskUpdateLine) {
        if let Some(done) = update.done {
            self.done = done;
            self.total = update.total;
            self.message = update.message;
        }
        self.attributes.extend(update.attributes);
    }
}

impl Report {
    /// Returns an empty report.
    pub fn new() -> Report {
        Report::default()
    }

    /// Reads the report at `path`.
    pub fn read(path: impl AsRef<Path>) -> io::Result<Report> {
        Report::from_reader(BufReader::new(File::open(path)?))
    }

    /// Reads a report from `reader`.
    ///
    /// Lines that can't be parsed, like a line cut short by a killed process, are skipped
    /// and counted in [`Report::skipped`].
    pub fn from_reader(reader: impl BufRead) -> io::Result<Report> {
        let mut report = Report::new();
        for line in reader.lines() {
            report.push(&line?);
        }
        Ok(report)
    }

    /// Adds one line of the file, without its newline.
    ///
    /// A line that can't be parsed, or that belongs to a process writing a newer version of
    /// the format, is skipped and counted in [`Report::skipped`]. A blank line is ignored.
    /// Pass only whole lines: the last line of a file being written may not be finished yet.
    pub fn push(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        match text.parse() {
            Ok(line) => self.add(line),
            Err(_) => {
                self.skipped += 1;
                // A newer version may change a process line so it no longer parses, but
                // its later lines must still be skipped.
                if let Some(origin) = newer_process(text) {
                    self.newer.insert(origin);
                }
            }
        }
    }

    /// Returns the root tasks, in the order they started.
    pub fn roots(&self) -> impl Iterator<Item = &TaskRecord> {
        self.roots.iter().filter_map(|id| self.get(id))
    }

    /// Returns the children of `task`, in the order they started.
    pub fn children<'a>(&'a self, task: &'a TaskRecord) -> impl Iterator<Item = &'a TaskRecord> {
        task.children.iter().filter_map(|id| self.get(id))
    }

    /// Returns every task, in the order they started.
    pub fn tasks(&self) -> impl Iterator<Item = &TaskRecord> {
        self.tasks.iter()
    }

    /// Returns the task with the global id `id`.
    pub fn get(&self, id: &str) -> Option<&TaskRecord> {
        self.index.get(id).map(|&index| &self.tasks[index])
    }

    /// Returns the metrics recorded with no task.
    pub fn loose_metrics(&self) -> &[MetricLine] {
        &self.loose.metrics
    }

    /// Returns the events recorded with no task.
    pub fn loose_events(&self) -> &[EventLine] {
        &self.loose.events
    }

    /// Returns the outputs recorded with no task.
    pub fn loose_outputs(&self) -> &[OutputLine] {
        &self.loose.outputs
    }

    /// Returns the number of tasks.
    pub fn len(&self) -> usize {
        self.tasks.len()
    }

    /// Returns `true` if there are no tasks.
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    /// Returns the number of lines that were skipped.
    pub fn skipped(&self) -> usize {
        self.skipped
    }
}

impl FromStr for Report {
    type Err = Infallible;

    /// Reads a report from a string. Lines that can't be parsed are skipped.
    fn from_str(text: &str) -> Result<Report, Infallible> {
        let mut report = Report::new();
        for line in text.lines() {
            report.push(line);
        }
        Ok(report)
    }
}

impl Report {
    fn add(&mut self, line: Line) {
        let written_by = match &line {
            Line::TaskStart(start) => Some(origin(&start.task)),
            Line::TaskUpdate(update) => Some(origin(&update.task)),
            Line::TaskEnd(end) => Some(origin(&end.task)),
            Line::Metric(metric) => loose_origin(&metric.task, &metric.origin),
            Line::Event(event) => loose_origin(&event.task, &event.origin),
            Line::Output(output) => loose_origin(&output.task, &output.origin),
            _ => None,
        };
        if written_by.is_some_and(|written_by| self.newer.contains(written_by)) {
            self.skipped += 1;
            return;
        }
        match line {
            Line::Process(process) if process.version > VERSION => {
                self.newer.insert(process.origin);
            }
            Line::Process(process) => {
                self.processes.insert(process.origin, process.parent);
            }
            Line::TaskStart(start) => self.start(start),
            Line::TaskUpdate(update) => {
                if let Some(task) = self.task_mut(&update.task) {
                    task.update(update);
                }
            }
            Line::TaskEnd(end) => {
                if let Some(task) = self.task_mut(&end.task) {
                    task.end = Some(end);
                }
            }
            Line::Metric(metric) => match self.attached_to(metric.task.as_deref()) {
                Some(task) => task.metrics.push(metric),
                None => self.loose.metrics.push(metric),
            },
            Line::Event(event) => match self.attached_to(event.task.as_deref()) {
                Some(task) => task.events.push(event),
                None => self.loose.events.push(event),
            },
            Line::Output(output) => match self.attached_to(output.task.as_deref()) {
                Some(task) => task.outputs.push(output),
                None => self.loose.outputs.push(output),
            },
            _ => {}
        }
    }

    /// Adds a task and links it. A task without a parent uses its process's parent. A task
    /// whose parent hasn't started is a root until the parent starts.
    fn start(&mut self, start: TaskStartLine) {
        if self.index.contains_key(&start.task) {
            return;
        }
        let parent = match &start.parent {
            Some(parent) => Some(parent.clone()),
            None => self.processes.get(origin(&start.task)).cloned().flatten(),
        };
        let id = start.task.clone();
        self.index.insert(id.clone(), self.tasks.len());
        self.tasks.push(TaskRecord::new(start));
        match parent {
            Some(parent) if parent == id => self.roots.push(id.clone()),
            Some(parent) if self.index.contains_key(&parent) => self.link(&id, &parent),
            Some(parent) => {
                self.waiting.entry(parent).or_default().push(id.clone());
                self.roots.push(id.clone());
            }
            None => self.roots.push(id.clone()),
        }
        if let Some(mut children) = self.waiting.remove(&id) {
            // A child that is also an ancestor would make a loop, so it stays a root.
            children.retain(|child| !self.has_ancestor(&id, child));
            let linked: HashSet<&String> = children.iter().collect();
            self.roots.retain(|root| !linked.contains(root));
            for child in &children {
                self.link(child, &id);
            }
        }
    }

    fn link(&mut self, child: &str, parent: &str) {
        let parent_index = self.index[parent];
        self.tasks[parent_index].children.push(child.to_owned());
        let child_index = self.index[child];
        self.tasks[child_index].parent = Some(parent.to_owned());
    }

    /// Returns `true` if `ancestor` is above `task` in the tree.
    fn has_ancestor(&self, task: &str, ancestor: &str) -> bool {
        let mut task = self.get(task);
        while let Some(parent) = task.and_then(|task| task.parent.as_deref()) {
            if parent == ancestor {
                return true;
            }
            task = self.get(parent);
        }
        false
    }

    fn task_mut(&mut self, id: &str) -> Option<&mut TaskRecord> {
        let index = *self.index.get(id)?;
        Some(&mut self.tasks[index])
    }

    fn attached_to(&mut self, task: Option<&str>) -> Option<&mut TaskRecord> {
        self.task_mut(task?)
    }
}

/// The origin of a metric, event or output line: from its task, or its own when it has
/// none.
fn loose_origin<'a>(task: &'a Option<String>, own: &'a Option<String>) -> Option<&'a str> {
    match task {
        Some(task) => Some(origin(task)),
        None => own.as_deref(),
    }
}

/// The origin of a process line that is newer than this reader, read leniently.
fn newer_process(text: &str) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Header {
        r#type: String,
        version: u32,
        origin: String,
    }
    let header: Header = serde_json::from_str(text).ok()?;
    (header.r#type == "process" && header.version > VERSION).then_some(header.origin)
}

/// The origin of a global task id: everything before the first `.`.
fn origin(task: &str) -> &str {
    task.split_once('.').map_or(task, |(origin, _)| origin)
}
