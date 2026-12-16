//! A fake release: a build for two targets on two threads, test suites, packaging, a
//! smoke benchmark, and an upload run in a child process whose tasks nest under the task
//! that started it.
//!
//! ```text
//! cargo run -p tracking-jsonl --example job
//! TRACKING_REPORT=report.jsonl cargo run -p tracking-jsonl --example job
//! cargo run -p tracking-jsonl --example print report.jsonl
//! ```
//!
//! Set `TRACKING_DEMO_SPEED=10` to run it ten times faster.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use std::{env, fs, io, thread};
use tracking_jsonl::JsonlSubscriber;
use tracking_term::TerminalSubscriber;

const CHILD_ARG: &str = "--upload";
const VERSION: &str = "1.4.0";
const CRATES: u64 = 40;
const SUITES: [(&str, u64); 3] = [("unit", 120), ("integration", 24), ("e2e", 6)];
const ARCHIVE_SIZE: u64 = 18 * 1024 * 1024;

fn main() -> io::Result<()> {
    let archive = upload_arg();
    let (jsonl, _guard) = JsonlSubscriber::from_env()?.unzip();
    // Only the parent draws in the terminal.
    let terminal = archive.is_none().then(TerminalSubscriber::stderr);
    tracking::set_global_subscriber((terminal, jsonl)).unwrap();

    match archive {
        Some(archive) => {
            push("primary", &archive).map_err(io::Error::other)?;
            let _ = push("backup", &archive);
            Ok(())
        }
        None => release(),
    }
}

fn release() -> io::Result<()> {
    let _release = tracking::task!("release", version = VERSION).entered();
    build_all();
    test_all();
    let archive = package()?;
    smoke_bench();
    upload(&archive)
}

fn build_all() {
    let targets = ["x86_64-linux", "aarch64-linux"];
    let build = tracking::task("build").total(targets.len() as u64).start();
    thread::scope(|scope| {
        for target in targets {
            let build = build.clone();
            scope.spawn(move || {
                build.in_scope(|| compile(target));
                build.inc(1);
            });
        }
    });
}

#[tracking::instrument(attrs(target), total = CRATES, unit = "crates", ret(output = "binary"))]
fn compile(target: &str) -> String {
    for index in 1..=CRATES {
        tracking::set_message(format!("crate {index} of {CRATES}"));
        pause(40);
        tracking::inc(1);
    }
    tracking::set_message("");
    format!("target/{target}/release/app")
}

#[tracking::instrument(name = "test", total = SUITES.len())]
fn test_all() {
    for (suite, cases) in SUITES {
        run_suite(suite, cases);
        tracking::inc(1);
    }
}

#[tracking::instrument(name = "suite", attrs(name = suite), total = cases)]
fn run_suite(suite: &str, cases: u64) {
    for case in 0..cases {
        pause(1200 / cases);
        if suite == "e2e" && case == 3 {
            let retry = tracking::event("retry").attr("case", "login_flow");
            retry.attr("reason", "timed out").record();
            pause(200);
        }
        tracking::inc(1);
    }
}

#[tracking::instrument(attrs(format = "tar.gz"), ret(output = "archive"))]
fn package() -> io::Result<PathBuf> {
    pause(400);
    let path = env::temp_dir().join(format!("app-{VERSION}.tar.gz"));
    fs::write(&path, b"not a real archive")?;
    Ok(path)
}

#[tracking::instrument(name = "smoke-bench", attrs(requests = 200))]
fn smoke_bench() {
    pause(800);
    tracking::metric("p99_latency")
        .unit("ms")
        .lower_is_better()
        .record(41.0);
    tracking::metric("throughput")
        .unit("req/s")
        .higher_is_better()
        .record(2350.0);
}

fn upload(archive: &Path) -> io::Result<()> {
    let upload = tracking::task("upload").entered();
    let mut command = Command::new(env::current_exe()?);
    command.arg(CHILD_ARG).arg(archive);
    upload.propagate(&mut command);
    let status = command.status()?;
    if !status.success() {
        upload.fail(format!("child exited with {status}"));
    }
    Ok(())
}

#[tracking::instrument(attrs(registry), total = ARCHIVE_SIZE, unit = "B", ret(output = "url"))]
fn push(registry: &str, archive: &Path) -> Result<String, String> {
    let chunk = ARCHIVE_SIZE / 16;
    for index in 0..16 {
        pause(60);
        if registry == "backup" && index == 5 {
            return Err("connection reset".to_owned());
        }
        tracking::inc(chunk);
    }
    let name = archive.file_name().unwrap_or_default().to_string_lossy();
    Ok(format!("https://{registry}.example.com/releases/{name}"))
}

/// The archive to upload, when this process is the child that uploads it.
fn upload_arg() -> Option<PathBuf> {
    let mut args = env::args_os().skip_while(|arg| arg != CHILD_ARG);
    args.next()?;
    args.next().map(PathBuf::from)
}

fn pause(millis: u64) {
    let speed = env::var("TRACKING_DEMO_SPEED")
        .ok()
        .and_then(|speed| speed.parse().ok());
    let speed: u64 = speed.filter(|&speed| speed > 0).unwrap_or(1);
    thread::sleep(Duration::from_millis(millis / speed));
}
