use crate::end::End;
use crate::reading::Reading;
use crate::render;
use crate::task::{Remote, Task};
use crate::tree::{NodeId, Notice, Tree};
use std::collections::{HashMap, HashSet};
use std::mem;
use tracking_jsonl::format::{Line, VERSION};

/// A table of the sources of report lines, and the tasks they started, linked by the global
/// ids the lines use.
#[derive(Debug, Default)]
pub struct Sources {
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
    pub fn apply(&mut self, tree: &mut Tree, source: &str, line: Line) -> Option<Notice> {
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
    pub fn restart(&mut self, tree: &mut Tree, source: &str) {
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

#[cfg(test)]
mod tests {
    use super::Sources;
    use crate::reading::Reading;
    use crate::testing::{self, line};
    use crate::tree::{NodeId, Notice, Tree};
    use tracking_jsonl::format::Line;

    #[derive(Default)]
    struct Rig {
        sources: Sources,
        tree: Tree,
    }

    impl Rig {
        fn push(&mut self, source: &str, line: Line) -> Option<Notice> {
            self.sources.apply(&mut self.tree, source, line)
        }

        fn start(&mut self, source: &str, task: &str, parent: Option<&str>) {
            self.push(source, testing::start(task, parent, task));
        }

        fn restart(&mut self, source: &str) {
            self.sources.restart(&mut self.tree, source);
        }

        fn id(&self, task: &str) -> NodeId {
            self.sources.node(&self.tree, task).unwrap()
        }

        fn name(&self, node: NodeId) -> &str {
            self.tree.get(node).unwrap().task.name()
        }

        fn roots(&self) -> Vec<&str> {
            let roots = self.tree.roots().iter();
            roots.map(|&root| self.name(root)).collect()
        }

        fn children(&self, task: &str) -> Vec<&str> {
            let children = &self.tree.get(self.id(task)).unwrap().children;
            children.iter().map(|&child| self.name(child)).collect()
        }
    }

    #[test]
    fn the_first_task_of_a_process_goes_under_the_parent_of_the_process() {
        let mut rig = Rig::default();
        rig.start("job", "a.1", None);
        rig.push("job", testing::process("b", Some("a.1")));

        rig.start("job", "b.1", None);

        assert_eq!(rig.children("a.1"), ["b.1"]);
    }

    #[test]
    fn a_task_whose_parent_has_not_started_is_a_root() {
        let mut rig = Rig::default();

        rig.start("job", "b.1", Some("a.1"));

        assert_eq!(rig.roots(), ["b.1"]);
    }

    #[test]
    fn a_parent_that_starts_later_adopts_the_waiting_task() {
        let mut rig = Rig::default();
        rig.start("child", "b.1", Some("a.1"));

        rig.start("host", "a.1", None);

        assert_eq!(
            (rig.roots(), rig.children("a.1")),
            (vec!["a.1"], vec!["b.1"])
        );
    }

    #[test]
    fn a_task_that_names_itself_as_its_parent_is_a_root() {
        let mut rig = Rig::default();

        rig.start("job", "a.1", Some("a.1"));

        assert_eq!(rig.roots(), ["a.1"]);
    }

    #[test]
    fn tasks_that_name_each_other_as_parents_do_not_loop() {
        let mut rig = Rig::default();
        rig.start("job", "a.1", Some("a.2"));

        rig.start("job", "a.2", Some("a.1"));

        assert_eq!(
            (rig.roots(), rig.children("a.1")),
            (vec!["a.1"], vec!["a.2"])
        );
    }

    #[test]
    fn a_task_that_starts_twice_is_kept_once() {
        let mut rig = Rig::default();
        rig.start("job", "a.1", None);

        rig.start("job", "a.1", None);

        assert_eq!(rig.tree.len(), 1);
    }

    #[test]
    fn lines_of_a_process_with_a_newer_format_are_ignored() {
        let mut rig = Rig::default();
        let newer = r#"{"type":"process","version":99,"origin":"z","pid":1,"time":0}"#;
        rig.push("job", line(newer));

        rig.start("job", "z.1", None);

        assert_eq!(rig.tree.len(), 0);
    }

    #[test]
    fn an_update_sets_the_progress_of_the_task() {
        let mut rig = Rig::default();
        rig.start("job", "a.1", None);

        rig.push("job", testing::update("a.1", 3, 12));

        let progress = rig.tree.get(rig.id("a.1")).unwrap().task.progress();
        assert_eq!((progress.done, progress.total), (3, Some(12)));
    }

    #[test]
    fn the_end_of_a_root_is_noticed() {
        let mut rig = Rig::default();
        rig.start("job", "a.1", None);

        let notice = rig.push("job", testing::end("a.1"));

        assert_eq!(notice, Some(Notice::Ended(rig.id("a.1"))));
    }

    #[test]
    fn the_end_of_a_child_is_not_noticed() {
        let mut rig = Rig::default();
        rig.start("job", "a.1", None);
        rig.start("job", "a.2", Some("a.1"));

        assert_eq!(rig.push("job", testing::end("a.2")), None);
    }

    #[test]
    fn the_end_of_an_unknown_task_is_not_noticed() {
        let mut rig = Rig::default();

        assert_eq!(rig.push("job", testing::end("a.1")), None);
    }

    #[test]
    fn a_metric_is_kept_by_its_task() {
        let mut rig = Rig::default();
        rig.start("job", "a.1", None);

        rig.push("job", testing::metric(Some("a.1"), "rows", 12.0));

        let metrics = &rig.tree.get(rig.id("a.1")).unwrap().metrics;
        let rows = Reading {
            name: "rows".to_owned(),
            value: 12.0,
            unit: None,
            better: None,
        };
        assert_eq!(metrics, &[rows]);
    }

    #[test]
    fn a_metric_outside_every_task_is_a_line_to_print() {
        let mut rig = Rig::default();

        let notice = rig.push("job", testing::metric(None, "rows", 12.0));

        assert_eq!(notice, Some(Notice::Loose("= rows=12".to_owned())));
    }

    #[test]
    fn a_metric_of_an_unknown_task_is_not_noticed() {
        let mut rig = Rig::default();

        assert_eq!(
            rig.push("job", testing::metric(Some("a.1"), "rows", 12.0)),
            None
        );
    }

    #[test]
    fn an_output_is_kept_by_its_task() {
        let mut rig = Rig::default();
        rig.start("job", "a.1", None);

        rig.push("job", testing::output(Some("a.1"), "table", "users"));

        let outputs = &rig.tree.get(rig.id("a.1")).unwrap().outputs;
        assert_eq!(outputs.len(), 1);
    }

    #[test]
    fn an_output_outside_every_task_is_a_line_to_print() {
        let mut rig = Rig::default();

        let notice = rig.push("job", testing::output(None, "table", "users"));

        assert_eq!(notice, Some(Notice::Loose("→ table=users".to_owned())));
    }

    #[test]
    fn an_event_is_counted_by_its_task() {
        let mut rig = Rig::default();
        rig.start("job", "a.1", None);

        rig.push("job", testing::event("a.1"));

        assert_eq!(rig.tree.get(rig.id("a.1")).unwrap().events, 1);
    }

    #[test]
    fn a_line_of_a_type_that_is_not_known_changes_nothing() {
        let mut rig = Rig::default();

        let notice = rig.push("job", line(r#"{"type":"from_the_future"}"#));

        assert_eq!((notice, rig.tree.len()), (None, 0));
    }

    #[test]
    fn restart_removes_the_tasks_of_the_source() {
        let mut rig = Rig::default();
        rig.start("one", "a.1", None);
        rig.start("two", "b.1", None);

        rig.restart("one");

        assert_eq!(rig.roots(), ["b.1"]);
    }

    #[test]
    fn restart_leaves_the_tasks_under_the_removed_ones_as_roots() {
        let mut rig = Rig::default();
        rig.start("host", "a.1", None);
        rig.start("child", "b.1", Some("a.1"));

        rig.restart("host");

        assert_eq!(rig.roots(), ["b.1"]);
    }

    #[test]
    fn tasks_that_lost_their_parent_go_under_it_when_it_starts_again() {
        let mut rig = Rig::default();
        rig.start("host", "a.1", None);
        rig.start("child", "b.1", Some("a.1"));
        rig.restart("host");

        rig.start("host", "a.1", None);

        assert_eq!(
            (rig.roots(), rig.children("a.1")),
            (vec!["a.1"], vec!["b.1"])
        );
    }

    #[test]
    fn restart_of_a_source_that_was_never_pushed_changes_nothing() {
        let mut rig = Rig::default();
        rig.start("job", "a.1", None);

        rig.restart("other");

        assert_eq!(rig.tree.len(), 1);
    }

    #[test]
    fn ids_of_removed_tasks_are_forgotten_once_they_are_most_of_the_table() {
        let mut rig = Rig::default();
        rig.start("job", "a.1", None);
        for index in 0..3000 {
            let task = format!("a.{}", index + 2);
            rig.start("job", &task, Some("a.1"));
            rig.push("job", testing::end(&task));
        }

        assert!(rig.sources.ids.len() < 1100, "{}", rig.sources.ids.len());
    }
}
