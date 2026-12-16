//! Prints a report.
//!
//! ```text
//! cargo run -p tracking-jsonl --example print report.jsonl
//! ```

use std::process::ExitCode;
use tracking_jsonl::Report;

fn main() -> ExitCode {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: print <report.jsonl>");
        return ExitCode::FAILURE;
    };
    let report = match Report::read(&path) {
        Ok(report) => report,
        Err(error) => {
            eprintln!("{path}: {error}");
            return ExitCode::FAILURE;
        }
    };
    print!("{report}");
    if report.skipped() > 0 {
        eprintln!("skipped {} invalid lines", report.skipped());
    }
    ExitCode::SUCCESS
}
