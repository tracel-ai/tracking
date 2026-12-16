//! Tests of reading reports.

use tracking_jsonl::Report;
use tracking_jsonl::format::{Better, Line, Outcome};

fn start(id: &str, parent: Option<&str>, name: &str) -> String {
    match parent {
        Some(parent) => {
            format!(
                r#"{{"type":"start","id":"{id}","parent":"{parent}","name":"{name}","time":0}}"#
            )
        }
        None => format!(r#"{{"type":"start","id":"{id}","name":"{name}","time":0}}"#),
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
    format!(r#"{{"type":"end","id":"{id}","outcome":"succeeded","time":{time}}}"#)
}

#[test]
fn round_trip() {
    let lines = [
        process("a", Some("p.1")),
        start("a.1", None, "train"),
        r#"{"type":"start","id":"a.2","parent":"a.1","name":"matmul","kind":"measure","fields":{"size":4096,"dtype":"f16","warm":true,"scale":-1,"ratio":0.5},"time":1}"#.to_owned(),
        r#"{"type":"progress","id":"a.1","done":3,"total":10,"time":1.5}"#.to_owned(),
        r#"{"type":"metric","task":"a.1","name":"tflops","value":41.5,"unit":"TFLOP/s","better":"higher","time":2}"#.to_owned(),
        r#"{"type":"point","task":"a.1","series":"loss","step":4,"value":0.25,"time":2.5}"#.to_owned(),
        r#"{"type":"artifact","path":"model.bin","time":2.75}"#.to_owned(),
        r#"{"type":"end","id":"a.1","outcome":"failed","reason":"out of memory","time":3}"#.to_owned(),
    ];
    for text in &lines {
        let line = Line::parse(text).unwrap();
        let written = line.to_string();
        assert_eq!(Line::parse(&written).unwrap(), line, "{text}");
    }
    let report = Report::parse(&lines.join("\n"));
    let train = report.get("a.1").unwrap();
    assert_eq!(
        train.progress.as_ref().map(|progress| progress.done),
        Some(3)
    );
    assert_eq!(
        train.metric("tflops").and_then(|metric| metric.better),
        Some(Better::Higher)
    );
    assert_eq!(train.points[0].step, Some(4));
    assert_eq!(train.duration(), Some(3.0));
    let end = train.end.as_ref().unwrap();
    assert_eq!(
        (end.outcome, end.reason.as_deref()),
        (Outcome::Failed, Some("out of memory"))
    );
    assert_eq!(report.artifacts()[0].path, "model.bin");
    let matmul = report.get("a.2").unwrap();
    let fields: Vec<String> = matmul
        .fields
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    assert_eq!(
        fields,
        [
            "dtype=f16",
            "ratio=0.5",
            "scale=-1",
            "size=4096",
            "warm=true"
        ]
    );
}

#[test]
fn unknown_types_and_values() {
    let unknown_type = r#"{"type":"histogram","id":"a.1","buckets":[1,2]}"#;
    let unknown_key = r#"{"type":"start","id":"a.1","name":"train","time":0,"colour":"red"}"#;
    let unknown_outcome = r#"{"type":"end","id":"a.1","outcome":"skipped","time":1}"#;
    assert_eq!(Line::parse(unknown_type).unwrap(), Line::Unknown);
    let report = Report::parse(&[unknown_type, unknown_key, unknown_outcome].join("\n"));
    let train = report.get("a.1").unwrap();
    assert_eq!(train.name, "train");
    assert_eq!(
        train.end.as_ref().map(|end| end.outcome),
        Some(Outcome::Unknown)
    );
    assert_eq!(report.skipped(), 0);
}

#[test]
fn torn_line_is_skipped() {
    let torn = r#"{"type":"start","id":"a.2","na"#;
    let report = Report::parse(&[start("a.1", None, "whole"), torn.to_owned()].join("\n"));
    assert_eq!(report.len(), 1);
    assert_eq!(report.skipped(), 1);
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
    let report = Report::parse(&child_first.join("\n"));
    let roots: Vec<&str> = report.roots().map(|task| task.id.as_str()).collect();
    assert_eq!(roots, ["p.1"]);
    assert_eq!(report.get("p.2").unwrap().children, ["c.1"]);
    assert_eq!(
        report.get("c.1").and_then(|task| task.parent.as_deref()),
        Some("p.2")
    );
    assert_eq!(
        report.get("c.2").and_then(|task| task.parent.as_deref()),
        Some("c.1")
    );
}

#[test]
fn linked_as_lines_arrive() {
    let mut report = Report::new();
    report.push(&process("c", Some("p.1")));
    report.push(&start("c.1", None, "export"));
    let roots: Vec<&str> = report.roots().map(|task| task.id.as_str()).collect();
    assert_eq!(roots, ["c.1"]);
    report.push(&process("p", None));
    report.push(&start("p.1", None, "train"));
    let roots: Vec<&str> = report.roots().map(|task| task.id.as_str()).collect();
    assert_eq!(roots, ["p.1"]);
    assert_eq!(report.get("p.1").unwrap().children, ["c.1"]);
}

#[test]
fn missing_parent_makes_a_root() {
    let lines = [process("c", Some("gone.7")), start("c.1", None, "orphan")];
    let report = Report::parse(&lines.join("\n"));
    let roots: Vec<&str> = report.roots().map(|task| task.id.as_str()).collect();
    assert_eq!(roots, ["c.1"]);
    assert_eq!(
        report.get("c.1").and_then(|task| task.parent.as_deref()),
        None
    );
}

#[test]
fn display() {
    let lines = [
        process("a", None),
        start("a.1", None, "train"),
        start("a.2", Some("a.1"), "epoch"),
        r#"{"type":"point","task":"a.2","series":"loss","step":0,"value":0.9,"time":0.5}"#.to_owned(),
        r#"{"type":"point","task":"a.2","series":"loss","step":1,"value":0.4,"time":0.6}"#.to_owned(),
        end("a.2", 1.0),
        r#"{"type":"metric","task":"a.1","name":"accuracy","value":0.91,"better":"higher","time":1.1}"#.to_owned(),
        end("a.1", 2.0),
    ];
    let text = Report::parse(&lines.join("\n")).to_string();
    let expected = "\
train  ✓ 2.00s
│ = accuracy 0.91 (higher is better)
└─ epoch  ✓ 1.00s
     ~ loss: 2 points, 0.9 → 0.4, steps 0 → 1
";
    assert_eq!(text, expected);
}

#[test]
fn display_folds_many_children() {
    let mut lines = vec![start("a.0", None, "autotune")];
    for index in 1..=12 {
        lines.push(start(
            &format!("a.{index}"),
            Some("a.0"),
            &format!("candidate-{index}"),
        ));
    }
    let text = Report::parse(&lines.join("\n")).to_string();
    assert!(text.contains("├─ candidate-3 "), "{text}");
    assert!(!text.contains("candidate-4 "), "{text}");
    assert!(text.contains("├─ … 6 more"), "{text}");
    assert!(text.contains("└─ candidate-12 "), "{text}");
}
