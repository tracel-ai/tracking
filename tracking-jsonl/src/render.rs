use crate::format::{ArtifactLine, Better, MetricLine, Outcome, PointLine, TaskKind};
use crate::report::{Node, Report};
use std::fmt::{self, Write as _};

/// Tasks with more children than this show only the first and last few.
const FOLD_ABOVE: usize = 8;
const FOLD_KEPT_EACH_END: usize = 3;

/// Prints the tree, one task per line, with its metrics, series and artifacts below it:
///
/// ```text
/// train backend=cuda  ✓ 3.12s  3/3
/// │ ~ loss: 120 points, 1.9 → 0.29, steps 1 → 120
/// ├─ epoch index=0  ✓ 1.03s  40/40
/// │    = val_accuracy 0.7 (higher is better)
/// ```
impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = String::new();
        results(
            &mut out,
            self.metrics(),
            self.points(),
            self.artifacts(),
            "",
        );
        for root in self.roots() {
            task(&mut out, self, root, "", "");
        }
        f.write_str(&out)
    }
}

fn task(out: &mut String, report: &Report, node: &Node, branch: &str, indent: &str) {
    let _ = writeln!(out, "{branch}{}", label(node));
    let below = if node.children.is_empty() {
        format!("{indent}  ")
    } else {
        format!("{indent}│ ")
    };
    results(out, &node.metrics, &node.points, &node.artifacts, &below);

    let children: Vec<&Node> = report.children(node).collect();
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
    Task(&'a Node),
    LeftOut(usize),
}

fn folded<'a>(children: &[&'a Node]) -> Vec<Entry<'a>> {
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

/// `epoch index=2  ✓ 1.20s  40/40`
fn label(node: &Node) -> String {
    let mut label = node.name.clone();
    if node.kind == TaskKind::Measure {
        label.push_str(" [measured]");
    }
    for (name, value) in &node.fields {
        let _ = write!(label, " {name}={value}");
    }
    let _ = write!(label, "  {}", status(node));
    if let Some(progress) = &node.progress {
        let unit = node.unit.as_deref();
        match progress.total {
            Some(total) => {
                let done = amount(progress.done, unit.filter(|unit| *unit == "B"));
                let _ = write!(label, "  {done}/{}", amount(total, unit));
            }
            None => {
                let _ = write!(label, "  {}", amount(progress.done, unit));
            }
        }
        if let Some(message) = &progress.message {
            let _ = write!(label, "  · {message}");
        }
    }
    label
}

fn status(node: &Node) -> String {
    let (Some(end), Some(took)) = (&node.end, node.duration()) else {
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

fn results(
    out: &mut String,
    metrics: &[MetricLine],
    points: &[PointLine],
    artifacts: &[ArtifactLine],
    indent: &str,
) {
    for metric in metrics {
        let _ = write!(out, "{indent}= {} {}", metric.name, number(metric.value));
        if let Some(unit) = &metric.unit {
            let _ = write!(out, " {unit}");
        }
        match metric.better {
            Some(Better::Higher) => out.push_str(" (higher is better)"),
            Some(Better::Lower) => out.push_str(" (lower is better)"),
            _ => {}
        }
        out.push('\n');
    }
    for (series, points) in by_series(points) {
        let _ = writeln!(out, "{indent}~ {series}: {}", summary(&points));
    }
    for artifact in artifacts {
        let _ = writeln!(out, "{indent}+ {}", artifact.path);
    }
}

/// Groups points by series, in order of first appearance.
fn by_series(points: &[PointLine]) -> Vec<(&str, Vec<&PointLine>)> {
    let mut grouped: Vec<(&str, Vec<&PointLine>)> = Vec::new();
    for point in points {
        match grouped
            .iter_mut()
            .find(|(series, _)| *series == point.series)
        {
            Some((_, points)) => points.push(point),
            None => grouped.push((&point.series, vec![point])),
        }
    }
    grouped
}

/// `120 points, 1.9 → 0.29, steps 1 → 120`
fn summary(points: &[&PointLine]) -> String {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return String::new();
    };
    let mut summary = format!(
        "{} points, {} → {}",
        points.len(),
        number(first.value),
        number(last.value)
    );
    if let (Some(from), Some(to)) = (first.step, last.step) {
        let _ = write!(summary, ", steps {from} → {to}");
    }
    summary
}

/// At most four decimals, without trailing zeros: `0.78`, `41.5`, `2`.
fn number(value: f64) -> String {
    let fixed = format!("{value:.4}");
    fixed.trim_end_matches('0').trim_end_matches('.').to_owned()
}
