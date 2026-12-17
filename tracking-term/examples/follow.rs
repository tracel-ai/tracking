//! Replays a report in the terminal as if its job were running, with a line of output between
//! each few lines.
//!
//! ```text
//! TRACKING_REPORT=report.jsonl cargo run -p tracking-jsonl --example job
//! cargo run -p tracking-term --example follow report.jsonl
//! ```

use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::process::ExitCode;
use std::thread;
use std::time::Duration;
use tracking_term::LiveTree;

fn main() -> ExitCode {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: follow <report.jsonl>");
        return ExitCode::FAILURE;
    };
    match replay(&path) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{path}: {error}");
            ExitCode::FAILURE
        }
    }
}

fn replay(path: &str) -> io::Result<()> {
    let tree = LiveTree::stderr();
    let lines = BufReader::new(File::open(path)?).lines();
    for (number, line) in lines.enumerate() {
        tree.push("report", &line?);
        if number % 4 == 0 {
            tree.print_stdout(format!("output of line {number}").as_bytes());
        }
        if number % 4 == 3 {
            tree.print_stdout(b"\n");
        }
        thread::sleep(Duration::from_millis(60));
    }
    Ok(())
}
