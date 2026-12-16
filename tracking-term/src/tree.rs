use std::collections::HashMap;
use std::time::Duration;
use tracking_core::TaskId;
use tracking_core::Value;
use tracking_core::record::{Event, Metric, Outcome, Output, TaskEnd, TaskView};

/// Finished children kept at each end of a task's list. The others are only counted.
pub(crate) const KEPT_EACH_END: usize = 3;

/// Tasks that haven't been printed yet.
#[derive(Debug, Default)]
pub(crate) struct Tree {
    nodes: HashMap<TaskId, Node>,
    roots: Vec<TaskId>,
}

#[derive(Debug)]
pub(crate) struct Node {
    pub(crate) view: TaskView,
    parent: Option<TaskId>,
    pub(crate) children: Vec<TaskId>,
    /// Finished children removed to save memory.
    pub(crate) dropped: usize,
    pub(crate) end: Option<End>,
    /// The last value of each metric, in order of first appearance.
    pub(crate) metrics: Vec<Metric>,
    pub(crate) events: usize,
    /// Each output name, in order of first appearance.
    pub(crate) outputs: Vec<Produced>,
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
    pub(crate) outcome: Outcome,
    pub(crate) took: Duration,
}

impl Tree {
    pub(crate) fn get(&self, task: TaskId) -> Option<&Node> {
        self.nodes.get(&task)
    }

    pub(crate) fn roots(&self) -> &[TaskId] {
        &self.roots
    }

    pub(crate) fn start(&mut self, view: &TaskView) {
        let parent = view
            .parent()
            .filter(|parent| self.nodes.contains_key(parent));
        match parent.and_then(|parent| self.nodes.get_mut(&parent)) {
            Some(parent) => parent.children.push(view.id()),
            None => self.roots.push(view.id()),
        }
        let node = Node {
            view: view.clone(),
            parent,
            children: Vec::new(),
            dropped: 0,
            end: None,
            metrics: Vec::new(),
            events: 0,
            outputs: Vec::new(),
        };
        self.nodes.insert(view.id(), node);
    }

    /// Returns the root of the task if it and everything under it have now ended.
    ///
    /// A task can end before its children, so a root stays in the tree until the last task
    /// under it ends.
    pub(crate) fn end(&mut self, end: &TaskEnd) -> Option<TaskId> {
        let node = self.nodes.get_mut(&end.task())?;
        node.end = Some(End {
            outcome: end.outcome().clone(),
            took: end.duration(),
        });
        let mut task = end.task();
        while let Some(parent) = self.nodes.get(&task)?.parent {
            self.compact(parent);
            task = parent;
        }
        self.is_done(task).then_some(task)
    }

    /// Returns `false` if the metric's task isn't in the tree.
    pub(crate) fn metric(&mut self, metric: &Metric) -> bool {
        let Some(node) = self.node_mut(metric.task()) else {
            return false;
        };
        let last = node
            .metrics
            .iter_mut()
            .find(|last| last.name() == metric.name());
        match last {
            Some(last) => *last = metric.clone(),
            None => node.metrics.push(metric.clone()),
        }
        true
    }

    pub(crate) fn event(&mut self, event: &Event) {
        if let Some(node) = self.node_mut(event.task()) {
            node.events += 1;
        }
    }

    /// Returns `false` if the output's task isn't in the tree.
    pub(crate) fn output(&mut self, output: &Output) -> bool {
        let Some(node) = self.node_mut(output.task()) else {
            return false;
        };
        let produced = node
            .outputs
            .iter_mut()
            .find(|produced| produced.name == output.name());
        match produced {
            Some(produced) => {
                produced.last = output.value().clone();
                produced.count += 1;
            }
            None => node.outputs.push(Produced {
                name: output.name().to_owned(),
                last: output.value().clone(),
                count: 1,
            }),
        }
        true
    }

    /// Removes a root and all its descendants.
    pub(crate) fn remove_root(&mut self, root: TaskId) {
        self.roots.retain(|&task| task != root);
        self.remove(root);
    }

    /// Removes the finished children of `parent` that are not among the first or last few,
    /// once nothing under them is still running.
    fn compact(&mut self, parent: TaskId) {
        let Some(node) = self.nodes.get(&parent) else {
            return;
        };
        let finished: Vec<TaskId> = node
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
    pub(crate) fn is_done(&self, task: TaskId) -> bool {
        self.nodes.get(&task).is_some_and(|node| {
            node.end.is_some() && node.children.iter().all(|&child| self.is_done(child))
        })
    }

    fn remove(&mut self, task: TaskId) {
        let mut stack = vec![task];
        while let Some(task) = stack.pop() {
            if let Some(node) = self.nodes.remove(&task) {
                stack.extend(node.children);
            }
        }
    }

    fn node_mut(&mut self, task: Option<TaskId>) -> Option<&mut Node> {
        self.nodes.get_mut(&task?)
    }
}
