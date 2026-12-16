use crate::format::{
    ArtifactLine, EndLine, FieldValue, Line, MetricLine, PointLine, ProgressLine, StartLine,
    TaskKind,
};
use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::Path;

/// A report read from a file, as a tree of tasks from every process that wrote to it.
///
/// [`Display`](std::fmt::Display) prints the tree as text, one task per line.
///
/// ```no_run
/// let report = tracking_jsonl::Report::read("report.jsonl")?;
/// for task in report.tasks() {
///     if let Some(accuracy) = task.metric("accuracy") {
///         println!("{}: {}", task.name, accuracy.value);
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
/// report.push(r#"{"type":"start","id":"b.1","parent":"a.1","name":"child","time":2}"#);
/// assert_eq!(report.roots().next().unwrap().name, "child");
/// report.push(r#"{"type":"start","id":"a.1","name":"parent","time":1}"#);
/// let parent = report.roots().next().unwrap();
/// assert_eq!(report.children(parent).next().unwrap().name, "child");
/// ```
#[derive(Clone, Debug, Default)]
pub struct Report {
    tasks: Vec<Node>,
    index: HashMap<String, usize>,
    roots: Vec<String>,
    outside: Outside,
    skipped: usize,
    /// Maps each process's origin to its parent task.
    processes: HashMap<String, Option<String>>,
    /// Maps a parent that hasn't started yet to the tasks waiting for it, in start order.
    waiting: HashMap<String, Vec<String>>,
}

/// Metrics, points and artifacts recorded with no task.
#[derive(Clone, Debug, Default)]
struct Outside {
    metrics: Vec<MetricLine>,
    points: Vec<PointLine>,
    artifacts: Vec<ArtifactLine>,
}

/// A task in a report.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Node {
    /// The task's global id.
    pub id: String,
    /// The global id of the parent task, which may be in another process. `None` for a root.
    pub parent: Option<String>,
    /// The global ids of the child tasks, in the order they started.
    pub children: Vec<String>,
    /// The task's name.
    pub name: String,
    /// The kind of task.
    pub kind: TaskKind,
    /// The task's fields.
    pub fields: BTreeMap<String, FieldValue>,
    /// The unit of the task's steps, like `"B"`.
    pub unit: Option<String>,
    /// Start time, in seconds since the Unix epoch.
    pub started_at: f64,
    /// The last progress written for the task.
    pub progress: Option<ProgressLine>,
    /// The task's metrics.
    pub metrics: Vec<MetricLine>,
    /// The points of the task's series.
    pub points: Vec<PointLine>,
    /// The task's artifacts.
    pub artifacts: Vec<ArtifactLine>,
    /// How the task ended. `None` if it is still running or its process died.
    pub end: Option<EndLine>,
}

impl Node {
    /// Returns how long the task ran, in seconds, if it has ended.
    pub fn duration(&self) -> Option<f64> {
        let end = self.end.as_ref()?;
        Some((end.time - self.started_at).max(0.0))
    }

    /// Returns the last metric named `name`.
    pub fn metric(&self, name: &str) -> Option<&MetricLine> {
        self.metrics.iter().rev().find(|metric| metric.name == name)
    }

    fn new(start: StartLine) -> Node {
        Node {
            id: start.id,
            parent: start.parent,
            children: Vec::new(),
            name: start.name,
            kind: start.kind,
            fields: start.fields,
            unit: start.unit,
            started_at: start.time,
            progress: None,
            metrics: Vec::new(),
            points: Vec::new(),
            artifacts: Vec::new(),
            end: None,
        }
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

    /// Parses a report from a string. See [`Report::from_reader`].
    pub fn parse(text: &str) -> Report {
        let mut report = Report::new();
        for line in text.lines() {
            report.push(line);
        }
        report
    }

    /// Adds one line of the file, without its newline.
    ///
    /// A line that can't be parsed is skipped and counted in [`Report::skipped`], and a
    /// blank line is ignored. Pass only whole lines: the last line of a file being written
    /// may not be finished yet.
    pub fn push(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        match Line::parse(text) {
            Ok(line) => self.push_line(line),
            Err(_) => self.skipped += 1,
        }
    }

    /// Adds a parsed line. See [`Report::push`].
    pub fn push_line(&mut self, line: Line) {
        match line {
            Line::Process(process) => {
                self.processes.insert(process.origin, process.parent);
            }
            Line::Start(start) => self.start(start),
            Line::Progress(progress) => {
                if let Some(task) = self.task_mut(&progress.id) {
                    task.progress = Some(progress);
                }
            }
            Line::End(end) => {
                if let Some(task) = self.task_mut(&end.id) {
                    task.end = Some(end);
                }
            }
            Line::Metric(metric) => match self.attached_to(metric.task.as_deref()) {
                Some(task) => task.metrics.push(metric),
                None => self.outside.metrics.push(metric),
            },
            Line::Point(point) => match self.attached_to(point.task.as_deref()) {
                Some(task) => task.points.push(point),
                None => self.outside.points.push(point),
            },
            Line::Artifact(artifact) => match self.attached_to(artifact.task.as_deref()) {
                Some(task) => task.artifacts.push(artifact),
                None => self.outside.artifacts.push(artifact),
            },
            _ => {}
        }
    }

    /// Returns the root tasks, in the order they started.
    pub fn roots(&self) -> impl Iterator<Item = &Node> {
        self.roots.iter().filter_map(|id| self.get(id))
    }

    /// Returns the children of `node`, in the order they started.
    pub fn children<'a>(&'a self, node: &'a Node) -> impl Iterator<Item = &'a Node> {
        node.children.iter().filter_map(|id| self.get(id))
    }

    /// Returns every task, in the order they started.
    pub fn tasks(&self) -> impl Iterator<Item = &Node> {
        self.tasks.iter()
    }

    /// Returns the path of `node`: the names of the tasks from its root down to it, each
    /// with its fields in braces, like `train/epoch{index=2}`.
    ///
    /// Ids differ between runs, and paths don't. A metric is identified across reports by
    /// its task's path and its name, which is how runs are compared.
    ///
    /// ```
    /// let report = tracking_jsonl::Report::parse(concat!(
    ///     r#"{"type":"start","id":"a.1","name":"bench","time":0}"#, "\n",
    ///     r#"{"type":"start","id":"a.2","parent":"a.1","name":"matmul","fields":{"size":4096},"time":0}"#,
    /// ));
    /// let matmul = report.get("a.2").unwrap();
    /// assert_eq!(report.path(matmul), "bench/matmul{size=4096}");
    /// ```
    pub fn path(&self, node: &Node) -> String {
        let mut segments = Vec::new();
        let mut next = Some(node);
        while let Some(node) = next {
            let mut segment = node.name.clone();
            if !node.fields.is_empty() {
                let fields: Vec<String> = node
                    .fields
                    .iter()
                    .map(|(name, value)| format!("{name}={value}"))
                    .collect();
                segment = format!("{segment}{{{}}}", fields.join(","));
            }
            segments.push(segment);
            next = node.parent.as_deref().and_then(|parent| self.get(parent));
        }
        segments.reverse();
        segments.join("/")
    }

    /// Returns the task with the global id `id`.
    pub fn get(&self, id: &str) -> Option<&Node> {
        self.index.get(id).map(|&index| &self.tasks[index])
    }

    /// Returns the metrics recorded with no task.
    pub fn metrics(&self) -> &[MetricLine] {
        &self.outside.metrics
    }

    /// Returns the points recorded with no task.
    pub fn points(&self) -> &[PointLine] {
        &self.outside.points
    }

    /// Returns the artifacts recorded with no task.
    pub fn artifacts(&self) -> &[ArtifactLine] {
        &self.outside.artifacts
    }

    /// Returns the number of tasks.
    pub fn len(&self) -> usize {
        self.tasks.len()
    }

    /// Returns `true` if there are no tasks.
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    /// Returns the number of lines that couldn't be parsed.
    pub fn skipped(&self) -> usize {
        self.skipped
    }
}

impl Report {
    /// Adds a task and links it. A task without a parent uses its process's parent. A task
    /// whose parent hasn't started is a root until the parent starts.
    fn start(&mut self, start: StartLine) {
        if self.index.contains_key(&start.id) {
            return;
        }
        let parent = match &start.parent {
            Some(parent) => Some(parent.clone()),
            None => self.process_parent(&start.id),
        };
        let id = start.id.clone();
        let mut node = Node::new(start);
        node.parent = None;
        self.index.insert(id.clone(), self.tasks.len());
        self.tasks.push(node);
        match parent {
            Some(parent) if self.index.contains_key(&parent) => self.link(&id, &parent),
            Some(parent) => {
                self.waiting.entry(parent).or_default().push(id.clone());
                self.roots.push(id.clone());
            }
            None => self.roots.push(id.clone()),
        }
        for child in self.waiting.remove(&id).unwrap_or_default() {
            self.roots.retain(|root| *root != child);
            self.link(&child, &id);
        }
    }

    fn link(&mut self, child: &str, parent: &str) {
        let parent_index = self.index[parent];
        self.tasks[parent_index].children.push(child.to_owned());
        let child_index = self.index[child];
        self.tasks[child_index].parent = Some(parent.to_owned());
    }

    fn task_mut(&mut self, id: &str) -> Option<&mut Node> {
        let index = *self.index.get(id)?;
        Some(&mut self.tasks[index])
    }

    fn attached_to(&mut self, task: Option<&str>) -> Option<&mut Node> {
        self.task_mut(task?)
    }

    fn process_parent(&self, task: &str) -> Option<String> {
        let (origin, _) = task.split_once('.')?;
        self.processes.get(origin)?.clone()
    }
}
