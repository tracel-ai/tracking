use crate::end::Ended;
use crate::reading::Reading;
use crate::tree::{KEPT_EACH_END, KEPT_WITH_FAILURES, Node, NodeId, Tree};
use std::fmt::Write as _;
use std::time::Duration;
use tracking_core::record::Better;
use tracking_core::{Attributes, Progress, Value};

/// Finished tasks with more children than this show only the first and last few.
const FOLD_ABOVE: usize = 8;
/// Number of finished children shown under an open task.
const LIVE_FINISHED_SHOWN: usize = 2;
const BAR_CELLS: usize = 20;

/// `Live` is redrawn while tasks run; `Final` is printed once when a root ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Live,
    Final,
}

enum Entry {
    Task(NodeId),
    LeftOut(String),
}

/// Returns one line per task in the tree under `root`.
pub fn tree(tree: &Tree, root: NodeId, mode: Mode) -> Vec<String> {
    let mut lines = Vec::new();
    task(&mut lines, tree, root, mode, "", "");
    lines
}

/// A metric recorded with no current task.
pub fn loose_metric(metric: &Reading) -> String {
    one_line(&format!("= {}", metric_text(metric)))
}

/// An output recorded with no current task.
pub fn loose_output(name: &str, value: &Value) -> String {
    one_line(&format!("→ {name}={}", short(value)))
}

fn task(lines: &mut Vec<String>, tree: &Tree, id: NodeId, mode: Mode, branch: &str, indent: &str) {
    let Some(node) = tree.get(id) else {
        return;
    };
    lines.push(format!("{branch}{}", label(node)));
    let entries = match mode {
        Mode::Live => live_entries(tree, node),
        Mode::Final => final_entries(tree, node),
    };
    let count = entries.len();
    for (index, entry) in entries.into_iter().enumerate() {
        let (branch, next) = if index + 1 == count {
            ("└─ ", "   ")
        } else {
            ("├─ ", "│  ")
        };
        match entry {
            Entry::Task(child) => {
                let branch = format!("{indent}{branch}");
                let indent = format!("{indent}{next}");
                task(lines, tree, child, mode, &branch, &indent);
            }
            Entry::LeftOut(text) => lines.push(format!("{indent}{branch}{text}")),
        }
    }
}

/// Open children and the last finished ones, after a count of the hidden ones. A child
/// that ended with tasks still running under it counts as open.
fn live_entries(tree: &Tree, node: &Node) -> Vec<Entry> {
    let is_finished = |task: NodeId| tree.is_done(task);
    let finished = node
        .children
        .iter()
        .filter(|&&task| is_finished(task))
        .count();
    let hidden_kept = finished.saturating_sub(LIVE_FINISHED_SHOWN);
    let hidden = hidden_kept + node.dropped;

    let mut entries = Vec::new();
    let mut finished_seen = 0;
    for &child in &node.children {
        if is_finished(child) {
            finished_seen += 1;
            if finished_seen <= hidden_kept {
                continue;
            }
        }
        entries.push(Entry::Task(child));
    }
    if hidden > 0 {
        let left_out = match failures_left_out(tree, node, &entries) {
            0 => format!("✓ {hidden} done"),
            failures => format!("✗ {hidden} done, {failures} with failures"),
        };
        entries.insert(0, Entry::LeftOut(left_out));
    }
    entries
}

/// Every child, or the first and last few with a count of the rest between them. The first
/// few children with failures are shown after the count.
fn final_entries(tree: &Tree, node: &Node) -> Vec<Entry> {
    let children = &node.children;
    if node.dropped == 0 && children.len() <= FOLD_ABOVE {
        return children.iter().map(|&child| Entry::Task(child)).collect();
    }
    let kept = KEPT_EACH_END.min(children.len() / 2);
    let head = &children[..kept];
    let tail = &children[children.len() - kept..];
    let with_failures = children[kept..children.len() - kept]
        .iter()
        .filter(|&&child| tree.has_failures(child))
        .take(KEPT_WITH_FAILURES);

    let shown = head.iter().chain(with_failures).chain(tail);
    let mut entries: Vec<Entry> = shown.map(|&child| Entry::Task(child)).collect();
    let left_out = children.len() + node.dropped - entries.len();
    if left_out > 0 {
        let left_out = match failures_left_out(tree, node, &entries) {
            0 => format!("… {left_out} more"),
            failures => format!("… {left_out} more, {failures} with failures"),
        };
        entries.insert(kept, Entry::LeftOut(left_out));
    }
    entries
}

/// How many of the children that are not in `shown` have failures.
fn failures_left_out(tree: &Tree, node: &Node, shown: &[Entry]) -> usize {
    let shown = shown
        .iter()
        .filter(|entry| matches!(entry, Entry::Task(child) if tree.has_failures(*child)));
    node.failed_children.saturating_sub(shown.count())
}

/// `file name=users.csv  ✓ 1.20s  ████████░░░░ 40/40  rows=1200  1 event  → table=users`
fn label(node: &Node) -> String {
    let task = &node.task;
    let mut label = task.name().to_owned();
    label.push_str(&attributes(&task.attributes()));
    let _ = write!(label, "  {}", status(node));
    if let Some(progress) = progress(task.progress(), task.unit()) {
        let _ = write!(label, "  {progress}");
    }
    if let Some(message) = task.message() {
        let _ = write!(label, "  · {message}");
    }
    for metric in &node.metrics {
        let _ = write!(label, "  {}", metric_text(metric));
    }
    match node.events {
        0 => {}
        1 => label.push_str("  1 event"),
        events => {
            let _ = write!(label, "  {events} events");
        }
    }
    for produced in &node.outputs {
        let _ = match produced.count {
            1 => write!(label, "  → {}={}", produced.name, short(&produced.last)),
            count => write!(label, "  → {} ×{count}", produced.name),
        };
    }
    one_line(&label)
}

/// ` batch=500 columns=[id, email] retry={…}`.
fn attributes(attributes: &Attributes) -> String {
    let mut text = String::new();
    for (name, value) in attributes.iter() {
        let _ = write!(text, " {name}={}", short(value));
    }
    text
}

/// A value, with maps shortened to `{…}` to keep one line short.
fn short(value: &Value) -> String {
    match value {
        Value::Map(_) => "{…}".to_owned(),
        value => value.to_string(),
    }
}

fn status(node: &Node) -> String {
    let Some(end) = &node.end else {
        return format!("… {}", duration(node.task.elapsed()));
    };
    let took = duration(end.took);
    match &end.outcome {
        Ended::Succeeded => format!("✓ {took}"),
        Ended::Failed(reason) => format!("✗ {took} ({reason})"),
        Ended::Panicked => format!("✗ {took} (panicked)"),
        Ended::Cancelled => format!("⊘ {took} (cancelled)"),
        Ended::Unfinished => format!("… {took} (unfinished)"),
        Ended::Unknown => format!("? {took}"),
    }
}

/// A bar if the total is known, the count if not, and nothing before the first step.
fn progress(progress: Progress, unit: Option<&str>) -> Option<String> {
    let Some(total) = progress.total else {
        return (progress.done > 0).then(|| amount(progress.done, unit));
    };
    let fraction = progress.fraction().unwrap_or(1.0);
    let filled = ((fraction * BAR_CELLS as f64) as usize).min(BAR_CELLS);
    let bar = "█".repeat(filled) + &"░".repeat(BAR_CELLS - filled);
    let done = amount(progress.done, unit.filter(|unit| *unit == "B"));
    Some(format!("{bar} {done}/{}", amount(total, unit)))
}

/// `12`, `12 files`, or a size like `3.2 MiB` when the unit is `B`.
fn amount(value: u64, unit: Option<&str>) -> String {
    match unit {
        Some("B") => bytes(value),
        Some(unit) => format!("{value} {unit}"),
        None => value.to_string(),
    }
}

fn bytes(value: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut scaled = value as f64;
    let mut unit = 0;
    while scaled >= 1024.0 && unit + 1 < UNITS.len() {
        scaled /= 1024.0;
        unit += 1;
    }
    match unit {
        0 => format!("{value} B"),
        _ => format!("{scaled:.1} {}", UNITS[unit]),
    }
}

fn duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if seconds < 60 {
        format!("{:.2}s", duration.as_secs_f64())
    } else {
        format!("{}m{:02}s", seconds / 60, seconds % 60)
    }
}

/// `latency=3.2 ms ↓`
fn metric_text(metric: &Reading) -> String {
    let mut text = format!("{}={}", metric.name, number(metric.value));
    if let Some(unit) = &metric.unit {
        let _ = write!(text, " {unit}");
    }
    match metric.better {
        Some(Better::Higher) => text.push_str(" ↑"),
        Some(Better::Lower) => text.push_str(" ↓"),
        _ => {}
    }
    text
}

/// Fewer decimals for larger numbers, without trailing zeros: `0.78`, `41.5`, `2`, `47988`,
/// `NaN`.
fn number(value: f64) -> String {
    if !value.is_finite() {
        return value.to_string();
    }
    let decimals = match value.abs() {
        abs if abs >= 1000.0 => return format!("{value:.0}"),
        abs if abs >= 100.0 => 1,
        abs if abs >= 10.0 => 2,
        _ => 4,
    };
    let fixed = format!("{value:.decimals$}");
    fixed.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Text on one line: a newline becomes `⏎` and other control characters become spaces, so
/// a value can't break the tree or the terminal.
fn one_line(text: &str) -> String {
    text.chars()
        .filter(|&c| c != '\r')
        .map(|c| match c {
            '\n' => '⏎',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Mode, number};
    use crate::end::{End, Ended};
    use crate::reading::Reading;
    use crate::testing::{
        failed, finished, lines, node, remote, task_of, tree_of, update, update_task,
    };
    use crate::tree::Tree;
    use std::time::Duration;
    use tracking_core::Value;
    use tracking_core::record::Better;

    fn reading(name: &str, value: f64, better: Option<Better>) -> Reading {
        Reading {
            name: name.to_owned(),
            value,
            unit: None,
            better,
        }
    }

    fn end_all(tree: &mut Tree, tasks: impl IntoIterator<Item = u64>) {
        for task in tasks {
            tree.end(node(task), finished());
        }
    }

    #[test]
    fn the_live_tree_hides_older_finished_children() {
        let mut tree = tree_of(&[
            (1, None, "upload"),
            (2, Some(1), "shard-0"),
            (3, Some(1), "shard-1"),
            (4, Some(1), "shard-2"),
            (5, Some(1), "shard-3"),
            (6, Some(1), "shard-4"),
        ]);
        update_task(&mut tree, 1, &update("x.1", 4, 10));
        end_all(&mut tree, 2..=5);

        assert_eq!(
            lines(&tree, node(1), Mode::Live),
            [
                "upload  … T  ████████░░░░░░░░░░░░ 4/10",
                "├─ ✓ 2 done",
                "├─ shard-2  ✓ T",
                "├─ shard-3  ✓ T",
                "└─ shard-4  … T",
            ]
        );
    }

    #[test]
    fn an_ended_child_with_a_running_task_stays_shown() {
        let mut tree = tree_of(&[
            (1, None, "root"),
            (2, Some(1), "first"),
            (3, Some(2), "running"),
            (4, Some(1), "second"),
            (5, Some(1), "third"),
        ]);
        end_all(&mut tree, [2, 4, 5]);

        assert_eq!(
            lines(&tree, node(1), Mode::Live),
            [
                "root  … T",
                "├─ first  ✓ T",
                "│  └─ running  … T",
                "├─ second  ✓ T",
                "└─ third  ✓ T",
            ]
        );
    }

    #[test]
    fn a_final_tree_counts_the_children_it_leaves_out() {
        let mut tree = tree_of(&[(1, None, "job")]);
        for index in 0..20 {
            tree.start(
                node(2 + index),
                Some(node(1)),
                remote(&format!("shard-{index}")),
            );
        }
        end_all(&mut tree, 2..22);

        assert_eq!(
            lines(&tree, node(1), Mode::Final),
            [
                "job  … T",
                "├─ shard-0  ✓ T",
                "├─ shard-1  ✓ T",
                "├─ shard-2  ✓ T",
                "├─ … 14 more",
                "├─ shard-17  ✓ T",
                "├─ shard-18  ✓ T",
                "└─ shard-19  ✓ T",
            ]
        );
    }

    /// A task whose children `0..count` ended, those in `failing` with a failure.
    fn tree_with_failures(count: u64, failing: impl Fn(u64) -> bool) -> Tree {
        let mut tree = tree_of(&[(1, None, "job")]);
        for index in 0..count {
            let end = if failing(index) { failed() } else { finished() };
            tree.start(
                node(2 + index),
                Some(node(1)),
                remote(&format!("shard-{index}")),
            );
            tree.end(node(2 + index), end);
        }
        tree
    }

    #[test]
    fn a_final_tree_shows_the_child_that_failed_among_those_it_leaves_out() {
        let tree = tree_with_failures(20, |index| index == 9);

        assert_eq!(
            lines(&tree, node(1), Mode::Final),
            [
                "job  … T",
                "├─ shard-0  ✓ T",
                "├─ shard-1  ✓ T",
                "├─ shard-2  ✓ T",
                "├─ … 13 more",
                "├─ shard-9  ✗ T (no disk)",
                "├─ shard-17  ✓ T",
                "├─ shard-18  ✓ T",
                "└─ shard-19  ✓ T",
            ]
        );
    }

    #[test]
    fn a_final_tree_counts_the_failures_it_leaves_out() {
        let tree = tree_with_failures(100, |index| index % 2 == 1);

        assert_eq!(
            lines(&tree, node(1), Mode::Final)[4],
            "├─ … 86 more, 39 with failures"
        );
    }

    #[test]
    fn a_final_tree_with_nothing_left_out_has_no_count() {
        let tree = tree_with_failures(10, |_| true);

        assert_eq!(lines(&tree, node(1), Mode::Final).len(), 11);
    }

    #[test]
    fn the_live_tree_counts_the_failures_among_the_children_it_hides() {
        let tree = tree_with_failures(20, |index| index == 9);

        assert_eq!(
            lines(&tree, node(1), Mode::Live)[1],
            "├─ ✗ 18 done, 1 with failures"
        );
    }

    #[test]
    fn a_metric_shows_its_last_value() {
        let mut tree = tree_of(&[(1, None, "download")]);
        for value in [10.0, 20.0, 30.0] {
            let _ = tree.metric(Some(node(1)), reading("speed", value, None));
        }
        let _ = tree.metric(Some(node(1)), reading("retries", 1.0, Some(Better::Lower)));

        assert_eq!(
            lines(&tree, node(1), Mode::Live),
            ["download  … T  speed=30  retries=1 ↓"]
        );
    }

    #[test]
    fn text_stays_on_one_line() {
        let start = r#"{"type":"task_start","task":"x.1","name":"run","attributes":{"cmd":"a\tb"},"time":0}"#;
        let message =
            r#"{"type":"task_update","task":"x.1","done":0,"message":"first\r\nsecond","time":0}"#;
        let mut tree = Tree::default();
        tree.start(node(1), None, task_of(start));
        update_task(&mut tree, 1, message);
        tree.output(Some(node(1)), "log", &Value::String("one\ntwo".into()));

        assert_eq!(
            lines(&tree, node(1), Mode::Live),
            ["run cmd=a b  … T  · first⏎second  → log=one⏎two"]
        );
    }

    #[test]
    fn outputs_are_shown_by_name() {
        let mut tree = tree_of(&[(1, None, "build")]);
        let binary = Value::String("target/release/app".into());
        tree.output(Some(node(1)), "binary", &binary);
        for index in 0..3 {
            tree.output(Some(node(1)), "shard", &Value::U64(index));
        }
        let manifest = Value::Map(tracking::attrs! { version: "1.4" });
        tree.output(Some(node(1)), "manifest", &manifest);

        assert_eq!(
            lines(&tree, node(1), Mode::Live),
            ["build  … T  → binary=target/release/app  → shard ×3  → manifest={…}"]
        );
    }

    #[test]
    fn a_task_read_from_a_report_shows_its_progress() {
        let mut tree = tree_of(&[(1, None, "load")]);
        update_task(&mut tree, 1, &update("x.0", 3, 12));

        assert_eq!(
            lines(&tree, node(1), Mode::Live),
            ["load  … T  █████░░░░░░░░░░░░░░░ 3/12"]
        );
    }

    #[test]
    fn a_task_that_never_finished_shows_so() {
        let mut tree = tree_of(&[(1, None, "load")]);
        tree.abandon(node(1));

        assert_eq!(
            lines(&tree, node(1), Mode::Final),
            ["load  … T (unfinished)"]
        );
    }

    #[test]
    fn a_failed_task_shows_its_reason() {
        let mut tree = Tree::default();
        tree.start(node(1), None, remote("load"));
        let failed = End {
            outcome: Ended::Failed("no disk".to_owned()),
            took: Duration::from_millis(1500),
        };
        tree.end(node(1), failed);

        assert_eq!(lines(&tree, node(1), Mode::Final), ["load  ✗ T (no disk)"]);
    }

    #[test]
    fn a_task_that_ended_in_a_way_that_is_not_known_shows_a_question_mark() {
        let mut tree = Tree::default();
        tree.start(node(1), None, remote("load"));
        let unknown = End {
            outcome: Ended::Unknown,
            took: Duration::from_millis(1500),
        };
        tree.end(node(1), unknown);

        assert_eq!(lines(&tree, node(1), Mode::Final), ["load  ? T"]);
    }

    #[test]
    fn numbers_have_fewer_decimals_when_they_are_larger() {
        let numbers = [
            number(0.7799999999999999),
            number(41.5),
            number(2.0),
            number(47988.1448),
            number(f64::NAN),
        ];

        assert_eq!(numbers, ["0.78", "41.5", "2", "47988", "NaN"]);
    }
}
