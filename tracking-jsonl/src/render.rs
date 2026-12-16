use crate::format::{Better, EventLine, MetricLine, Outcome, OutputLine};
use crate::report::{Report, TaskRecord};
use std::fmt::{self, Write as _};
use tracking_core::{Attributes, Value};

/// Tasks with more children than this show only the first and last few.
const FOLD_ABOVE: usize = 8;
const FOLD_KEPT_EACH_END: usize = 3;

/// Prints the tree, one task per line, with its metrics, events and outputs below it:
///
/// ```text
/// import database=analytics  ✓ 3.12s  3/3
/// │ ~ rows_per_second: 12 values, 48000 → 52000
/// │ → table analytics.users
/// ├─ file name=users.csv  ✓ 1.03s
/// │    = rows=1200
/// │    ! skipped_row line=18
/// ```
impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        let (metrics, events, outputs) = (
            self.loose_metrics(),
            self.loose_events(),
            self.loose_outputs(),
        );
        records(&mut out, metrics, events, outputs, "");
        for root in self.roots() {
            task(&mut out, self, root, "", "");
        }
        f.write_str(&out)
    }
}

fn task(out: &mut String, report: &Report, task_record: &TaskRecord, branch: &str, indent: &str) {
    let _ = writeln!(out, "{branch}{}", one_line(&label(task_record)));
    let below = if task_record.children.is_empty() {
        format!("{indent}  ")
    } else {
        format!("{indent}│ ")
    };
    let TaskRecord {
        metrics,
        events,
        outputs,
        ..
    } = task_record;
    records(out, metrics, events, outputs, &below);

    let children: Vec<&TaskRecord> = report.children(task_record).collect();
    let entries = folded(&children);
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
                task(out, report, child, &branch, &indent);
            }
            Entry::LeftOut(count) => {
                let _ = writeln!(out, "{indent}{branch}… {count} more");
            }
        }
    }
}

enum Entry<'a> {
    Task(&'a TaskRecord),
    LeftOut(usize),
}

fn folded<'a>(children: &[&'a TaskRecord]) -> Vec<Entry<'a>> {
    if children.len() <= FOLD_ABOVE {
        return children.iter().map(|&child| Entry::Task(child)).collect();
    }
    let head = &children[..FOLD_KEPT_EACH_END];
    let tail = &children[children.len() - FOLD_KEPT_EACH_END..];
    let mut entries: Vec<Entry<'a>> = head.iter().map(|&child| Entry::Task(child)).collect();
    entries.push(Entry::LeftOut(children.len() - 2 * FOLD_KEPT_EACH_END));
    entries.extend(tail.iter().map(|&child| Entry::Task(child)));
    entries
}

/// `file name=users.csv  ✓ 1.20s  40/40  · writing`
fn label(task: &TaskRecord) -> String {
    let mut label = task.name.clone();
    label.push_str(&attributes(&task.attributes));
    let _ = write!(label, "  {}", status(task));
    let unit = task.unit.as_deref();
    let moved = task.done > 0 || task.total.is_some();
    match task.total {
        Some(total) => {
            let done = amount(task.done, unit.filter(|unit| *unit == "B"));
            let _ = write!(label, "  {done}/{}", amount(total, unit));
        }
        None if moved => {
            let _ = write!(label, "  {}", amount(task.done, unit));
        }
        None => {}
    }
    if let Some(message) = &task.message {
        let _ = write!(label, "  · {message}");
    }
    label
}

/// ` lr=0.001 layers=[64, 64] optimizer={…}`. Maps are shortened to keep one line short.
fn attributes(attributes: &Attributes) -> String {
    let mut text = String::new();
    for (name, value) in attributes.iter() {
        match value {
            Value::Map(_) => {
                let _ = write!(text, " {name}={{…}}");
            }
            value => {
                let _ = write!(text, " {name}={value}");
            }
        }
    }
    text
}

fn status(task: &TaskRecord) -> String {
    let (Some(end), Some(took)) = (&task.end, task.duration()) else {
        return "running".to_owned();
    };
    let took = duration(took);
    match end.outcome {
        Outcome::Succeeded => format!("✓ {took}"),
        Outcome::Failed => match &end.reason {
            Some(reason) => format!("✗ {took} ({reason})"),
            None => format!("✗ {took}"),
        },
        Outcome::Panicked => format!("✗ {took} (panicked)"),
        Outcome::Cancelled => format!("⊘ {took} (cancelled)"),
        _ => format!("? {took}"),
    }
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

fn duration(seconds: f64) -> String {
    if seconds < 60.0 {
        format!("{seconds:.2}s")
    } else {
        let whole = seconds as u64;
        format!("{}m{:02}s", whole / 60, whole % 60)
    }
}

fn records(
    out: &mut String,
    metrics: &[MetricLine],
    events: &[EventLine],
    outputs: &[OutputLine],
    indent: &str,
) {
    for (name, values) in grouped(metrics, |metric| &metric.name) {
        match values.as_slice() {
            [metric] => {
                let _ = writeln!(out, "{indent}= {}", one_line(&metric_text(metric)));
            }
            values => {
                let text = format!("{name}: {}", series(values));
                let _ = writeln!(out, "{indent}~ {}", one_line(&text));
            }
        }
    }
    for (name, occurrences) in grouped(events, |event| &event.name) {
        match occurrences.as_slice() {
            [event] => {
                let text = format!("{name}{}", attributes(&event.attributes));
                let _ = writeln!(out, "{indent}! {}", one_line(&text));
            }
            occurrences => {
                let _ = writeln!(out, "{indent}! {} ×{}", one_line(name), occurrences.len());
            }
        }
    }
    for output in outputs {
        let value = match output.value.to_string() {
            value if value.is_empty() => "\"\"".to_owned(),
            value => value,
        };
        let text = format!("{} {value}{}", output.name, attributes(&output.attributes));
        let _ = writeln!(out, "{indent}→ {}", one_line(&text));
    }
}

/// `latency=3.2 ms ↓`
fn metric_text(metric: &MetricLine) -> String {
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

/// Groups items by name, in order of first appearance.
fn grouped<'a, T>(items: &'a [T], name: impl Fn(&T) -> &str) -> Vec<(&'a str, Vec<&'a T>)> {
    let mut groups: Vec<(&'a str, Vec<&'a T>)> = Vec::new();
    for item in items {
        let item_name = name(item);
        match groups.iter_mut().find(|(group, _)| *group == item_name) {
            Some((_, group)) => group.push(item),
            None => groups.push((name(item), vec![item])),
        }
    }
    groups
}

/// `120 values, 1.9 → 0.29`
fn series(values: &[&MetricLine]) -> String {
    let (Some(first), Some(last)) = (values.first(), values.last()) else {
        return String::new();
    };
    format!(
        "{} values, {} → {}",
        values.len(),
        number(first.value),
        number(last.value)
    )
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
