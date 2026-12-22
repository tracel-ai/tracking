use crate::end::End;
use crate::loose;
use crate::reading::Reading;
use crate::task::{Remote, Task};
use crate::tree::{NodeId, Notice, Tree};
use std::collections::{HashMap, HashSet};
use tracking_jsonl::format::{Line, TaskStartLine};
use tracking_jsonl::{Processes, ReadLine};

#[cfg(test)]
mod tests;

/// The sources of report lines, and the tasks they started, linked by the global ids the
/// lines use.
#[derive(Debug, Default)]
pub struct Sources {
    sources: HashMap<String, Source>,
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
    processes: Processes,
    /// The tasks the source started, with their global ids.
    tasks: Vec<(NodeId, String)>,
}

impl Sources {
    /// Applies a line of `source`. A line that can't be read, or that doesn't fit what the
    /// source wrote before, changes nothing.
    pub fn apply(&mut self, tree: &mut Tree, source: &str, text: &str) -> Option<Notice> {
        let ReadLine::Line(line) = self.source(source)?.processes.read(text) else {
            return None;
        };
        match line {
            Line::TaskStart(start) => {
                self.start(tree, source, start);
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
            Line::Metric(metric) => {
                let node = self.node_of(tree, metric.task.as_deref());
                loose::metric(tree, node, Reading::from(metric))
            }
            Line::Event(event) => {
                let node = self.node_of(tree, event.task.as_deref());
                tree.event(node);
                None
            }
            Line::Output(output) => {
                let node = self.node_of(tree, output.task.as_deref());
                loose::output(tree, node, &output.name, &output.value)
            }
            _ => None,
        }
    }

    /// Forgets everything `source` wrote: its tasks leave the tree, and tasks of other sources
    /// that were under them become roots until the tasks start again. Returns the roots that
    /// are done now that its tasks are gone.
    pub fn restart(&mut self, tree: &mut Tree, source: &str) -> Vec<Notice> {
        let Some(forgotten) = self.sources.remove(source) else {
            return Vec::new();
        };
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
        ended_roots(tree)
    }

    /// Ends the tasks of `source` that are still open as unfinished, and forgets the source.
    /// Returns the roots that are done now.
    pub fn close(&mut self, tree: &mut Tree, source: &str) -> Vec<Notice> {
        if let Some(closed) = self.sources.remove(source) {
            closed.abandon(tree);
        }
        ended_roots(tree)
    }

    /// Closes every source. Returns the roots that are done now.
    pub fn close_all(&mut self, tree: &mut Tree) -> Vec<Notice> {
        for (_, closed) in self.sources.drain() {
            closed.abandon(tree);
        }
        ended_roots(tree)
    }

    fn start(&mut self, tree: &mut Tree, source: &str, start: TaskStartLine) {
        let Some(known) = self.source(source) else {
            return;
        };
        let parent = known.processes.parent_of(&start);
        let id = start.task.clone();
        if self.node(tree, &id).is_some() {
            return;
        }
        let node = NodeId::new(self.next_node);
        self.next_node += 1;
        let parent = parent.filter(|parent| *parent != id);
        let parent_node = parent.as_deref().and_then(|parent| self.node(tree, parent));
        tree.start(node, parent_node, Task::Remote(Remote::from_line(start)));
        if let (None, Some(parent)) = (parent_node, parent) {
            self.waiting.entry(parent).or_default().push(node);
        }
        for child in self.waiting.remove(&id).unwrap_or_default() {
            tree.adopt(child, node);
        }
        if let Some(known) = self.source(source) {
            known.tasks.push((node, id.clone()));
        }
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

    fn node_of(&self, tree: &Tree, id: Option<&str>) -> Option<NodeId> {
        self.node(tree, id?)
    }

    fn source(&mut self, name: &str) -> Option<&mut Source> {
        if !self.sources.contains_key(name) {
            self.sources.insert(name.to_owned(), Source::default());
        }
        self.sources.get_mut(name)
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
        for source in self.sources.values_mut() {
            source.tasks.retain(|&(node, _)| tree.contains(node));
        }
    }
}

impl Source {
    fn abandon(self, tree: &mut Tree) {
        for (node, _) in self.tasks {
            tree.abandon(node);
        }
    }
}

fn ended_roots(tree: &Tree) -> Vec<Notice> {
    let roots = tree.done_roots();
    roots.into_iter().map(Notice::Ended).collect()
}
