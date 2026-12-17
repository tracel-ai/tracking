use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tracking_core::record::{Better, Metric, Outcome, TaskEnd, TaskView};
use tracking_core::{Attributes, Progress, TaskId, Value};
use tracking_jsonl::format::{self, MetricLine, TaskEndLine, TaskStartLine, TaskUpdateLine};

/// Finished children kept at each end of a task's list. The others are only counted.
pub(crate) const KEPT_EACH_END: usize = 3;

/// Identifies a task in a [`Tree`]. Ids of tasks from this process are the tasks' own ids,
/// and ids of tasks read from reports are numbered by the reader, so one tree never mixes
/// the two.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct NodeId(u64);

impl NodeId {
    pub(crate) fn new(number: u64) -> NodeId {
        NodeId(number)
    }
}

impl From<TaskId> for NodeId {
    fn from(task: TaskId) -> NodeId {
        NodeId(task.into_u64())
    }
}

/// What the caller has to print after a record changed the tree.
#[derive(Debug)]
pub(crate) enum Notice {
    /// A root and everything under it ended: print its tree and remove it.
    Ended(NodeId),
    /// A line to print as it is.
    Loose(String),
}

/// Tasks that haven't been printed yet.
#[derive(Debug, Default)]
pub(crate) struct Tree {
    nodes: HashMap<NodeId, Node>,
    roots: Vec<NodeId>,
}

#[derive(Debug)]
pub(crate) struct Node {
    pub(crate) task: Task,
    parent: Option<NodeId>,
    pub(crate) children: Vec<NodeId>,
    /// Finished children removed to save memory.
    pub(crate) dropped: usize,
    pub(crate) end: Option<End>,
    /// The last value of each metric, in order of first appearance.
    pub(crate) metrics: Vec<Reading>,
    pub(crate) events: usize,
    /// Each output name, in order of first appearance.
    pub(crate) outputs: Vec<Produced>,
}

/// A task of this process, which is read as it runs, or one read from a report.
#[derive(Debug)]
pub(crate) enum Task {
    Local(TaskView),
    Remote(Remote),
}

impl Task {
    pub(crate) fn name(&self) -> &str {
        match self {
            Task::Local(view) => view.name(),
            Task::Remote(remote) => &remote.name,
        }
    }

    pub(crate) fn attributes(&self) -> Attributes {
        match self {
            Task::Local(view) => view.attributes(),
            Task::Remote(remote) => remote.attributes.clone(),
        }
    }

    pub(crate) fn unit(&self) -> Option<&str> {
        match self {
            Task::Local(view) => view.unit(),
            Task::Remote(remote) => remote.unit.as_deref(),
        }
    }

    pub(crate) fn progress(&self) -> Progress {
        match self {
            Task::Local(view) => view.progress(),
            Task::Remote(remote) => remote.progress(),
        }
    }

    pub(crate) fn message(&self) -> Option<String> {
        match self {
            Task::Local(view) => view.message(),
            Task::Remote(remote) => remote.message.clone(),
        }
    }

    pub(crate) fn started_at(&self) -> SystemTime {
        match self {
            Task::Local(view) => view.started_at(),
            Task::Remote(remote) => remote.started_at,
        }
    }

    pub(crate) fn elapsed(&self) -> Duration {
        match self {
            Task::Local(view) => view.elapsed(),
            Task::Remote(remote) => remote.started_at.elapsed().unwrap_or_default(),
        }
    }
}

/// A task read from a report, as its lines last described it.
#[derive(Debug)]
pub(crate) struct Remote {
    name: String,
    attributes: Attributes,
    unit: Option<String>,
    started_at: SystemTime,
    done: u64,
    total: Option<u64>,
    message: Option<String>,
}

impl Remote {
    pub(crate) fn from_line(start: TaskStartLine) -> Remote {
        Remote {
            started_at: time(start.time),
            name: start.name,
            attributes: start.attributes,
            unit: start.unit,
            done: 0,
            total: None,
            message: None,
        }
    }

    /// Applies an update the way a report does: `done`, `total` and `message` come together.
    pub(crate) fn update(&mut self, update: TaskUpdateLine) {
        if let Some(done) = update.done {
            self.done = done;
            self.total = update.total;
            self.message = update.message;
        }
        self.attributes.extend(update.attributes);
    }

    fn progress(&self) -> Progress {
        let mut progress = Progress::default();
        progress.done = self.done;
        progress.total = self.total;
        progress
    }
}

/// A metric as the tree shows it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Reading {
    pub(crate) name: String,
    pub(crate) value: f64,
    pub(crate) unit: Option<String>,
    pub(crate) better: Option<Better>,
}

impl From<&Metric> for Reading {
    fn from(metric: &Metric) -> Reading {
        Reading {
            name: metric.name().to_owned(),
            value: metric.value(),
            unit: metric.unit().map(str::to_owned),
            better: metric.better(),
        }
    }
}

impl From<MetricLine> for Reading {
    fn from(metric: MetricLine) -> Reading {
        let better = match metric.better {
            Some(format::Better::Higher) => Some(Better::Higher),
            Some(format::Better::Lower) => Some(Better::Lower),
            _ => None,
        };
        Reading {
            name: metric.name,
            value: metric.value,
            unit: metric.unit,
            better,
        }
    }
}

/// The outputs of one name.
#[derive(Debug)]
pub(crate) struct Produced {
    pub(crate) name: String,
    pub(crate) last: Value,
    pub(crate) count: usize,
}

#[derive(Debug)]
pub(crate) struct End {
    pub(crate) outcome: Ended,
    pub(crate) took: Duration,
}

/// How a task ended.
#[derive(Debug)]
pub(crate) enum Ended {
    Succeeded,
    Failed(String),
    Panicked,
    Cancelled,
    Unknown,
}

impl From<&TaskEnd> for End {
    fn from(end: &TaskEnd) -> End {
        let outcome = match end.outcome() {
            Outcome::Succeeded => Ended::Succeeded,
            Outcome::Failed { reason } => Ended::Failed(reason.clone()),
            Outcome::Panicked => Ended::Panicked,
            Outcome::Cancelled => Ended::Cancelled,
            _ => Ended::Unknown,
        };
        End {
            outcome,
            took: end.duration(),
        }
    }
}

impl End {
    /// The end of a task that started at `started_at`. A line without a duration gets the
    /// time between the two lines.
    pub(crate) fn from_line(end: TaskEndLine, started_at: SystemTime) -> End {
        let outcome = match end.outcome {
            format::Outcome::Succeeded => Ended::Succeeded,
            format::Outcome::Failed => Ended::Failed(end.reason.unwrap_or_default()),
            format::Outcome::Panicked => Ended::Panicked,
            format::Outcome::Cancelled => Ended::Cancelled,
            _ => Ended::Unknown,
        };
        let took = match end.duration {
            Some(seconds) => seconds_to_duration(seconds),
            None => time(end.time)
                .duration_since(started_at)
                .unwrap_or_default(),
        };
        End { outcome, took }
    }
}

/// The time a line gives, in seconds since the Unix epoch.
pub(crate) fn time(seconds: f64) -> SystemTime {
    UNIX_EPOCH + seconds_to_duration(seconds)
}

fn seconds_to_duration(seconds: f64) -> Duration {
    Duration::try_from_secs_f64(seconds).unwrap_or_default()
}

impl Tree {
    pub(crate) fn get(&self, task: NodeId) -> Option<&Node> {
        self.nodes.get(&task)
    }

    pub(crate) fn contains(&self, task: NodeId) -> bool {
        self.nodes.contains_key(&task)
    }

    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
    }

    pub(crate) fn roots(&self) -> &[NodeId] {
        &self.roots
    }

    /// Adds a task under `parent`, or as a root if `parent` isn't in the tree.
    pub(crate) fn start(&mut self, id: NodeId, parent: Option<NodeId>, task: Task) {
        let parent = parent.filter(|parent| self.nodes.contains_key(parent));
        match parent.and_then(|parent| self.nodes.get_mut(&parent)) {
            Some(parent) => parent.children.push(id),
            None => self.roots.push(id),
        }
        let node = Node {
            task,
            parent,
            children: Vec::new(),
            dropped: 0,
            end: None,
            metrics: Vec::new(),
            events: 0,
            outputs: Vec::new(),
        };
        self.nodes.insert(id, node);
    }

    /// Moves a root under `parent`. Does nothing if `child` isn't a root, `parent` isn't in
    /// the tree, or `parent` is `child` or a task under it.
    pub(crate) fn adopt(&mut self, child: NodeId, parent: NodeId) {
        let is_root = self.roots.contains(&child);
        if !is_root || !self.nodes.contains_key(&parent) || self.is_under(parent, child) {
            return;
        }
        self.roots.retain(|&root| root != child);
        if let Some(parent_node) = self.nodes.get_mut(&parent) {
            parent_node.children.push(child);
        }
        if let Some(child_node) = self.nodes.get_mut(&child) {
            child_node.parent = Some(parent);
        }
    }

    /// Removes one task. Its children become roots, and are returned.
    pub(crate) fn detach(&mut self, task: NodeId) -> Vec<NodeId> {
        let Some(node) = self.nodes.remove(&task) else {
            return Vec::new();
        };
        match node.parent.and_then(|parent| self.nodes.get_mut(&parent)) {
            Some(parent) => parent.children.retain(|&child| child != task),
            None => self.roots.retain(|&root| root != task),
        }
        for child in &node.children {
            if let Some(child) = self.nodes.get_mut(child) {
                child.parent = None;
            }
        }
        self.roots.extend(&node.children);
        node.children
    }

    pub(crate) fn remote_mut(&mut self, task: NodeId) -> Option<&mut Remote> {
        match &mut self.nodes.get_mut(&task)?.task {
            Task::Remote(remote) => Some(remote),
            Task::Local(_) => None,
        }
    }

    /// Returns the root of the task if it and everything under it have now ended.
    ///
    /// A task can end before its children, so a root stays in the tree until the last task
    /// under it ends.
    pub(crate) fn end(&mut self, task: NodeId, end: End) -> Option<NodeId> {
        self.nodes.get_mut(&task)?.end = Some(end);
        let mut task = task;
        while let Some(parent) = self.nodes.get(&task)?.parent {
            self.compact(parent);
            task = parent;
        }
        self.is_done(task).then_some(task)
    }

    /// Records the metric's value on the task. Returns the metric if the task isn't in the
    /// tree.
    pub(crate) fn metric(&mut self, task: Option<NodeId>, metric: Reading) -> Result<(), Reading> {
        let Some(node) = self.node_mut(task) else {
            return Err(metric);
        };
        match node
            .metrics
            .iter_mut()
            .find(|last| last.name == metric.name)
        {
            Some(last) => *last = metric,
            None => node.metrics.push(metric),
        }
        Ok(())
    }

    /// Counts an event of the task. Does nothing if the task isn't in the tree.
    pub(crate) fn event(&mut self, task: Option<NodeId>) {
        if let Some(node) = self.node_mut(task) {
            node.events += 1;
        }
    }

    /// Returns `false` if the output's task isn't in the tree.
    pub(crate) fn output(&mut self, task: Option<NodeId>, name: &str, value: &Value) -> bool {
        let Some(node) = self.node_mut(task) else {
            return false;
        };
        match node
            .outputs
            .iter_mut()
            .find(|produced| produced.name == name)
        {
            Some(produced) => {
                produced.last = value.clone();
                produced.count += 1;
            }
            None => node.outputs.push(Produced {
                name: name.to_owned(),
                last: value.clone(),
                count: 1,
            }),
        }
        true
    }

    /// Removes a root and all its descendants.
    pub(crate) fn remove_root(&mut self, root: NodeId) {
        self.roots.retain(|&task| task != root);
        self.remove(root);
    }

    /// Removes the finished children of `parent` that are not among the first or last few,
    /// once nothing under them is still running.
    fn compact(&mut self, parent: NodeId) {
        let Some(node) = self.nodes.get(&parent) else {
            return;
        };
        let finished: Vec<NodeId> = node
            .children
            .iter()
            .copied()
            .filter(|&child| self.is_done(child))
            .collect();
        if finished.len() <= 2 * KEPT_EACH_END {
            return;
        }
        let removed = &finished[KEPT_EACH_END..finished.len() - KEPT_EACH_END];
        for &child in removed {
            self.remove(child);
        }
        if let Some(node) = self.nodes.get_mut(&parent) {
            node.children.retain(|child| !removed.contains(child));
            node.dropped += removed.len();
        }
    }

    /// Returns `true` if the task and every task under it have ended.
    pub(crate) fn is_done(&self, task: NodeId) -> bool {
        self.nodes.get(&task).is_some_and(|node| {
            node.end.is_some() && node.children.iter().all(|&child| self.is_done(child))
        })
    }

    /// Returns `true` if `task` is `ancestor` or below it.
    fn is_under(&self, task: NodeId, ancestor: NodeId) -> bool {
        let mut task = Some(task);
        while let Some(id) = task {
            if id == ancestor {
                return true;
            }
            task = self.nodes.get(&id).and_then(|node| node.parent);
        }
        false
    }

    fn remove(&mut self, task: NodeId) {
        let mut stack = vec![task];
        while let Some(task) = stack.pop() {
            if let Some(node) = self.nodes.remove(&task) {
                stack.extend(node.children);
            }
        }
    }

    fn node_mut(&mut self, task: Option<NodeId>) -> Option<&mut Node> {
        self.nodes.get_mut(&task?)
    }
}
