use crate::tree::{Node, Tree};
use std::fmt::Write as _;
use std::time::Duration;
use tracking_core::event::{Direction, Metric, Outcome, TaskKind};
use tracking_core::{Progress, TaskId};

/// Finished tasks with more children than this show only the first and last few.
const FOLD_ABOVE: usize = 8;
const FOLD_KEPT_EACH_END: usize = 3;
/// Number of finished children shown under an open task.
const LIVE_FINISHED_SHOWN: usize = 2;
const BAR_CELLS: usize = 20;

/// `Live` is redrawn while tasks run; `Final` is printed once when a root ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Live,
    Final,
}

enum Entry {
    Task(TaskId),
    LeftOut(String),
}

/// Returns one line per task in the tree under `root`.
pub(crate) fn tree(tree: &Tree, root: TaskId, mode: Mode) -> Vec<String> {
    let mut lines = Vec::new();
    task(&mut lines, tree, root, mode, "", "");
    lines
}

/// A metric recorded with no current task.
pub(crate) fn loose_metric(metric: &Metric) -> String {
    format!("= {}", metric_text(metric))
}

fn task(lines: &mut Vec<String>, tree: &Tree, id: TaskId, mode: Mode, branch: &str, indent: &str) {
    let Some(node) = tree.get(id) else {
        return;
    };
    lines.push(format!("{branch}{}", label(node)));
    let entries = match mode {
        Mode::Live => live_entries(tree, &node.children),
        Mode::Final => final_entries(&node.children),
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

/// Open children and the last finished ones, after a count of the hidden ones.
fn live_entries(tree: &Tree, children: &[TaskId]) -> Vec<Entry> {
    let is_finished = |task: TaskId| tree.get(task).is_some_and(|node| node.end.is_some());
    let finished = children.iter().filter(|&&task| is_finished(task)).count();
    let hidden = finished.saturating_sub(LIVE_FINISHED_SHOWN);

    let mut entries = Vec::new();
    if hidden > 0 {
        entries.push(Entry::LeftOut(format!("✓ {hidden} done")));
    }
    let mut finished_seen = 0;
    for &child in children {
        if is_finished(child) {
            finished_seen += 1;
            if finished_seen <= hidden {
                continue;
            }
        }
        entries.push(Entry::Task(child));
    }
    entries
}

fn final_entries(children: &[TaskId]) -> Vec<Entry> {
    if children.len() <= FOLD_ABOVE {
        return children.iter().map(|&child| Entry::Task(child)).collect();
    }
    let head = &children[..FOLD_KEPT_EACH_END];
    let tail = &children[children.len() - FOLD_KEPT_EACH_END..];
    let left_out = children.len() - 2 * FOLD_KEPT_EACH_END;

    let mut entries: Vec<Entry> = head.iter().map(|&child| Entry::Task(child)).collect();
    entries.push(Entry::LeftOut(format!("… {left_out} more")));
    entries.extend(tail.iter().map(|&child| Entry::Task(child)));
    entries
}

/// `epoch index=2  ✓ 1.20s  ████████░░░░ 40/40  loss 0.31@59  accuracy=0.91 ↑  +1 file`
fn label(node: &Node) -> String {
    let view = &node.view;
    let mut label = view.name().to_owned();
    if view.kind() == TaskKind::Measure {
        label.push_str(" [measured]");
    }
    for field in view.fields() {
        let _ = write!(label, " {}={}", field.name, field.value);
    }
    let _ = write!(label, "  {}", status(node));
    if let Some(progress) = progress(view.progress(), view.unit()) {
        let _ = write!(label, "  {progress}");
    }
    if let Some(message) = view.message() {
        let _ = write!(label, "  · {message}");
    }
    for series in &node.series {
        let _ = write!(label, "  {} {}", series.name, number(series.value));
        if let Some(step) = series.step {
            let _ = write!(label, "@{step}");
        }
    }
    for metric in &node.metrics {
        let _ = write!(label, "  {}", metric_text(metric));
    }
    match node.artifacts {
        0 => {}
        1 => label.push_str("  +1 file"),
        files => {
            let _ = write!(label, "  +{files} files");
        }
    }
    label
}

fn status(node: &Node) -> String {
    let Some(end) = &node.end else {
        let running = node.view.started_at().elapsed().unwrap_or_default();
        return format!("… {}", duration(running));
    };
    let took = duration(end.took);
    match &end.outcome {
        Outcome::Succeeded => format!("✓ {took}"),
        Outcome::Failed { reason } => format!("✗ {took} ({reason})"),
        Outcome::Panicked => format!("✗ {took} (panicked)"),
        Outcome::Cancelled => format!("⊘ {took} (cancelled)"),
        _ => format!("? {took}"),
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

fn metric_text(metric: &Metric) -> String {
    let mut text = format!("{}={}", metric.name, number(metric.value));
    if let Some(unit) = &metric.unit {
        let _ = write!(text, " {unit}");
    }
    match metric.direction {
        Some(Direction::HigherIsBetter) => text.push_str(" ↑"),
        Some(Direction::LowerIsBetter) => text.push_str(" ↓"),
        None => {}
    }
    text
}

/// At most four decimals, without trailing zeros: `0.78`, `41.5`, `2`.
fn number(value: f64) -> String {
    let fixed = format!("{value:.4}");
    fixed.trim_end_matches('0').trim_end_matches('.').to_owned()
}

#[cfg(test)]
mod tests {
    use super::{Mode, number};
    use crate::tree::Tree;
    use tracking::event::Event;
    use tracking::subscriber::Capture;

    fn tree_of(capture: &Capture) -> Tree {
        let mut tree = Tree::default();
        for event in capture.events() {
            match event {
                Event::Start(view) => tree.start(&view),
                Event::End(end) => {
                    tree.end(&end);
                }
                _ => {}
            }
        }
        tree
    }

    #[test]
    fn live_tree_hides_older_finished_children() {
        let capture = Capture::new();
        let lines = tracking::with_subscriber(capture.clone(), || {
            let train = tracking::task("train").total(10).entered();
            train.inc(4);
            for index in 0..4u64 {
                tracking::task!("epoch", index = index).start();
            }
            let _open = tracking::task!("epoch", index = 4u64).entered();
            let root = train.id().unwrap();
            super::tree(&tree_of(&capture), root, Mode::Live)
        });
        assert_eq!(lines.len(), 5, "{lines:#?}");
        assert!(lines[0].starts_with("train  … "), "{}", lines[0]);
        assert!(
            lines[0].ends_with("████████░░░░░░░░░░░░ 4/10"),
            "{}",
            lines[0]
        );
        assert_eq!(lines[1], "├─ ✓ 2 done");
        assert!(lines[2].starts_with("├─ epoch index=2  ✓ "), "{}", lines[2]);
        assert!(lines[4].starts_with("└─ epoch index=4  … "), "{}", lines[4]);
    }

    #[test]
    fn final_tree_folds_many_children() {
        let capture = Capture::new();
        let lines = tracking::with_subscriber(capture.clone(), || {
            let job = tracking::task("job").start();
            for index in 0..20u64 {
                tracking::task!("shard", index = index)
                    .child_of(&job)
                    .start();
            }
            let root = job.id().unwrap();
            drop(job);
            super::tree(&tree_of(&capture), root, Mode::Final)
        });
        assert_eq!(lines.len(), 8, "{lines:#?}");
        assert!(lines[3].starts_with("├─ shard index=2  ✓ "), "{}", lines[3]);
        assert_eq!(lines[4], "├─ … 14 more");
        assert!(
            lines[7].starts_with("└─ shard index=19  ✓ "),
            "{}",
            lines[7]
        );
    }

    #[test]
    fn numbers() {
        assert_eq!(number(0.7799999999999999), "0.78");
        assert_eq!(number(41.5), "41.5");
        assert_eq!(number(2.0), "2");
    }
}
