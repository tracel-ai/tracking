use crate::render;
use crate::tree::{End, NodeId, Notice, Reading, Remote, Task, Tree};
use std::collections::{HashMap, HashSet};
use std::mem;
use tracking_jsonl::format::{Line, VERSION};

/// A table of the sources of report lines, and the tasks they started, linked by the global
/// ids the lines use.
#[derive(Debug, Default)]
pub(crate) struct Sources {
    names: HashMap<String, usize>,
    sources: Vec<Source>,
    /// Maps a global task id to the node of the task. It may hold the id of a task the tree
    /// has removed.
    ids: HashMap<String, NodeId>,
    /// Maps the global id of a task that hasn't started to the roots that name it as their
    /// parent, in the order they started.
    waiting: HashMap<String, Vec<NodeId>>,
    next_node: u64,
}

/// What one source has written.
#[derive(Debug, Default)]
struct Source {
    /// Maps each process's origin to its parent task.
    processes: HashMap<String, Option<String>>,
    /// Origins of processes that write a newer version of the format.
    newer: HashSet<String>,
    /// The tasks the source started, with their global ids.
    tasks: Vec<(NodeId, String)>,
}

impl Sources {
    /// Applies a line of `source`. A line that doesn't fit what the source wrote before is
    /// ignored.
    pub(crate) fn apply(&mut self, tree: &mut Tree, source: &str, line: Line) -> Option<Notice> {
        let slot = self.slot(source);
        if written_by(&line).is_some_and(|origin| self.sources[slot].newer.contains(origin)) {
            return None;
        }
        match line {
            Line::Process(process) if process.version > VERSION => {
                self.sources[slot].newer.insert(process.origin);
                None
            }
            Line::Process(process) => {
                let processes = &mut self.sources[slot].processes;
                processes.insert(process.origin, process.parent);
                None
            }
            Line::TaskStart(start) => {
                let parent = match &start.parent {
                    Some(parent) => Some(parent.clone()),
                    None => self.sources[slot]
                        .processes
                        .get(origin(&start.task))
                        .cloned()
                        .flatten(),
                };
                let id = start.task.clone();
                self.start(tree, slot, parent, Remote::from_line(start), id);
                None
            }
            Line::TaskUpdate(update) => {
                let node = self.node(tree, &update.task)?;
                tree.remote_mut(node)?.update(update);
                None
            }
            Line::TaskEnd(end) => {
                let node = self.node(tree, &end.task)?;
                let started_at = tree.get(node)?.task.started_at();
                let ended = tree.end(node, End::from_line(end, started_at));
                ended.map(Notice::Ended)
            }
            Line::Metric(metric) => match metric.task.as_deref() {
                Some(task) => {
                    let node = self.node(tree, task);
                    let _ = tree.metric(node, Reading::from(metric));
                    None
                }
                None => {
                    let reading = Reading::from(metric);
                    Some(Notice::Loose(render::loose_metric(&reading)))
                }
            },
            Line::Event(event) => {
                let node = event.task.as_deref().and_then(|task| self.node(tree, task));
                tree.event(node);
                None
            }
            Line::Output(output) => match output.task.as_deref() {
                Some(task) => {
                    let node = self.node(tree, task);
                    tree.output(node, &output.name, &output.value);
                    None
                }
                None => {
                    let line = render::loose_output(&output.name, &output.value);
                    Some(Notice::Loose(line))
                }
            },
            _ => None,
        }
    }

    /// Forgets everything `source` wrote: its tasks leave the tree, and tasks of other sources
    /// that were under them become roots until the tasks start again.
    pub(crate) fn restart(&mut self, tree: &mut Tree, source: &str) {
        let Some(&slot) = self.names.get(source) else {
            return;
        };
        let forgotten = mem::take(&mut self.sources[slot]);
        let gone: HashSet<NodeId> = forgotten.tasks.iter().map(|&(node, _)| node).collect();
        for (node, id) in forgotten.tasks {
            if self.ids.get(&id) == Some(&node) {
                self.ids.remove(&id);
            }
            for orphan in tree.detach(node) {
                if !gone.contains(&orphan) {
                    self.waiting.entry(id.clone()).or_default().push(orphan);
                }
            }
        }
    }

    fn start(
        &mut self,
        tree: &mut Tree,
        slot: usize,
        parent: Option<String>,
        task: Remote,
        id: String,
    ) {
        if self.node(tree, &id).is_some() {
            return;
        }
        let node = NodeId::new(self.next_node);
        self.next_node += 1;
        let parent = parent.filter(|parent| *parent != id);
        let parent_node = parent.as_deref().and_then(|parent| self.node(tree, parent));
        tree.start(node, parent_node, Task::Remote(task));
        if let (None, Some(parent)) = (parent_node, parent) {
            self.waiting.entry(parent).or_default().push(node);
        }
        for child in self.waiting.remove(&id).unwrap_or_default() {
            tree.adopt(child, node);
        }
        self.sources[slot].tasks.push((node, id.clone()));
        self.ids.insert(id, node);
        self.forget_removed(tree);
    }

    /// Returns the node of the task with the global id `id`, if it is in the tree.
    fn node(&self, tree: &Tree, id: &str) -> Option<NodeId> {
        self.ids
            .get(id)
            .copied()
            .filter(|&node| tree.contains(node))
    }

    fn slot(&mut self, source: &str) -> usize {
        if let Some(&slot) = self.names.get(source) {
            return slot;
        }
        self.sources.push(Source::default());
        self.names.insert(source.to_owned(), self.sources.len() - 1);
        self.sources.len() - 1
    }

    /// Drops the ids of tasks the tree removed, once they are most of the table.
    fn forget_removed(&mut self, tree: &Tree) {
        if self.ids.len() <= 2 * tree.len() + 1024 {
            return;
        }
        self.ids.retain(|_, &mut node| tree.contains(node));
        for children in self.waiting.values_mut() {
            children.retain(|&node| tree.contains(node));
        }
        self.waiting.retain(|_, children| !children.is_empty());
        for source in &mut self.sources {
            source.tasks.retain(|&(node, _)| tree.contains(node));
        }
    }
}

/// The origin of the process that wrote the line, if the line says.
fn written_by(line: &Line) -> Option<&str> {
    match line {
        Line::TaskStart(start) => Some(origin(&start.task)),
        Line::TaskUpdate(update) => Some(origin(&update.task)),
        Line::TaskEnd(end) => Some(origin(&end.task)),
        Line::Metric(metric) => loose_origin(&metric.task, &metric.origin),
        Line::Event(event) => loose_origin(&event.task, &event.origin),
        Line::Output(output) => loose_origin(&output.task, &output.origin),
        _ => None,
    }
}

fn loose_origin<'a>(task: &'a Option<String>, own: &'a Option<String>) -> Option<&'a str> {
    match task {
        Some(task) => Some(origin(task)),
        None => own.as_deref(),
    }
}

/// The origin of a global task id: everything before the first `.`.
fn origin(task: &str) -> &str {
    task.split_once('.').map_or(task, |(origin, _)| origin)
}
