use crate::format::{Better, EventLine, MetricLine, Outcome, OutputLine};
use crate::report::{Report, TaskRecord};
use std::collections::HashSet;
use std::fmt::{self, Write as _};
use tracking_core::{Attributes, Value};

/// Tasks with more children than this show only the first and last few, and those with
/// failures.
const FOLD_ABOVE: usize = 8;
const FOLD_KEPT_EACH_END: usize = 3;
const FOLD_KEPT_WITH_FAILURES: usize = 8;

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
        let mut scratch = String::with_capacity(128);
        let mut prefix = String::with_capacity(64);
        let (metrics, events, outputs) = (
            self.loose_metrics(),
            self.loose_events(),
            self.loose_outputs(),
        );
        write_records(f, &mut scratch, metrics, events, outputs, "")?;
        let failures = with_failures(self);
        for root in self.roots() {
            write_task(f, &mut scratch, &mut prefix, self, &failures, root, "")?;
        }
        Ok(())
    }
}

fn write_task(
    f: &mut fmt::Formatter<'_>,
    scratch: &mut String,
    indent: &mut String,
    report: &Report,
    failures: &HashSet<&str>,
    task_record: &TaskRecord,
    branch: &str,
) -> fmt::Result {
    scratch.clear();
    write_label(scratch, task_record);
    f.write_str(branch)?;
    write_one_line(f, scratch)?;
    f.write_char('\n')?;

    let saved_indent_len = indent.len();
    if task_record.children.is_empty() {
        indent.push_str("  ");
    } else {
        indent.push_str("│ ");
    }
    let TaskRecord {
        metrics,
        events,
        outputs,
        ..
    } = task_record;
    write_records(f, scratch, metrics, events, outputs, indent)?;
    indent.truncate(saved_indent_len);

    let children: Vec<&TaskRecord> = report.children(task_record).collect();
    let entries = folded(&children, failures);
    let count = entries.len();
    for (index, entry) in entries.into_iter().enumerate() {
        let (child_branch, next_indent) = if index + 1 == count {
            ("└─ ", "   ")
        } else {
            ("├─ ", "│  ")
        };
        match entry {
            Entry::Task(child) => {
                let mut full_branch = String::with_capacity(indent.len() + child_branch.len());
                full_branch.push_str(indent);
                full_branch.push_str(child_branch);
                indent.push_str(next_indent);
                write_task(f, scratch, indent, report, failures, child, &full_branch)?;
                indent.truncate(saved_indent_len);
            }
            Entry::LeftOut { count, failures: 0 } => {
                writeln!(f, "{indent}{child_branch}… {count} more")?;
            }
            Entry::LeftOut { count, failures } => {
                writeln!(
                    f,
                    "{indent}{child_branch}… {count} more, {failures} with failures"
                )?;
            }
        }
    }
    Ok(())
}

enum Entry<'a> {
    Task(&'a TaskRecord),
    LeftOut {
        count: usize,
        /// How many of them have failures.
        failures: usize,
    },
}

/// The ids of the tasks that failed or panicked, and of every task above one.
fn with_failures(report: &Report) -> HashSet<&str> {
    let mut ids = HashSet::new();
    for task in report.tasks() {
        let outcome = task.end.as_ref().map(|end| end.outcome);
        if !matches!(outcome, Some(Outcome::Failed | Outcome::Panicked)) {
            continue;
        }
        let mut above = Some(task);
        while let Some(task) = above.filter(|task| ids.insert(task.id.as_str())) {
            above = task.parent.as_deref().and_then(|parent| report.get(parent));
        }
    }
    ids
}

/// Every child, or the first and last few with a count of the rest between them. The first
/// few children with failures are shown after the count.
fn folded<'a>(children: &[&'a TaskRecord], failures: &HashSet<&str>) -> Vec<Entry<'a>> {
    if children.len() <= FOLD_ABOVE {
        return children.iter().map(|&child| Entry::Task(child)).collect();
    }
    let has_failures = |child: &&&TaskRecord| failures.contains(child.id.as_str());
    let head = &children[..FOLD_KEPT_EACH_END];
    let middle = &children[FOLD_KEPT_EACH_END..children.len() - FOLD_KEPT_EACH_END];
    let tail = &children[children.len() - FOLD_KEPT_EACH_END..];
    let failed = middle.iter().filter(has_failures).count();
    let failed_shown = failed.min(FOLD_KEPT_WITH_FAILURES);

    let mut entries = Vec::with_capacity(head.len() + 1 + failed_shown + tail.len());
    entries.extend(head.iter().map(|&child| Entry::Task(child)));
    if middle.len() > failed_shown {
        entries.push(Entry::LeftOut {
            count: middle.len() - failed_shown,
            failures: failed - failed_shown,
        });
    }
    let shown = middle.iter().filter(has_failures).take(failed_shown);
    entries.extend(shown.map(|&child| Entry::Task(child)));
    entries.extend(tail.iter().map(|&child| Entry::Task(child)));
    entries
}

/// `file name=users.csv  ✓ 1.20s  40/40  · writing`
fn write_label(out: &mut String, task: &TaskRecord) {
    out.push_str(&task.name);
    write_attributes(out, &task.attributes);
    out.push_str("  ");
    write_status(out, task);
    let unit = task.unit.as_deref();
    let moved = task.done > 0 || task.total.is_some();
    match task.total {
        Some(total) => {
            out.push_str("  ");
            write_amount(out, task.done, unit.filter(|unit| *unit == "B"));
            out.push('/');
            write_amount(out, total, unit);
        }
        None if moved => {
            out.push_str("  ");
            write_amount(out, task.done, unit);
        }
        None => {}
    }
    if let Some(message) = &task.message {
        let _ = write!(out, "  · {message}");
    }
}

/// ` lr=0.001 layers=[64, 64] optimizer={…}`. Maps are shortened to keep one line short.
fn write_attributes(out: &mut String, attributes: &Attributes) {
    for (name, value) in attributes.iter() {
        match value {
            Value::Map(_) => {
                let _ = write!(out, " {name}={{…}}");
            }
            value => {
                let _ = write!(out, " {name}={value}");
            }
        }
    }
}

fn write_status(out: &mut String, task: &TaskRecord) {
    let (Some(end), Some(took)) = (&task.end, task.duration()) else {
        out.push_str("running");
        return;
    };
    match end.outcome {
        Outcome::Succeeded => {
            out.push_str("✓ ");
            write_duration(out, took);
        }
        Outcome::Failed => {
            out.push_str("✗ ");
            write_duration(out, took);
            if let Some(reason) = &end.reason {
                let _ = write!(out, " ({reason})");
            }
        }
        Outcome::Panicked => {
            out.push_str("✗ ");
            write_duration(out, took);
            out.push_str(" (panicked)");
        }
        Outcome::Cancelled => {
            out.push_str("⊘ ");
            write_duration(out, took);
            out.push_str(" (cancelled)");
        }
        _ => {
            out.push_str("? ");
            write_duration(out, took);
        }
    }
}

/// `12`, `12 files`, or a size like `3.2 MiB` when the unit is `B`.
fn write_amount(out: &mut String, value: u64, unit: Option<&str>) {
    match unit {
        Some("B") => write_bytes(out, value),
        Some(unit) => {
            let _ = write!(out, "{value} {unit}");
        }
        None => {
            let _ = write!(out, "{value}");
        }
    }
}

fn write_bytes(out: &mut String, value: u64) {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut scaled = value as f64;
    let mut unit = 0;
    while scaled >= 1024.0 && unit + 1 < UNITS.len() {
        scaled /= 1024.0;
        unit += 1;
    }
    match unit {
        0 => {
            let _ = write!(out, "{value} B");
        }
        _ => {
            let _ = write!(out, "{scaled:.1} {}", UNITS[unit]);
        }
    }
}

fn write_duration(out: &mut String, seconds: f64) {
    if seconds < 60.0 {
        let _ = write!(out, "{seconds:.2}s");
    } else {
        let whole = seconds as u64;
        let _ = write!(out, "{}m{:02}s", whole / 60, whole % 60);
    }
}

fn write_records(
    f: &mut fmt::Formatter<'_>,
    scratch: &mut String,
    metrics: &[MetricLine],
    events: &[EventLine],
    outputs: &[OutputLine],
    indent: &str,
) -> fmt::Result {
    for (name, values) in grouped(metrics, |metric| &metric.name) {
        scratch.clear();
        match values.as_slice() {
            [metric] => {
                write_metric_text(scratch, metric);
                f.write_str(indent)?;
                f.write_str("= ")?;
                write_one_line(f, scratch)?;
                f.write_char('\n')?;
            }
            values => {
                scratch.push_str(name);
                scratch.push_str(": ");
                write_series(scratch, values);
                f.write_str(indent)?;
                f.write_str("~ ")?;
                write_one_line(f, scratch)?;
                f.write_char('\n')?;
            }
        }
    }
    for (name, occurrences) in grouped(events, |event| &event.name) {
        match occurrences.as_slice() {
            [event] => {
                scratch.clear();
                scratch.push_str(name);
                write_attributes(scratch, &event.attributes);
                f.write_str(indent)?;
                f.write_str("! ")?;
                write_one_line(f, scratch)?;
                f.write_char('\n')?;
            }
            occurrences => {
                f.write_str(indent)?;
                f.write_str("! ")?;
                write_one_line(f, name)?;
                writeln!(f, " ×{}", occurrences.len())?;
            }
        }
    }
    for output in outputs {
        scratch.clear();
        scratch.push_str(&output.name);
        scratch.push(' ');
        let val_start = scratch.len();
        let _ = write!(scratch, "{}", output.value);
        if scratch.len() == val_start {
            scratch.push_str("\"\"");
        }
        write_attributes(scratch, &output.attributes);
        f.write_str(indent)?;
        f.write_str("→ ")?;
        write_one_line(f, scratch)?;
        f.write_char('\n')?;
    }
    Ok(())
}

/// `latency=3.2 ms ↓`
fn write_metric_text(out: &mut String, metric: &MetricLine) {
    out.push_str(&metric.name);
    out.push('=');
    write_number(out, metric.value);
    if let Some(unit) = &metric.unit {
        out.push(' ');
        out.push_str(unit);
    }
    match metric.better {
        Some(Better::Higher) => out.push_str(" ↑"),
        Some(Better::Lower) => out.push_str(" ↓"),
        _ => {}
    }
}

/// Groups items by name, in order of first appearance.
fn grouped<'a, T>(items: &'a [T], name: impl Fn(&T) -> &str) -> Vec<(&'a str, Vec<&'a T>)> {
    let mut groups: Vec<(&'a str, Vec<&'a T>)> = Vec::new();
    for item in items {
        let item_name = name(item);
        match groups.iter_mut().find(|(group, _)| *group == item_name) {
            Some((_, group)) => group.push(item),
            None => groups.push((item_name, vec![item])),
        }
    }
    groups
}

/// `120 values, 1.9 → 0.29`
fn write_series(out: &mut String, values: &[&MetricLine]) {
    let (Some(first), Some(last)) = (values.first(), values.last()) else {
        return;
    };
    let _ = write!(out, "{} values, ", values.len());
    write_number(out, first.value);
    out.push_str(" → ");
    write_number(out, last.value);
}

/// Fewer decimals for larger numbers, without trailing zeros: `0.78`, `41.5`, `2`, `47988`,
/// `NaN`.
fn write_number(out: &mut String, value: f64) {
    if !value.is_finite() {
        let _ = write!(out, "{value}");
        return;
    }
    let decimals = match value.abs() {
        abs if abs >= 1000.0 => {
            let _ = write!(out, "{value:.0}");
            return;
        }
        abs if abs >= 100.0 => 1,
        abs if abs >= 10.0 => 2,
        _ => 4,
    };
    let start = out.len();
    let _ = write!(out, "{value:.decimals$}");
    let trimmed_len = out[start..]
        .trim_end_matches('0')
        .trim_end_matches('.')
        .len();
    out.truncate(start + trimmed_len);
}

/// Writes `text` on one line: a newline becomes `⏎` and other control characters become
/// spaces, so a value can't break the tree or the terminal.
fn write_one_line(f: &mut fmt::Formatter<'_>, text: &str) -> fmt::Result {
    // Every control character starts with one of these bytes in UTF-8.
    if !text.bytes().any(|b| b < 0x20 || b == 0x7f || b == 0xC2) {
        return f.write_str(text);
    }
    if !text.chars().any(char::is_control) {
        return f.write_str(text);
    }
    for c in text.chars() {
        match c {
            '\r' => {}
            '\n' => f.write_char('⏎')?,
            c if c.is_control() => f.write_char(' ')?,
            c => f.write_char(c)?,
        }
    }
    Ok(())
}
