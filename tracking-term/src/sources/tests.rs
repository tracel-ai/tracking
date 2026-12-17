use super::Sources;
use crate::end::Ended;
use crate::reading::Reading;
use crate::testing;
use crate::tree::{NodeId, Notice, Tree};

#[derive(Default)]
struct Rig {
    sources: Sources,
    tree: Tree,
}

impl Rig {
    fn push(&mut self, source: &str, text: &str) -> Option<Notice> {
        self.sources.apply(&mut self.tree, source, text)
    }

    fn start(&mut self, source: &str, task: &str, parent: Option<&str>) {
        self.push(source, &testing::start(task, parent, task));
    }

    fn restart(&mut self, source: &str) -> Vec<Notice> {
        self.sources.restart(&mut self.tree, source)
    }

    fn close(&mut self, source: &str) -> Vec<Notice> {
        self.sources.close(&mut self.tree, source)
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

    fn outcome(&self, task: &str) -> Option<&Ended> {
        let end = self.tree.get(self.id(task)).unwrap().end.as_ref();
        end.map(|end| &end.outcome)
    }
}

#[test]
fn the_first_task_of_a_process_goes_under_the_parent_of_the_process() {
    let mut rig = Rig::default();
    rig.start("job", "a.1", None);
    rig.push("job", &testing::process("b", Some("a.1")));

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
fn a_parent_that_starts_later_is_the_only_root() {
    let mut rig = Rig::default();
    rig.start("child", "b.1", Some("a.1"));

    rig.start("host", "a.1", None);

    assert_eq!(rig.roots(), ["a.1"]);
}

#[test]
fn a_parent_that_starts_later_adopts_the_waiting_task() {
    let mut rig = Rig::default();
    rig.start("child", "b.1", Some("a.1"));

    rig.start("host", "a.1", None);

    assert_eq!(rig.children("a.1"), ["b.1"]);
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

    assert_eq!(rig.roots(), ["a.1"]);
}

#[test]
fn a_task_that_starts_twice_keeps_its_first_start() {
    let mut rig = Rig::default();
    rig.push("job", &testing::start("a.1", None, "first"));

    rig.push("job", &testing::start("a.1", None, "second"));

    assert_eq!(rig.roots(), ["first"]);
}

#[test]
fn a_task_that_started_too_far_from_the_epoch_to_be_held_is_added() {
    let mut rig = Rig::default();
    let far = r#"{"type":"task_start","task":"a.1","name":"far","time":1e19}"#;

    rig.push("job", far);

    assert_eq!(rig.roots(), ["far"]);
}

#[test]
fn tasks_of_a_process_with_a_newer_format_are_not_added() {
    let mut rig = Rig::default();
    rig.push(
        "job",
        r#"{"type":"process","version":2,"origin":"z","pid":1,"time":0}"#,
    );

    rig.start("job", "z.1", None);

    assert_eq!(rig.roots(), Vec::<&str>::new());
}

#[test]
fn tasks_of_a_process_whose_newer_line_cannot_be_read_are_not_added() {
    let mut rig = Rig::default();
    rig.push("job", r#"{"type":"process","version":2,"origin":"z"}"#);

    rig.start("job", "z.1", None);

    assert_eq!(rig.roots(), Vec::<&str>::new());
}

#[test]
fn an_update_sets_the_progress_of_the_task() {
    let mut rig = Rig::default();
    rig.start("job", "a.1", None);

    rig.push("job", &testing::update("a.1", 3, 12));

    let progress = rig.tree.get(rig.id("a.1")).unwrap().task.progress();
    assert_eq!((progress.done, progress.total), (3, Some(12)));
}

#[test]
fn the_end_of_a_root_is_noticed() {
    let mut rig = Rig::default();
    rig.start("job", "a.1", None);

    let notice = rig.push("job", &testing::end("a.1"));

    assert_eq!(notice, Some(Notice::Ended(rig.id("a.1"))));
}

#[test]
fn the_end_of_a_child_is_not_noticed() {
    let mut rig = Rig::default();
    rig.start("job", "a.1", None);
    rig.start("job", "a.2", Some("a.1"));

    assert_eq!(rig.push("job", &testing::end("a.2")), None);
}

#[test]
fn the_end_of_an_unknown_task_is_not_noticed() {
    let mut rig = Rig::default();

    assert_eq!(rig.push("job", &testing::end("a.1")), None);
}

#[test]
fn a_metric_is_kept_by_its_task() {
    let mut rig = Rig::default();
    rig.start("job", "a.1", None);

    rig.push("job", &testing::metric(Some("a.1"), "rows", 12.0));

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

    let notice = rig.push("job", &testing::metric(None, "rows", 12.0));

    assert_eq!(notice, Some(Notice::Loose("= rows=12".to_owned())));
}

#[test]
fn a_metric_of_a_task_that_is_not_in_the_tree_is_a_line_to_print() {
    let mut rig = Rig::default();

    let notice = rig.push("job", &testing::metric(Some("a.1"), "rows", 12.0));

    assert_eq!(notice, Some(Notice::Loose("= rows=12".to_owned())));
}

#[test]
fn an_output_is_kept_by_its_task() {
    let mut rig = Rig::default();
    rig.start("job", "a.1", None);

    rig.push("job", &testing::output(Some("a.1"), "table", "users"));

    let outputs = &rig.tree.get(rig.id("a.1")).unwrap().outputs;
    assert_eq!(outputs.len(), 1);
}

#[test]
fn an_output_outside_every_task_is_a_line_to_print() {
    let mut rig = Rig::default();

    let notice = rig.push("job", &testing::output(None, "table", "users"));

    assert_eq!(notice, Some(Notice::Loose("→ table=users".to_owned())));
}

#[test]
fn an_output_of_a_task_that_is_not_in_the_tree_is_a_line_to_print() {
    let mut rig = Rig::default();

    let notice = rig.push("job", &testing::output(Some("a.1"), "table", "users"));

    assert_eq!(notice, Some(Notice::Loose("→ table=users".to_owned())));
}

#[test]
fn an_event_is_counted_by_its_task() {
    let mut rig = Rig::default();
    rig.start("job", "a.1", None);

    rig.push("job", &testing::event("a.1"));

    assert_eq!(rig.tree.get(rig.id("a.1")).unwrap().events, 1);
}

#[test]
fn a_line_of_a_type_that_is_not_known_is_not_noticed() {
    let mut rig = Rig::default();

    assert_eq!(rig.push("job", r#"{"type":"from_the_future"}"#), None);
}

#[test]
fn a_line_that_cannot_be_read_is_not_noticed() {
    let mut rig = Rig::default();

    assert_eq!(rig.push("job", "not json"), None);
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
fn tasks_that_lost_their_parent_are_roots_until_it_starts_again() {
    let mut rig = Rig::default();
    rig.start("host", "a.1", None);
    rig.start("child", "b.1", Some("a.1"));
    rig.restart("host");

    rig.start("host", "a.1", None);

    assert_eq!(rig.roots(), ["a.1"]);
}

#[test]
fn tasks_that_lost_their_parent_go_under_it_when_it_starts_again() {
    let mut rig = Rig::default();
    rig.start("host", "a.1", None);
    rig.start("child", "b.1", Some("a.1"));
    rig.restart("host");

    rig.start("host", "a.1", None);

    assert_eq!(rig.children("a.1"), ["b.1"]);
}

#[test]
fn restart_of_a_source_that_was_never_pushed_changes_nothing() {
    let mut rig = Rig::default();
    rig.start("job", "a.1", None);

    rig.restart("other");

    assert_eq!(rig.roots(), ["a.1"]);
}

#[test]
fn restart_returns_a_root_that_was_waiting_for_the_removed_children() {
    let mut rig = Rig::default();
    rig.start("host", "a.1", None);
    rig.start("child", "b.1", Some("a.1"));
    rig.push("host", &testing::end("a.1"));
    let root = rig.id("a.1");

    let notices = rig.restart("child");

    assert_eq!(notices, [Notice::Ended(root)]);
}

#[test]
fn restart_returns_a_child_that_ended_under_the_removed_parent() {
    let mut rig = Rig::default();
    rig.start("host", "a.1", None);
    rig.start("child", "b.1", Some("a.1"));
    rig.push("child", &testing::end("b.1"));
    let child = rig.id("b.1");

    let notices = rig.restart("host");

    assert_eq!(notices, [Notice::Ended(child)]);
}

#[test]
fn restart_returns_no_root_that_still_has_an_open_task() {
    let mut rig = Rig::default();
    rig.start("host", "a.1", None);
    rig.start("child", "b.1", Some("a.1"));

    assert_eq!(rig.restart("child"), []);
}

#[test]
fn close_ends_the_open_tasks_of_the_source_as_unfinished() {
    let mut rig = Rig::default();
    rig.start("job", "a.1", None);

    rig.close("job");

    assert_eq!(rig.outcome("a.1"), Some(&Ended::Unfinished));
}

#[test]
fn close_leaves_the_tasks_that_ended() {
    let mut rig = Rig::default();
    rig.start("job", "a.1", None);
    rig.push("job", &testing::end("a.1"));
    rig.start("job", "a.2", Some("a.1"));
    rig.start("job", "a.3", None);

    rig.close("job");

    assert_eq!(rig.outcome("a.1"), Some(&Ended::Succeeded));
}

#[test]
fn close_returns_the_roots_that_are_done() {
    let mut rig = Rig::default();
    rig.start("job", "a.1", None);
    rig.start("job", "a.2", Some("a.1"));
    let root = rig.id("a.1");

    let notices = rig.close("job");

    assert_eq!(notices, [Notice::Ended(root)]);
}

#[test]
fn close_returns_no_root_with_an_open_task_of_another_source() {
    let mut rig = Rig::default();
    rig.start("host", "a.1", None);
    rig.start("child", "b.1", Some("a.1"));

    assert_eq!(rig.close("child"), []);
}

#[test]
fn close_of_a_source_that_was_never_pushed_returns_nothing() {
    let mut rig = Rig::default();
    rig.start("job", "a.1", None);

    assert_eq!(rig.close("other"), []);
}

#[test]
fn close_all_ends_the_open_tasks_of_every_source() {
    let mut rig = Rig::default();
    rig.start("one", "a.1", None);
    rig.start("two", "b.1", None);

    let notices = rig.sources.close_all(&mut rig.tree);

    assert_eq!(notices.len(), 2);
}

#[test]
fn a_task_that_starts_after_old_ids_were_forgotten_still_goes_under_its_parent() {
    let mut rig = Rig::default();
    rig.start("job", "a.1", None);
    for index in 0..3000 {
        let task = format!("a.{}", index + 2);
        rig.start("job", &task, Some("a.1"));
        rig.push("job", &testing::end(&task));
    }

    rig.start("job", "late", Some("a.1"));

    assert_eq!(rig.children("a.1").last(), Some(&"late"));
}
