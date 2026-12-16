//! A data import shown in the terminal: each file is downloaded, parsed and written.
//!
//! ```text
//! cargo run -p tracking-term --example import
//! ```

use std::thread;
use std::time::{Duration, Instant};
use tracking_term::TerminalSubscriber;

const FILES: [&str; 3] = ["users.csv", "orders.csv", "events.csv"];
const SIZE: u64 = 48 * 1024 * 1024;
const ROWS: u64 = 12_000;

fn main() {
    tracking::set_global_subscriber(TerminalSubscriber::stderr()).unwrap();

    let options = tracking::attrs! { batch: 500, upsert: true };
    let _import = tracking::task!("import", database = "analytics", options)
        .total(FILES.len() as u64)
        .entered();
    for file in FILES {
        import(file);
        tracking::inc(1);
    }
    tracking::output("tables", FILES.map(|file| file.trim_end_matches(".csv"))).record();
}

#[tracking::instrument(name = "file", attrs(name))]
fn import(name: &str) {
    download(name);
    let rows = parse(name);
    write(rows);
}

#[tracking::instrument(attrs(url = format!("https://data.example.com/{name}")), total = SIZE, unit = "B")]
fn download(name: &str) {
    let chunk = SIZE / 32;
    for _ in 0..32 {
        thread::sleep(Duration::from_millis(15));
        tracking::inc(chunk);
    }
    tracking::metric("speed").unit("MB/s").record(105.0);
}

#[tracking::instrument(total = ROWS, unit = "rows")]
fn parse(name: &str) -> u64 {
    let mut skipped = 0;
    for row in (0..ROWS).step_by(400) {
        thread::sleep(Duration::from_millis(10));
        if name == "orders.csv" && row == 4000 {
            tracking::event("skipped_row")
                .attr("line", row)
                .attr("reason", "bad date")
                .record();
            skipped += 1;
        }
        tracking::inc(400);
    }
    ROWS - skipped
}

#[tracking::instrument(attrs(rows), ret(metric = "rows_per_second", higher_is_better))]
fn write(rows: u64) -> f64 {
    let start = Instant::now();
    thread::sleep(Duration::from_millis(250));
    rows as f64 / start.elapsed().as_secs_f64()
}
