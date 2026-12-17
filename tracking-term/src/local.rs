use crate::render;
use crate::tree::{End, NodeId, Notice, Reading, Task, Tree};
use tracking_core::record::Record;

/// Applies a record of this process to the tree.
pub(crate) fn apply(tree: &mut Tree, record: &Record) -> Option<Notice> {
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
