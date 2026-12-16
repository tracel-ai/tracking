use crate::tree::{KEPT_EACH_END, Node, Tree};
use std::fmt::Write as _;
use std::time::Duration;
use tracking_core::record::{Better, Metric, Outcome, Output};
use tracking_core::{Attributes, Progress, TaskId, Value};

/// Finished tasks with more children than this show only the first and last few.
const FOLD_ABOVE: usize = 8;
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
    one_line(&format!("= {}", metric_text(metric)))
}

/// An output recorded with no current task.
pub(crate) fn loose_output(output: &Output) -> String {
    one_line(&format!("→ {}={}", output.name(), short(output.value())))
}

fn task(lines: &mut Vec<String>, tree: &Tree, id: TaskId, mode: Mode, branch: &str, indent: &str) {
    let Some(node) = tree.get(id) else {
        return;
    };
    lines.push(format!("{branch}{}", label(node)));
    let entries = match mode {
        Mode::Live => live_entries(tree, node),
        Mode::Final => final_entries(node),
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
    let is_finished = |task: TaskId| tree.is_done(task);
    let finished = node
        .children
        .iter()
        .filter(|&&task| is_finished(task))
        .count();
    let hidden_kept = finished.saturating_sub(LIVE_FINISHED_SHOWN);
    let hidden = hidden_kept + node.dropped;

    let mut entries = Vec::new();
    if hidden > 0 {
        entries.push(Entry::LeftOut(format!("✓ {hidden} done")));
    }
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
    entries
}

/// Every child, or the first and last few and a count of the rest.
fn final_entries(node: &Node) -> Vec<Entry> {
    let children = &node.children;
    if node.dropped == 0 && children.len() <= FOLD_ABOVE {
        return children.iter().map(|&child| Entry::Task(child)).collect();
    }
    let kept = KEPT_EACH_END.min(children.len() / 2);
    let head = &children[..kept];
    let tail = &children[children.len() - kept..];
    let left_out = children.len() + node.dropped - 2 * kept;

    let mut entries: Vec<Entry> = head.iter().map(|&child| Entry::Task(child)).collect();
    entries.push(Entry::LeftOut(format!("… {left_out} more")));
    entries.extend(tail.iter().map(|&child| Entry::Task(child)));
    entries
}

/// `file name=users.csv  ✓ 1.20s  ████████░░░░ 40/40  rows=1200  1 event  → table=users`
fn label(node: &Node) -> String {
    let view = &node.view;
    let mut label = view.name().to_owned();
    label.push_str(&attributes(&view.attributes()));
    let _ = write!(label, "  {}", status(node));
    if let Some(progress) = progress(view.progress(), view.unit()) {
        let _ = write!(label, "  {progress}");
    }
    if let Some(message) = view.message() {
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
        return format!("… {}", duration(node.view.elapsed()));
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

/// `latency=3.2 ms ↓`
fn metric_text(metric: &Metric) -> String {
    let mut text = format!("{}={}", metric.name(), number(metric.value()));
    if let Some(unit) = metric.unit() {
        let _ = write!(text, " {unit}");
    }
    match metric.better() {
        Some(Better::Higher) => text.push_str(" ↑"),
        Some(Better::Lower) => text.push_str(" ↓"),
        None => {}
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
    use crate::tree::Tree;
    use tracking::record::Record;
    use tracking::subscriber::Capture;

    fn tree_of(capture: &Capture) -> Tree {
        let mut tree = Tree::default();
        for record in capture.records() {
            match record {
                Record::TaskStart(view) => tree.start(&view),
                Record::TaskEnd(end) => {
                    tree.end(&end);
                }
                Record::Metric(metric) => {
                    tree.metric(&metric);
                }
                Record::Output(output) => {
                    tree.output(&output);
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
            let upload = tracking::task("upload").total(10).entered();
            upload.inc(4);
            for index in 0..4u64 {
                tracking::task!("shard", index).start();
            }
            let _open = tracking::task!("shard", index = 4u64).entered();
            let root = upload.id().unwrap();
            super::tree(&tree_of(&capture), root, Mode::Live)
        });
        assert_eq!(lines.len(), 5, "{lines:#?}");
        assert!(lines[0].starts_with("upload  … "), "{}", lines[0]);
        assert!(
            lines[0].ends_with("████████░░░░░░░░░░░░ 4/10"),
            "{}",
            lines[0]
        );
        assert_eq!(lines[1], "├─ ✓ 2 done");
        assert!(lines[2].starts_with("├─ shard index=2  ✓ "), "{}", lines[2]);
        assert!(lines[4].starts_with("└─ shard index=4  … "), "{}", lines[4]);
    }

    #[test]
    fn ended_child_with_running_task_stays_shown() {
        let capture = Capture::new();
        let lines = tracking::with_subscriber(capture.clone(), || {
            let root = tracking::task("root").start();
            let first = tracking::task("first").child_of(&root).start();
            let _running = tracking::task("running").child_of(&first).start();
            drop(first);
            for name in ["second", "third"] {
                tracking::task(name).child_of(&root).start();
            }
            super::tree(&tree_of(&capture), root.id().unwrap(), Mode::Live)
        });
        assert_eq!(lines.len(), 5, "{lines:#?}");
        assert!(lines[1].starts_with("├─ first  ✓ "), "{}", lines[1]);
        assert!(lines[2].starts_with("│  └─ running  … "), "{}", lines[2]);
    }

    #[test]
    fn many_finished_children_are_counted() {
        let capture = Capture::new();
        let (lines, kept) = tracking::with_subscriber(capture.clone(), || {
            let job = tracking::task("job").start();
            for index in 0..20u64 {
                tracking::task!("shard", parent = job, index).start();
            }
            let root = job.id().unwrap();
            let tree = tree_of(&capture);
            let kept = tree.get(root).unwrap().children.len();
            (super::tree(&tree, root, Mode::Final), kept)
        });
        assert_eq!(kept, 6);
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
    fn last_value_of_each_metric() {
        let capture = Capture::new();
        let lines = tracking::with_subscriber(capture.clone(), || {
            let download = tracking::task("download").entered();
            for chunk in 1..=3 {
                tracking::metric("speed")
                    .unit("MB/s")
                    .record(chunk as f64 * 10.0);
            }
            tracking::metric("retries").lower_is_better().record(1.0);
            super::tree(&tree_of(&capture), download.id().unwrap(), Mode::Live)
        });
        assert!(
            lines[0].ends_with("speed=30 MB/s  retries=1 ↓"),
            "{}",
            lines[0]
        );
    }

    #[test]
    fn text_stays_on_one_line() {
        let capture = Capture::new();
        let lines = tracking::with_subscriber(capture.clone(), || {
            let task = tracking::task("run").attr("cmd", "a\tb").entered();
            task.set_message("first\r\nsecond");
            tracking::output("log", "one\ntwo").record();
            super::tree(&tree_of(&capture), task.id().unwrap(), Mode::Live)
        });
        assert_eq!(lines.len(), 1, "{lines:#?}");
        assert!(lines[0].starts_with("run cmd=a b  … "), "{}", lines[0]);
        assert!(
            lines[0].ends_with("· first⏎second  → log=one⏎two"),
            "{}",
            lines[0]
        );
    }

    #[test]
    fn outputs_by_name() {
        let capture = Capture::new();
        let lines = tracking::with_subscriber(capture.clone(), || {
            let build = tracking::task("build").entered();
            tracking::output("binary", "target/release/app").record();
            for index in 0..3u64 {
                tracking::output("shard", index).record();
            }
            tracking::output("manifest", tracking::attrs! { version: "1.4" }).record();
            super::tree(&tree_of(&capture), build.id().unwrap(), Mode::Live)
        });
        assert!(
            lines[0].ends_with("→ binary=target/release/app  → shard ×3  → manifest={…}"),
            "{}",
            lines[0]
        );
    }

    #[test]
    fn numbers() {
        assert_eq!(number(0.7799999999999999), "0.78");
        assert_eq!(number(41.5), "41.5");
        assert_eq!(number(2.0), "2");
        assert_eq!(number(47988.1448), "47988");
        assert_eq!(number(f64::NAN), "NaN");
    }
}
