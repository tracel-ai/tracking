use std::collections::HashMap;
use std::time::Duration;
use tracking_core::TaskId;
use tracking_core::event::{Artifact, Metric, Outcome, Point, TaskEnd, TaskKind, TaskView};

/// Tasks that haven't been printed yet.
#[derive(Debug, Default)]
pub(crate) struct Tree {
    nodes: HashMap<TaskId, Node>,
    roots: Vec<TaskId>,
    /// Number of open measured regions.
    measuring: usize,
}

#[derive(Debug)]
pub(crate) struct Node {
    pub(crate) view: TaskView,
    pub(crate) children: Vec<TaskId>,
    pub(crate) end: Option<End>,
    pub(crate) metrics: Vec<Metric>,
    pub(crate) series: Vec<Series>,
    pub(crate) artifacts: usize,
}

#[derive(Debug)]
pub(crate) struct End {
    pub(crate) outcome: Outcome,
    pub(crate) took: Duration,
}

/// The last point of a series.
#[derive(Debug)]
pub(crate) struct Series {
    pub(crate) name: String,
    pub(crate) step: Option<u64>,
    pub(crate) value: f64,
}

impl Tree {
    pub(crate) fn get(&self, task: TaskId) -> Option<&Node> {
        self.nodes.get(&task)
    }

    pub(crate) fn roots(&self) -> &[TaskId] {
        &self.roots
    }

    pub(crate) fn is_measuring(&self) -> bool {
        self.measuring > 0
    }

    pub(crate) fn start(&mut self, view: &TaskView) {
        if view.kind() == TaskKind::Measure {
            self.measuring += 1;
        }
        let parent = view.parent().and_then(|parent| self.nodes.get_mut(&parent));
        match parent {
            Some(parent) => parent.children.push(view.id()),
            None => self.roots.push(view.id()),
        }
        let node = Node {
            view: view.clone(),
            children: Vec::new(),
            end: None,
            metrics: Vec::new(),
            series: Vec::new(),
            artifacts: 0,
        };
        self.nodes.insert(view.id(), node);
    }

    /// Returns `true` if the task is a root.
    pub(crate) fn end(&mut self, end: &TaskEnd) -> bool {
        let Some(node) = self.nodes.get_mut(&end.task) else {
            return false;
        };
        if node.view.kind() == TaskKind::Measure {
            self.measuring -= 1;
        }
        let took = end
            .time
            .duration_since(node.view.started_at())
            .unwrap_or_default();
        node.end = Some(End {
            outcome: end.outcome.clone(),
            took,
        });
        self.roots.contains(&end.task)
    }

    /// Returns `false` if the metric's task isn't in the tree.
    pub(crate) fn metric(&mut self, metric: &Metric) -> bool {
        match self.node_mut(metric.task) {
            Some(node) => {
                node.metrics.push(metric.clone());
                true
            }
            None => false,
        }
    }

    pub(crate) fn point(&mut self, point: &Point) {
        let Some(node) = self.node_mut(point.task) else {
            return;
        };
        let series = node
            .series
            .iter_mut()
            .find(|series| series.name == point.series);
        match series {
            Some(series) => {
                series.step = point.step;
                series.value = point.value;
            }
            None => node.series.push(Series {
                name: point.series.to_string(),
                step: point.step,
                value: point.value,
            }),
        }
    }

    pub(crate) fn artifact(&mut self, artifact: &Artifact) {
        if let Some(node) = self.node_mut(artifact.task) {
            node.artifacts += 1;
        }
    }

    /// Removes a root and all its descendants.
    pub(crate) fn remove_root(&mut self, root: TaskId) {
        self.roots.retain(|&task| task != root);
        let mut stack = vec![root];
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
