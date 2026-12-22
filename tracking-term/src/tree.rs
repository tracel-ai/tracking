use crate::end::End;
use crate::reading::Reading;
use crate::task::{Remote, Task};
use std::collections::HashMap;
use std::mem;
use tracking_core::{TaskId, Value};

/// Finished children kept at each end of a task's list. The others are only counted.
pub const KEPT_EACH_END: usize = 3;

/// Finished children with failures kept between the two ends of a task's list.
pub const KEPT_WITH_FAILURES: usize = 8;

/// Identifies a task in a [`Tree`]. Ids of tasks from this process are the tasks' own ids,
/// and ids of tasks read from reports are numbered by the reader, so one tree never mixes
/// the two.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeId(u64);

impl NodeId {
    pub fn new(number: u64) -> NodeId {
        NodeId(number)
    }
}

impl From<TaskId> for NodeId {
    fn from(task: TaskId) -> NodeId {
        NodeId(task.into_u64())
    }
}

/// What the caller has to print after a record changed the tree.
#[derive(Debug, PartialEq)]
pub enum Notice {
    /// A root and everything under it ended: print its tree and remove it.
    Ended(NodeId),
    /// A line to print as it is.
    Loose(String),
}

/// Tasks that haven't been printed yet.
#[derive(Debug, Default)]
pub struct Tree {
    nodes: HashMap<NodeId, Node>,
    roots: Vec<NodeId>,
    /// Scratch usage: the finished children of the parent being compacted, in order.
    finished: Vec<NodeId>,
}

#[derive(Debug)]
pub struct Node {
    pub task: Task,
    parent: Option<NodeId>,
    pub children: Vec<NodeId>,
    /// Children that are not done: open, or ended with a task under them still open.
    open_children: usize,
    /// Finished children removed to save memory.
    pub dropped: usize,
    /// Children that have failures, the removed ones included.
    pub failed_children: usize,
    pub end: Option<End>,
    /// The last value of each metric, in order of first appearance.
    pub metrics: Vec<Reading>,
    pub events: usize,
    /// Each output name, in order of first appearance.
    pub outputs: Vec<Produced>,
}

/// The outputs of one name.
#[derive(Debug)]
pub struct Produced {
    pub name: String,
    pub last: Value,
    pub count: usize,
}

impl Tree {
    pub fn get(&self, task: NodeId) -> Option<&Node> {
        self.nodes.get(&task)
    }

    pub fn contains(&self, task: NodeId) -> bool {
        self.nodes.contains_key(&task)
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn roots(&self) -> &[NodeId] {
        &self.roots
    }

    /// Adds a task under `parent`, or as a root if `parent` isn't in the tree.
    pub fn start(&mut self, id: NodeId, parent: Option<NodeId>, task: Task) {
        let parent = parent.filter(|parent| self.nodes.contains_key(parent));
        match parent.and_then(|parent| self.nodes.get_mut(&parent)) {
            Some(parent) => parent.children.push(id),
            None => self.roots.push(id),
        }
        self.opened(parent);
        let node = Node {
            task,
            parent,
            children: Vec::new(),
            open_children: 0,
            dropped: 0,
            failed_children: 0,
            end: None,
            metrics: Vec::new(),
            events: 0,
            outputs: Vec::new(),
        };
        self.nodes.insert(id, node);
    }

    /// Moves a root under `parent`. Does nothing if `child` isn't a root, `parent` isn't in
    /// the tree, or `parent` is `child` or a task under it.
    pub fn adopt(&mut self, child: NodeId, parent: NodeId) {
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
        if self.has_failures(child) {
            self.failed(Some(parent));
        }
        match self.is_done(child) {
            true => self.compact(parent),
            false => self.opened(Some(parent)),
        }
    }

    /// Removes one task. Its children become roots, and are returned.
    pub fn detach(&mut self, task: NodeId) -> Vec<NodeId> {
        let Some(node) = self.nodes.remove(&task) else {
            return Vec::new();
        };
        match node.parent.and_then(|parent| self.nodes.get_mut(&parent)) {
            Some(parent) => parent.children.retain(|&child| child != task),
            None => self.roots.retain(|&root| root != task),
        }
        if node.has_failures() {
            self.unfailed(node.parent);
        }
        if !node.is_done() {
            self.closed(node.parent);
        }
        for child in &node.children {
            if let Some(child) = self.nodes.get_mut(child) {
                child.parent = None;
            }
        }
        self.roots.extend(&node.children);
        node.children
    }

    /// Ends a task that is still open, as one that never finished.
    pub fn abandon(&mut self, task: NodeId) {
        let Some(node) = self.nodes.get(&task).filter(|node| node.end.is_none()) else {
            return;
        };
        let took = node.task.elapsed();
        self.end(task, End::unfinished(took));
    }

    /// Returns the roots that, with everything under them, have ended.
    pub fn done_roots(&self) -> Vec<NodeId> {
        let roots = self.roots.iter().copied();
        roots.filter(|&root| self.is_done(root)).collect()
    }

    pub fn remote_mut(&mut self, task: NodeId) -> Option<&mut Remote> {
        match &mut self.nodes.get_mut(&task)?.task {
            Task::Remote(remote) => Some(remote),
            Task::Local(_) => None,
        }
    }

    /// Returns the root of the task if it and everything under it have now ended.
    ///
    /// A task can end before its children, so a root stays in the tree until the last task
    /// under it ends. A task ends once: a second end is ignored.
    pub fn end(&mut self, task: NodeId, end: End) -> Option<NodeId> {
        let node = self.nodes.get_mut(&task)?;
        if node.end.is_some() {
            return None;
        }
        let first_failure = end.outcome.is_failure() && !node.has_failures();
        node.end = Some(end);
        let (parent, done) = (node.parent, node.is_done());
        if first_failure {
            self.failed(parent);
        }
        if done {
            self.closed(parent);
        }
        let root = self.root_of(task);
        self.is_done(root).then_some(root)
    }

    /// Records the metric's value on the task. Returns the metric if the task isn't in the
    /// tree.
    pub fn metric(&mut self, task: Option<NodeId>, metric: Reading) -> Result<(), Reading> {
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
    pub fn event(&mut self, task: Option<NodeId>) {
        if let Some(node) = self.node_mut(task) {
            node.events += 1;
        }
    }

    /// Returns `false` if the output's task isn't in the tree.
    pub fn output(&mut self, task: Option<NodeId>, name: &str, value: &Value) -> bool {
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
    pub fn remove_root(&mut self, root: NodeId) {
        self.roots.retain(|&task| task != root);
        self.remove(root);
    }

    /// Removes the finished children of `parent` that are not among the first or last few,
    /// once nothing under them is still running. The first few with failures are kept too.
    fn compact(&mut self, parent: NodeId) {
        let Some(node) = self.nodes.get(&parent) else {
            return;
        };
        let mut finished = mem::take(&mut self.finished);
        finished.clear();
        finished.extend(
            node.children
                .iter()
                .copied()
                .filter(|&child| self.is_done(child)),
        );
        if finished.len() > 2 * KEPT_EACH_END {
            finished.truncate(finished.len() - KEPT_EACH_END);
            finished.drain(..KEPT_EACH_END);
            let mut kept = 0;
            finished.retain(|&child| {
                let keep = kept < KEPT_WITH_FAILURES && self.has_failures(child);
                kept += usize::from(keep);
                !keep
            });
            self.drop_children(parent, &finished);
        }
        self.finished = finished;
    }

    /// Removes `removed`, children of `parent`, and counts them as dropped.
    fn drop_children(&mut self, parent: NodeId, removed: &[NodeId]) {
        for &child in removed {
            self.remove(child);
        }
        if let Some(node) = self.nodes.get_mut(&parent) {
            node.children.retain(|child| !removed.contains(child));
            node.dropped += removed.len();
        }
    }

    /// Returns `true` if the task and every task under it have ended.
    pub fn is_done(&self, task: NodeId) -> bool {
        self.nodes.get(&task).is_some_and(Node::is_done)
    }

    /// Returns `true` if the task or a task under it failed or panicked.
    pub fn has_failures(&self, task: NodeId) -> bool {
        self.nodes.get(&task).is_some_and(Node::has_failures)
    }

    /// Counts a child of `parent` that now has failures. A parent that had none has some now,
    /// so its own parent counts it too.
    fn failed(&mut self, mut parent: Option<NodeId>) {
        while let Some(node) = parent.and_then(|parent| self.nodes.get_mut(&parent)) {
            let had_failures = node.has_failures();
            node.failed_children += 1;
            if had_failures {
                return;
            }
            parent = node.parent;
        }
    }

    /// Uncounts a child of `parent` that had failures and is gone. A parent that now has none
    /// is uncounted by its own parent in turn.
    fn unfailed(&mut self, mut parent: Option<NodeId>) {
        while let Some(node) = parent.and_then(|parent| self.nodes.get_mut(&parent)) {
            node.failed_children = node.failed_children.saturating_sub(1);
            if node.has_failures() {
                return;
            }
            parent = node.parent;
        }
    }

    /// Counts a child of `parent` that is not done. A parent that was done is not any more,
    /// so its own parent counts it too.
    fn opened(&mut self, mut parent: Option<NodeId>) {
        while let Some(node) = parent.and_then(|parent| self.nodes.get_mut(&parent)) {
            let was_done = node.is_done();
            node.open_children += 1;
            if !was_done {
                return;
            }
            parent = node.parent;
        }
    }

    /// Uncounts a child of `parent` that is done or gone. A parent that is now done is
    /// uncounted by its own parent in turn.
    fn closed(&mut self, mut parent: Option<NodeId>) {
        while let Some(id) = parent {
            let Some(node) = self.nodes.get_mut(&id) else {
                return;
            };
            node.open_children = node.open_children.saturating_sub(1);
            let next = node.is_done().then_some(node.parent);
            self.compact(id);
            parent = next.flatten();
        }
    }

    fn root_of(&self, mut task: NodeId) -> NodeId {
        while let Some(parent) = self.nodes.get(&task).and_then(|node| node.parent) {
            task = parent;
        }
        task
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

impl Node {
    /// Returns `true` if the task and every task under it have ended.
    fn is_done(&self) -> bool {
        self.end.is_some() && self.open_children == 0
    }

    /// Returns `true` if the task or a task under it failed or panicked.
    fn has_failures(&self) -> bool {
        let ended = self.end.as_ref();
        self.failed_children > 0 || ended.is_some_and(|end| end.outcome.is_failure())
    }
}

#[cfg(test)]
mod tests {
    use super::{KEPT_WITH_FAILURES, NodeId, Tree};
    use crate::end::{End, Ended};
    use crate::reading::Reading;
    use crate::testing::{failed, finished, node, remote};
    use std::time::Duration;
    use tracking_core::Value;

    fn tree_of(tasks: &[(u64, Option<u64>)]) -> Tree {
        let mut tree = Tree::default();
        for &(id, parent) in tasks {
            tree.start(node(id), parent.map(node), remote("task"));
        }
        tree
    }

    fn children(tree: &Tree, task: u64) -> Vec<NodeId> {
        tree.get(node(task)).unwrap().children.clone()
    }

    fn reading(name: &str, value: f64) -> Reading {
        Reading {
            name: name.to_owned(),
            value,
            unit: None,
            better: None,
        }
    }

    #[test]
    fn a_task_under_a_known_parent_is_its_child() {
        let tree = tree_of(&[(1, None), (2, Some(1))]);

        assert_eq!(children(&tree, 1), [node(2)]);
    }

    #[test]
    fn a_task_under_an_unknown_parent_is_a_root() {
        let tree = tree_of(&[(2, Some(1))]);

        assert_eq!(tree.roots(), [node(2)]);
    }

    #[test]
    fn adopt_moves_a_root_under_the_parent() {
        let mut tree = tree_of(&[(1, None), (2, None)]);

        tree.adopt(node(2), node(1));

        assert_eq!(
            (tree.roots().to_vec(), children(&tree, 1)),
            (vec![node(1)], vec![node(2)])
        );
    }

    #[test]
    fn adopt_ignores_a_parent_below_the_child() {
        let mut tree = tree_of(&[(1, None), (2, Some(1))]);

        tree.adopt(node(1), node(2));

        assert_eq!(tree.roots(), [node(1)]);
    }

    #[test]
    fn adopt_ignores_a_child_that_is_not_a_root() {
        let mut tree = tree_of(&[(1, None), (2, None), (3, Some(2))]);

        tree.adopt(node(3), node(1));

        assert_eq!(children(&tree, 1), []);
    }

    #[test]
    fn adopt_ignores_a_parent_that_is_not_in_the_tree() {
        let mut tree = tree_of(&[(1, None)]);

        tree.adopt(node(1), node(9));

        assert_eq!(tree.roots(), [node(1)]);
    }

    #[test]
    fn detach_returns_the_children_as_roots() {
        let mut tree = tree_of(&[(1, None), (2, Some(1)), (3, Some(1))]);

        let orphans = tree.detach(node(1));

        assert_eq!(
            (orphans, tree.roots().to_vec()),
            (vec![node(2), node(3)], vec![node(2), node(3)])
        );
    }

    #[test]
    fn detach_removes_the_task_from_its_parent() {
        let mut tree = tree_of(&[(1, None), (2, Some(1)), (3, Some(1))]);

        tree.detach(node(2));

        assert_eq!(children(&tree, 1), [node(3)]);
    }

    #[test]
    fn detach_of_a_task_that_is_not_in_the_tree_returns_nothing() {
        let mut tree = tree_of(&[(1, None)]);

        assert_eq!(tree.detach(node(9)), []);
    }

    #[test]
    fn end_returns_the_root_once_everything_under_it_ended() {
        let mut tree = tree_of(&[(1, None), (2, Some(1))]);
        tree.end(node(2), finished());

        assert_eq!(tree.end(node(1), finished()), Some(node(1)));
    }

    #[test]
    fn end_of_a_root_waits_for_its_open_children() {
        let mut tree = tree_of(&[(1, None), (2, Some(1))]);

        assert_eq!(tree.end(node(1), finished()), None);
    }

    #[test]
    fn end_of_a_child_leaves_the_open_root() {
        let mut tree = tree_of(&[(1, None), (2, Some(1))]);

        assert_eq!(tree.end(node(2), finished()), None);
    }

    #[test]
    fn end_of_a_task_that_is_not_in_the_tree_returns_nothing() {
        let mut tree = tree_of(&[(1, None)]);

        assert_eq!(tree.end(node(9), finished()), None);
    }

    #[test]
    fn a_second_end_of_a_task_is_ignored() {
        let mut tree = tree_of(&[(1, None)]);
        tree.end(node(1), finished());

        let ended = tree.end(node(1), End::unfinished(Duration::ZERO));

        let outcome = tree.get(node(1)).and_then(|node| node.end.as_ref());
        assert_eq!(
            (ended, outcome.map(|end| &end.outcome)),
            (None, Some(&Ended::Succeeded))
        );
    }

    #[test]
    fn a_child_started_under_an_ended_task_keeps_it_open() {
        let mut tree = tree_of(&[(1, None)]);
        tree.end(node(1), finished());

        tree.start(node(2), Some(node(1)), remote("late"));

        assert!(!tree.is_done(node(1)));
    }

    #[test]
    fn a_child_started_under_an_ended_task_keeps_its_ancestors_open() {
        let mut tree = tree_of(&[(1, None), (2, Some(1))]);
        tree.end(node(2), finished());

        tree.start(node(3), Some(node(2)), remote("late"));

        assert_eq!(tree.end(node(1), finished()), None);
    }

    #[test]
    fn adopting_an_open_root_keeps_the_parent_open() {
        let mut tree = tree_of(&[(1, None), (2, None)]);
        tree.end(node(1), finished());

        tree.adopt(node(2), node(1));

        assert!(!tree.is_done(node(1)));
    }

    #[test]
    fn adopting_a_done_root_leaves_the_parent_done() {
        let mut tree = tree_of(&[(1, None), (2, None)]);
        tree.end(node(1), finished());
        tree.end(node(2), finished());

        tree.adopt(node(2), node(1));

        assert!(tree.is_done(node(1)));
    }

    #[test]
    fn adopting_done_roots_counts_the_finished_children_beyond_the_first_and_last_few() {
        let mut tree = tree_of(&[(1, None)]);
        for child in 2..12 {
            tree.start(node(child), None, remote("child"));
            tree.end(node(child), finished());
        }

        for child in 2..12 {
            tree.adopt(node(child), node(1));
        }

        let root = tree.get(node(1)).unwrap();
        assert_eq!((root.children.len(), root.dropped), (6, 4));
    }

    #[test]
    fn detaching_the_last_open_child_lets_the_parent_be_done() {
        let mut tree = tree_of(&[(1, None), (2, Some(1))]);
        tree.end(node(1), finished());

        tree.detach(node(2));

        assert!(tree.is_done(node(1)));
    }

    #[test]
    fn the_root_is_done_once_a_child_detached_while_open_ends() {
        let mut tree = tree_of(&[(1, None), (2, Some(1)), (3, Some(2))]);
        tree.end(node(1), finished());
        tree.end(node(2), finished());
        tree.detach(node(2));

        let ended = tree.end(node(3), finished());

        assert_eq!((ended, tree.is_done(node(1))), (Some(node(3)), true));
    }

    #[test]
    fn a_task_whose_children_are_still_open_is_not_done() {
        let mut tree = tree_of(&[(1, None), (2, Some(1)), (3, Some(2))]);
        tree.end(node(1), finished());

        tree.end(node(2), finished());

        assert!(!tree.is_done(node(1)));
    }

    #[test]
    fn finished_children_beyond_the_first_and_last_few_are_only_counted() {
        let mut tree = tree_of(&[(1, None)]);
        for child in 2..12 {
            tree.start(node(child), Some(node(1)), remote("child"));
            tree.end(node(child), finished());
        }

        let root = tree.get(node(1)).unwrap();

        assert_eq!((root.children.len(), root.dropped), (6, 4));
    }

    #[test]
    fn a_finished_child_that_failed_is_kept() {
        let mut tree = tree_of(&[(1, None)]);
        for child in 2..22 {
            let end = if child == 11 { failed() } else { finished() };
            tree.start(node(child), Some(node(1)), remote("child"));
            tree.end(node(child), end);
        }

        assert!(tree.contains(node(11)));
    }

    #[test]
    fn finished_children_that_failed_beyond_the_first_few_are_only_counted() {
        let mut tree = tree_of(&[(1, None)]);
        for child in 2..102 {
            tree.start(node(child), Some(node(1)), remote("child"));
            tree.end(node(child), failed());
        }

        let root = tree.get(node(1)).unwrap();

        assert_eq!(
            (root.children.len(), root.failed_children),
            (6 + KEPT_WITH_FAILURES, 100)
        );
    }

    #[test]
    fn a_task_has_the_failures_of_the_tasks_under_it() {
        let mut tree = tree_of(&[(1, None), (2, Some(1)), (3, Some(2))]);

        tree.end(node(3), failed());

        assert!(tree.has_failures(node(1)));
    }

    #[test]
    fn a_task_is_counted_once_however_many_failures_it_has() {
        let mut tree = tree_of(&[(1, None), (2, Some(1)), (3, Some(2)), (4, Some(2))]);
        tree.end(node(3), failed());
        tree.end(node(4), failed());

        tree.end(node(2), failed());

        assert_eq!(tree.get(node(1)).unwrap().failed_children, 1);
    }

    #[test]
    fn a_task_has_the_failures_of_a_root_it_adopts() {
        let mut tree = tree_of(&[(1, None), (2, None)]);
        tree.end(node(2), failed());

        tree.adopt(node(2), node(1));

        assert!(tree.has_failures(node(1)));
    }

    #[test]
    fn detaching_the_only_child_that_failed_leaves_no_failures() {
        let mut tree = tree_of(&[(1, None), (2, Some(1)), (3, Some(2))]);
        tree.end(node(3), failed());

        tree.detach(node(3));

        assert!(!tree.has_failures(node(1)));
    }

    #[test]
    fn metric_keeps_the_last_value_of_each_name() {
        let mut tree = tree_of(&[(1, None)]);
        let _ = tree.metric(Some(node(1)), reading("loss", 1.0));

        let _ = tree.metric(Some(node(1)), reading("loss", 2.0));

        assert_eq!(tree.get(node(1)).unwrap().metrics, [reading("loss", 2.0)]);
    }

    #[test]
    fn metric_of_a_task_that_is_not_in_the_tree_is_returned() {
        let mut tree = tree_of(&[(1, None)]);

        let result = tree.metric(Some(node(9)), reading("loss", 1.0));

        assert_eq!(result, Err(reading("loss", 1.0)));
    }

    #[test]
    fn output_counts_the_outputs_of_a_name() {
        let mut tree = tree_of(&[(1, None)]);
        for _ in 0..3 {
            tree.output(Some(node(1)), "shard", &Value::String("a".into()));
        }

        let outputs = &tree.get(node(1)).unwrap().outputs;

        assert_eq!(
            outputs
                .iter()
                .map(|output| output.count)
                .collect::<Vec<_>>(),
            [3]
        );
    }

    #[test]
    fn output_of_a_task_that_is_not_in_the_tree_is_not_attached() {
        let mut tree = tree_of(&[(1, None)]);

        assert!(!tree.output(None, "shard", &Value::String("a".into())));
    }

    #[test]
    fn event_counts_the_events_of_a_task() {
        let mut tree = tree_of(&[(1, None)]);

        tree.event(Some(node(1)));
        tree.event(Some(node(1)));

        assert_eq!(tree.get(node(1)).unwrap().events, 2);
    }

    #[test]
    fn done_roots_are_the_roots_that_ended_with_everything_under_them() {
        let mut tree = tree_of(&[(1, None), (2, Some(1)), (3, None), (4, Some(3))]);
        tree.end(node(1), finished());
        tree.end(node(2), finished());
        tree.end(node(3), finished());

        assert_eq!(tree.done_roots(), [node(1)]);
    }

    #[test]
    fn abandon_ends_an_open_task_as_unfinished() {
        let mut tree = tree_of(&[(1, None)]);

        tree.abandon(node(1));

        let end = tree.get(node(1)).unwrap().end.as_ref();
        assert_eq!(end.map(|end| &end.outcome), Some(&Ended::Unfinished));
    }

    #[test]
    fn abandon_leaves_a_task_that_ended() {
        let mut tree = tree_of(&[(1, None)]);
        tree.end(node(1), finished());

        tree.abandon(node(1));

        let end = tree.get(node(1)).unwrap().end.as_ref();
        assert_eq!(end.map(|end| &end.outcome), Some(&Ended::Succeeded));
    }

    #[test]
    fn remove_root_removes_everything_under_it() {
        let mut tree = tree_of(&[(1, None), (2, Some(1)), (3, Some(2))]);

        tree.remove_root(node(1));

        assert_eq!(tree.len(), 0);
    }
}
