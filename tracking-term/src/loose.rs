use crate::reading::Reading;
use crate::render;
use crate::tree::{NodeId, Notice, Tree};
use tracking_core::Value;

/// Records a metric on its task. A metric of no task, or of a task that isn't in the tree, is
/// a line to print.
pub fn metric(tree: &mut Tree, task: Option<NodeId>, metric: Reading) -> Option<Notice> {
    let loose = tree.metric(task, metric).err();
    loose.map(|metric| Notice::Loose(render::loose_metric(&metric)))
}

/// Records an output on its task. An output of no task, or of a task that isn't in the tree,
/// is a line to print.
pub fn output(tree: &mut Tree, task: Option<NodeId>, name: &str, value: &Value) -> Option<Notice> {
    let attached = tree.output(task, name, value);
    let line = || Notice::Loose(render::loose_output(name, value));
    (!attached).then(line)
}

#[cfg(test)]
mod tests {
    use super::{metric, output};
    use crate::reading::Reading;
    use crate::testing::{node, remote};
    use crate::tree::{Notice, Tree};
    use tracking_core::Value;

    fn reading() -> Reading {
        Reading {
            name: "rows".to_owned(),
            value: 12.0,
            unit: None,
            better: None,
        }
    }

    fn text() -> Value {
        Value::String("users".to_owned())
    }

    fn tree_with_task() -> Tree {
        let mut tree = Tree::default();
        tree.start(node(1), None, remote("load"));
        tree
    }

    #[test]
    fn a_metric_of_a_task_in_the_tree_is_not_a_line_to_print() {
        let mut tree = tree_with_task();

        assert_eq!(metric(&mut tree, Some(node(1)), reading()), None);
    }

    #[test]
    fn a_metric_of_no_task_is_a_line_to_print() {
        let mut tree = tree_with_task();

        let notice = metric(&mut tree, None, reading());

        assert_eq!(notice, Some(Notice::Loose("= rows=12".to_owned())));
    }

    #[test]
    fn a_metric_of_a_task_that_is_not_in_the_tree_is_a_line_to_print() {
        let mut tree = tree_with_task();

        let notice = metric(&mut tree, Some(node(9)), reading());

        assert_eq!(notice, Some(Notice::Loose("= rows=12".to_owned())));
    }

    #[test]
    fn an_output_of_a_task_in_the_tree_is_not_a_line_to_print() {
        let mut tree = tree_with_task();

        assert_eq!(output(&mut tree, Some(node(1)), "table", &text()), None);
    }

    #[test]
    fn an_output_of_no_task_is_a_line_to_print() {
        let mut tree = tree_with_task();

        let notice = output(&mut tree, None, "table", &text());

        assert_eq!(notice, Some(Notice::Loose("→ table=users".to_owned())));
    }

    #[test]
    fn an_output_of_a_task_that_is_not_in_the_tree_is_a_line_to_print() {
        let mut tree = tree_with_task();

        let notice = output(&mut tree, Some(node(9)), "table", &text());

        assert_eq!(notice, Some(Notice::Loose("→ table=users".to_owned())));
    }
}
