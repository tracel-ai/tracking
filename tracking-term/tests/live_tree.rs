//! A host that reads the report of a job, which runs a child process, and draws both.

use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex, PoisonError};
use tracking_jsonl::JsonlSubscriber;
use tracking_term::LiveTree;

const CHILD_REPORT_ENV: &str = "LIVE_TREE_TEST_CHILD_REPORT";
const THIS_TEST: &str = "the_tasks_of_a_child_process_are_printed_under_the_task_that_started_it";

#[derive(Clone, Default)]
struct Written(Arc<Mutex<Vec<u8>>>);

impl Write for Written {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut written = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        written.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Written {
    fn text(&self) -> String {
        let written = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(&written).into_owned()
    }
}

fn run_as_child(report: &Path) {
    let (jsonl, guard) = JsonlSubscriber::append(report).unwrap();
    tracking::with_subscriber(jsonl, || {
        let _upload = tracking::task("upload").entered();
        tracking::task("compress").start();
    });
    drop(guard);
}

fn run_job(report: &Path) {
    let (jsonl, guard) = JsonlSubscriber::builder()
        .flush_manually()
        .append(report)
        .unwrap();
    tracking::with_subscriber(jsonl, || {
        let release = tracking::task("release").entered();
        guard.flush().unwrap();
        let mut child = Command::new(env::current_exe().unwrap());
        child.args(["--exact", THIS_TEST, "--test-threads=1"]);
        child.env(CHILD_REPORT_ENV, report);
        release.propagate(&mut child);
        assert!(child.status().unwrap().success());
    });
    drop(guard);
}

#[test]
fn the_tasks_of_a_child_process_are_printed_under_the_task_that_started_it() {
    if let Ok(report) = env::var(CHILD_REPORT_ENV) {
        run_as_child(Path::new(&report));
        return;
    }
    let report = env::temp_dir().join(format!("tracking-term-live-{}.jsonl", std::process::id()));
    let _ = fs::remove_file(&report);
    run_job(&report);
    let out = Written::default();
    let tree = LiveTree::new(out.clone(), false);

    for line in fs::read_to_string(&report).unwrap().lines() {
        tree.push("report", line);
    }

    let _ = fs::remove_file(&report);
    let text = out.text();
    let names: Vec<&str> = text
        .lines()
        .map(|line| line.split("  ✓").next().unwrap_or(line))
        .collect();
    assert_eq!(names, ["release", "└─ upload", "   └─ compress"]);
}
