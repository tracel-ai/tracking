use crate::end::End;
use crate::reading::Reading;
use crate::render;
use crate::task::Task;
use crate::tree::{NodeId, Notice, Tree};
use tracking_core::record::Record;

/// Applies a record of this process to the tree.
pub fn apply(tree: &mut Tree, record: &Record) -> Option<Notice> {
    match record {
        Record::TaskStart(view) => {
            let parent = view.parent().map(NodeId::from);
            tree.start(NodeId::from(view.id()), parent, Task::Local(view.clone()));
            None
        }
        Record::TaskEnd(end) => {
            let ended = tree.end(NodeId::from(end.task()), End::from(end));
            ended.map(Notice::Ended)
        }
        Record::Metric(metric) => {
            let task = metric.task().map(NodeId::from);
            let loose = tree.metric(task, Reading::from(metric)).err();
            loose.map(|reading| Notice::Loose(render::loose_metric(&reading)))
        }
        Record::Output(output) => {
            let task = output.task().map(NodeId::from);
            let attached = tree.output(task, output.name(), output.value());
            let line = || render::loose_output(output.name(), output.value());
            (!attached).then(|| Notice::Loose(line()))
        }
        Record::Event(event) => {
            tree.event(event.task().map(NodeId::from));
            None
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::apply;
    use crate::tree::{NodeId, Notice, Tree};
    use tracking::subscriber::Capture;

    /// Applies the records `work` produces, returning the tree and what each record noticed.
    fn applied(work: impl FnOnce()) -> (Tree, Vec<Option<Notice>>) {
        let capture = Capture::new();
        tracking::with_subscriber(capture.clone(), work);
        let mut tree = Tree::default();
        let notices = capture
            .records()
            .iter()
            .map(|record| apply(&mut tree, record))
            .collect();
        (tree, notices)
    }

    #[test]
    fn a_task_under_a_running_task_is_its_child() {
        let (tree, _) = applied(|| {
            let parent = tracking::task("parent").start();
            tracking::task("child").child_of(&parent).start();
        });

        assert_eq!(tree.roots().len(), 1);
    }

    #[test]
    fn the_end_of_a_root_is_noticed() {
        let mut root = None;

        let (_, notices) = applied(|| {
            let task = tracking::task("job").start();
            root = task.id().map(NodeId::from);
        });

        assert_eq!(notices.last(), Some(&Some(Notice::Ended(root.unwrap()))));
    }

    #[test]
    fn a_metric_outside_every_task_is_a_line_to_print() {
        let (_, notices) = applied(|| tracking::metric("speed").record(3.0));

        assert_eq!(notices, [Some(Notice::Loose("= speed=3".to_owned()))]);
    }

    #[test]
    fn a_metric_of_a_task_is_not_printed() {
        let (_, notices) = applied(|| {
            let _task = tracking::task("job").entered();
            tracking::metric("speed").record(3.0);
        });

        assert_eq!(notices[1], None);
    }

    #[test]
    fn an_output_outside_every_task_is_a_line_to_print() {
        let (_, notices) = applied(|| tracking::output("log", "one").record());

        assert_eq!(notices, [Some(Notice::Loose("→ log=one".to_owned()))]);
    }

    #[test]
    fn an_event_of_a_task_is_not_printed() {
        let (_, notices) = applied(|| {
            let _task = tracking::task("job").entered();
            tracking::event("retry").record();
        });

        assert_eq!(notices[1], None);
    }
}
