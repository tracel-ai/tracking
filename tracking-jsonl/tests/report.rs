//! Tests of reading reports.

use tracking::Value;
use tracking_jsonl::Report;
use tracking_jsonl::format::{Better, Line, Outcome};

fn start(id: &str, parent: Option<&str>, name: &str) -> String {
    match parent {
        Some(parent) => format!(
            r#"{{"type":"task_start","task":"{id}","parent":"{parent}","name":"{name}","time":0}}"#
        ),
        None => format!(r#"{{"type":"task_start","task":"{id}","name":"{name}","time":0}}"#),
    }
}

fn process(origin: &str, parent: Option<&str>) -> String {
    match parent {
        Some(parent) => format!(
            r#"{{"type":"process","version":1,"origin":"{origin}","pid":1,"parent":"{parent}","time":0}}"#
        ),
        None => format!(r#"{{"type":"process","version":1,"origin":"{origin}","pid":1,"time":0}}"#),
    }
}

fn end(id: &str, time: f64) -> String {
    format!(r#"{{"type":"task_end","task":"{id}","outcome":"succeeded","time":{time}}}"#)
}

fn report(lines: &[String]) -> Report {
    lines.join("\n").parse().unwrap()
}

fn roots(report: &Report) -> Vec<&str> {
    report.roots().map(|task| task.id.as_str()).collect()
}

#[test]
fn round_trip() {
    let lines = [
        process("a", Some("p.1")),
        start("a.1", None, "build"),
        r#"{"type":"task_start","task":"a.2","parent":"a.1","name":"matmul","attributes":{"size":4096,"dtype":"f16","warm":true,"scale":-1,"ratio":0.5,"shape":[64,64],"tile":{"m":8}},"time":1}"#.to_owned(),
        r#"{"type":"task_update","task":"a.1","done":3,"total":10,"time":1.5}"#.to_owned(),
        r#"{"type":"metric","task":"a.1","name":"tflops","value":41.5,"unit":"TFLOP/s","better":"higher","time":2}"#.to_owned(),
        r#"{"type":"metric","task":"a.1","name":"ratio","value":"NaN","attributes":{"chunk":4},"time":2.5}"#.to_owned(),
        r#"{"type":"event","task":"a.1","name":"retry","attributes":{"attempt":2},"time":2.6}"#.to_owned(),
        r#"{"type":"output","task":"a.1","name":"binary","value":"target/app","attributes":{"size":1024},"time":2.7}"#.to_owned(),
        r#"{"type":"output","origin":"a","name":"manifest","value":{"version":"1.4","files":["app"]},"time":2.75}"#.to_owned(),
        r#"{"type":"task_end","task":"a.1","outcome":"failed","reason":"out of memory","duration":2.5,"time":3}"#.to_owned(),
    ];
    for text in &lines {
        let line: Line = text.parse().unwrap();
        let written = line.to_string();
        assert_eq!(
            written.parse::<Line>().ok().map(|l| l.to_string()),
            Some(written.clone()),
            "{text}"
        );
    }
    let report = report(&lines);
    let build = report.get("a.1").unwrap();
    assert_eq!((build.done, build.total), (3, Some(10)));
    let better = build.metric("tflops").and_then(|metric| metric.better);
    assert_eq!(better, Some(Better::Higher));
    assert!(build.metric("ratio").unwrap().value.is_nan());
    assert_eq!(
        build.events[0].attributes.get("attempt"),
        Some(&Value::U64(2))
    );
    assert_eq!(
        (build.outputs[0].name.as_str(), &build.outputs[0].value),
        ("binary", &Value::String("target/app".into()))
    );
    assert_eq!(build.duration(), Some(2.5));
    let end = build.end.as_ref().unwrap();
    assert_eq!(
        (end.outcome, end.reason.as_deref()),
        (Outcome::Failed, Some("out of memory"))
    );
    let manifest = report.loose_outputs()[0].value.to_string();
    assert_eq!(manifest, "{version: 1.4, files: [app]}");
    let matmul = report.get("a.2").unwrap();
    let attributes: Vec<String> = matmul
        .attributes
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    let expected = [
        "size=4096",
        "dtype=f16",
        "warm=true",
        "scale=-1",
        "ratio=0.5",
        "shape=[64, 64]",
        "tile={m: 8}",
    ];
    assert_eq!(attributes, expected);
}

#[test]
fn unknown_types_and_values() {
    let unknown_type = r#"{"type":"histogram","task":"a.1","buckets":[1,2]}"#;
    let unknown_key =
        r#"{"type":"task_start","task":"a.1","name":"train","time":0,"colour":"red"}"#;
    let unknown_outcome = r#"{"type":"task_end","task":"a.1","outcome":"skipped","time":1}"#;
    assert_eq!(unknown_type.parse::<Line>().unwrap(), Line::Unknown);
    let report: Report = [unknown_type, unknown_key, unknown_outcome]
        .join("\n")
        .parse()
        .unwrap();
    let train = report.get("a.1").unwrap();
    assert_eq!(train.name, "train");
    assert_eq!(
        train.end.as_ref().map(|end| end.outcome),
        Some(Outcome::Unknown)
    );
    assert_eq!(report.skipped(), 0);
}

#[test]
fn newer_version_is_skipped() {
    let lines = [
        r#"{"type":"process","version":2,"origin":"n","pid":1,"time":0}"#.to_owned(),
        start("n.1", None, "future"),
        process("a", None),
        start("a.1", None, "present"),
    ];
    let report = report(&lines);
    assert_eq!((roots(&report), report.skipped()), (vec!["a.1"], 1));
    assert_eq!(report.skipped_newer(), 1);
}

#[test]
fn newer_loose_lines_are_skipped() {
    let lines = [
        r#"{"type":"process","version":2,"origin":"n","pid":1,"time":0}"#.to_owned(),
        r#"{"type":"metric","origin":"n","name":"m","value":1,"time":1}"#.to_owned(),
        process("a", None),
        r#"{"type":"metric","origin":"a","name":"m","value":2,"time":1}"#.to_owned(),
    ];
    let report = report(&lines);
    let values: Vec<f64> = report
        .loose_metrics()
        .iter()
        .map(|metric| metric.value)
        .collect();
    assert_eq!((values, report.skipped()), (vec![2.0], 1));
}

#[test]
fn newer_process_line_that_does_not_parse() {
    let lines = [
        r#"{"type":"process","version":2,"origin":"n","time":0}"#.to_owned(),
        start("n.1", None, "future"),
    ];
    let report = report(&lines);
    assert_eq!((report.len(), report.skipped()), (0, 2));
}

#[test]
fn parent_loop_makes_roots() {
    let lines = [
        start("a.1", Some("a.1"), "itself"),
        start("a.2", Some("a.3"), "first"),
        start("a.3", Some("a.2"), "second"),
    ];
    let report = report(&lines);
    assert_eq!(roots(&report), ["a.1", "a.2"]);
}

#[test]
fn update_without_progress_keeps_it() {
    let lines = [
        start("a.1", None, "train"),
        r#"{"type":"task_update","task":"a.1","done":2,"total":4,"message":"warming up","time":1}"#
            .to_owned(),
        r#"{"type":"task_update","task":"a.1","attributes":{"best":3},"time":2}"#.to_owned(),
    ];
    let report = report(&lines);
    let train = report.get("a.1").unwrap();
    let progress = (train.done, train.total, train.message.as_deref());
    assert_eq!(progress, (2, Some(4), Some("warming up")));
    assert_eq!(train.attributes.get("best"), Some(&Value::U64(3)));
}

#[test]
fn torn_line_is_skipped() {
    let torn = r#"{"type":"task_start","task":"a.2","na"#;
    let report = report(&[start("a.1", None, "whole"), torn.to_owned()]);
    assert_eq!((report.len(), report.skipped()), (1, 1));
    assert_eq!(report.skipped_newer(), 0);
}

#[test]
fn child_process_under_parent_task() {
    let child_first = [
        process("c", Some("p.2")),
        start("c.1", None, "export"),
        start("c.2", Some("c.1"), "write"),
        process("p", None),
        start("p.1", None, "train"),
        start("p.2", Some("p.1"), "spawn"),
    ];
    let report = report(&child_first);
    assert_eq!(roots(&report), ["p.1"]);
    assert_eq!(report.get("p.2").unwrap().children, ["c.1"]);
    let parent = |id| report.get(id).and_then(|task| task.parent.as_deref());
    assert_eq!((parent("c.1"), parent("c.2")), (Some("p.2"), Some("c.1")));
}

#[test]
fn linked_as_lines_arrive() {
    let mut report = Report::new();
    report.push(&process("c", Some("p.1")));
    report.push(&start("c.1", None, "export"));
    assert_eq!(roots(&report), ["c.1"]);
    report.push(&process("p", None));
    report.push(&start("p.1", None, "train"));
    assert_eq!(roots(&report), ["p.1"]);
    assert_eq!(report.get("p.1").unwrap().children, ["c.1"]);
}

#[test]
fn missing_parent_makes_a_root() {
    let report = report(&[process("c", Some("gone.7")), start("c.1", None, "orphan")]);
    assert_eq!(roots(&report), ["c.1"]);
    assert_eq!(
        report.get("c.1").and_then(|task| task.parent.as_deref()),
        None
    );
}

#[test]
fn display() {
    let lines = [
        process("a", None),
        r#"{"type":"task_start","task":"a.1","name":"import","attributes":{"database":"analytics","options":{"batch":500}},"time":0}"#.to_owned(),
        start("a.2", Some("a.1"), "file"),
        r#"{"type":"metric","task":"a.2","name":"rows_per_second","value":48000,"time":0.5}"#.to_owned(),
        r#"{"type":"metric","task":"a.2","name":"rows_per_second","value":52000,"time":0.6}"#.to_owned(),
        r#"{"type":"event","task":"a.2","name":"skipped_row","attributes":{"line":18},"time":0.7}"#.to_owned(),
        end("a.2", 1.0),
        r#"{"type":"metric","task":"a.1","name":"error_rate","value":0.01,"better":"lower","time":1.1}"#.to_owned(),
        r#"{"type":"output","task":"a.1","name":"table","value":"analytics.users","time":1.2}"#.to_owned(),
        end("a.1", 2.0),
    ];
    let text = report(&lines).to_string();
    let expected = "\
import database=analytics options={…}  ✓ 2.00s
│ = error_rate=0.01 ↓
│ → table analytics.users
└─ file  ✓ 1.00s
     ~ rows_per_second: 2 values, 48000 → 52000
     ! skipped_row line=18
";
    assert_eq!(text, expected);
}

#[test]
fn display_keeps_one_line_per_record() {
    let lines = [
        start("a.1", None, "run"),
        r#"{"type":"output","task":"a.1","name":"log","value":"one\ntwo","time":1}"#.to_owned(),
        r#"{"type":"output","task":"a.1","name":"empty","value":"","time":1}"#.to_owned(),
    ];
    let text = report(&lines).to_string();
    let expected = "run  running\n  → log one⏎two\n  → empty \"\"\n";
    assert_eq!(text, expected);
}

#[test]
fn output_without_value_is_null() {
    let line = r#"{"type":"output","task":"a.1","name":"done","time":1}"#;
    let report = report(&[start("a.1", None, "run"), line.to_owned()]);
    let outputs = &report.get("a.1").unwrap().outputs;
    assert_eq!(
        (outputs[0].value.clone(), report.skipped()),
        (Value::Null, 0)
    );
}

#[test]
fn display_folds_many_children() {
    let mut lines = vec![start("a.0", None, "autotune")];
    for index in 1..=12 {
        let id = format!("a.{index}");
        lines.push(start(&id, Some("a.0"), &format!("candidate-{index}")));
    }
    let text = report(&lines).to_string();
    assert!(text.contains("├─ candidate-3 "), "{text}");
    assert!(!text.contains("candidate-4 "), "{text}");
    assert!(text.contains("├─ … 6 more"), "{text}");
    assert!(text.contains("└─ candidate-12 "), "{text}");
}

#[test]
fn a_line_cut_inside_a_character_is_skipped() {
    let cut = "{\"type\":\"task_start\",\"task\":\"a.2\",\"name\":\"é".as_bytes();
    let mut bytes = cut[..cut.len() - 1].to_vec();
    bytes.push(b'\n');
    bytes.extend_from_slice(start("a.1", None, "whole").as_bytes());

    let report = Report::from_reader(bytes.as_slice()).unwrap();

    assert_eq!((roots(&report), report.skipped()), (vec!["a.1"], 1));
}

/// The lines of a task whose children `a.1` to `a.<count>` ended, those in `failing` with a
/// failure.
fn with_children(count: u64, failing: impl Fn(u64) -> bool) -> Vec<String> {
    let mut lines = vec![start("a.0", None, "job")];
    for index in 1..=count {
        let id = format!("a.{index}");
        lines.push(start(&id, Some("a.0"), &format!("shard-{index}")));
        lines.push(match failing(index) {
            true => failure(&id),
            false => end(&id, 1.0),
        });
    }
    lines
}

fn failure(id: &str) -> String {
    format!(
        r#"{{"type":"task_end","task":"{id}","outcome":"failed","reason":"disk full","time":1}}"#
    )
}

#[test]
fn display_shows_the_child_that_failed_among_those_it_folds() {
    let lines = with_children(20, |index| index == 10);

    let text = report(&lines).to_string();

    let expected = "\
job  running
├─ shard-1  ✓ 1.00s
├─ shard-2  ✓ 1.00s
├─ shard-3  ✓ 1.00s
├─ … 13 more
├─ shard-10  ✗ 1.00s (disk full)
├─ shard-18  ✓ 1.00s
├─ shard-19  ✓ 1.00s
└─ shard-20  ✓ 1.00s
";
    assert_eq!(text, expected);
}

#[test]
fn display_shows_a_folded_child_with_a_failure_under_it() {
    let mut lines = with_children(20, |_| false);
    lines.push(start("b.1", Some("a.10"), "write"));
    lines.push(failure("b.1"));

    let text = report(&lines).to_string();

    assert!(
        text.contains("├─ shard-10  ✓ 1.00s\n│  └─ write  ✗"),
        "{text}"
    );
}

#[test]
fn display_counts_the_failures_it_folds() {
    let lines = with_children(100, |index| index % 2 == 0);

    let text = report(&lines).to_string();

    assert!(text.contains("├─ … 86 more, 39 with failures\n"), "{text}");
}

#[test]
fn an_attribute_nested_as_deep_as_the_format_allows_is_read() {
    let nested = format!("{}1{}", "[".repeat(125), "]".repeat(125));
    let line = format!(
        r#"{{"type":"event","origin":"a","name":"deep","attributes":{{"k":{nested}}},"time":0}}"#
    );

    let report = report(&[line]);

    assert_eq!((report.loose_events().len(), report.skipped()), (1, 0));
}
