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
/// let report = tally_jsonl::Report::read("report.jsonl")?;
/// for task in report.tasks() {
///     if let Some(accuracy) = task.metric("accuracy") {
///         println!("{}: {}", task.name, accuracy.value);
///     }
/// }
/// print!("{report}");
/// # Ok::<_, std::io::Error>(())
/// ```
#[derive(Clone, Debug, Default)]
pub struct Report {
    tasks: Vec<Node>,
    index: HashMap<String, usize>,
    roots: Vec<String>,
    outside: Outside,
    skipped: usize,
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
    /// Reads the report at `path`.
    pub fn read(path: impl AsRef<Path>) -> io::Result<Report> {
        Report::from_reader(BufReader::new(File::open(path)?))
    }

    /// Reads a report from `reader`.
    ///
    /// Lines that can't be parsed, like a line cut short by a killed process, are skipped
    /// and counted in [`Report::skipped`].
    pub fn from_reader(reader: impl BufRead) -> io::Result<Report> {
        let mut assembler = Assembler::default();
        for line in reader.lines() {
            assembler.add(&line?);
        }
        Ok(assembler.finish())
    }

    /// Parses a report from a string. See [`Report::from_reader`].
    pub fn parse(text: &str) -> Report {
        let mut assembler = Assembler::default();
        for line in text.lines() {
            assembler.add(line);
        }
        assembler.finish()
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

/// Builds a report one line at a time. Parents are linked at the end, because a child
/// process's lines can come before its parent's.
#[derive(Default)]
struct Assembler {
    report: Report,
    /// Maps each process's origin to its parent task.
    processes: HashMap<String, Option<String>>,
}

impl Assembler {
    fn add(&mut self, text: &str) {
        if text.trim().is_empty() {
            return;
        }
        let Ok(line) = Line::parse(text) else {
            self.report.skipped += 1;
            return;
        };
        let report = &mut self.report;
        match line {
            Line::Process(process) => {
                self.processes.insert(process.origin, process.parent);
            }
            Line::Start(start) => {
                report.index.insert(start.id.clone(), report.tasks.len());
                report.tasks.push(Node::new(start));
            }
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
                None => self.report.outside.metrics.push(metric),
            },
            Line::Point(point) => match self.attached_to(point.task.as_deref()) {
                Some(task) => task.points.push(point),
                None => self.report.outside.points.push(point),
            },
            Line::Artifact(artifact) => match self.attached_to(artifact.task.as_deref()) {
                Some(task) => task.artifacts.push(artifact),
                None => self.report.outside.artifacts.push(artifact),
            },
            _ => {}
        }
    }

    fn task_mut(&mut self, id: &str) -> Option<&mut Node> {
        let index = *self.report.index.get(id)?;
        Some(&mut self.report.tasks[index])
    }

    fn attached_to(&mut self, task: Option<&str>) -> Option<&mut Node> {
        self.task_mut(task?)
    }

    /// Links each task to its parent. A task without a parent uses its process's parent, and
    /// a task whose parent isn't in the report becomes a root.
    fn finish(mut self) -> Report {
        for index in 0..self.report.tasks.len() {
            let task = &self.report.tasks[index];
            let parent = match &task.parent {
                Some(parent) => Some(parent.clone()),
                None => self.process_parent(&task.id),
            };
            let parent = parent.filter(|parent| self.report.index.contains_key(parent));
            let id = task.id.clone();
            match &parent {
                Some(parent) => {
                    let parent = self.report.index[parent];
                    self.report.tasks[parent].children.push(id);
                }
                None => self.report.roots.push(id),
            }
            self.report.tasks[index].parent = parent;
        }
        self.report
    }

    fn process_parent(&self, task: &str) -> Option<String> {
        let (origin, _) = task.split_once('.')?;
        self.processes.get(origin)?.clone()
    }
}
