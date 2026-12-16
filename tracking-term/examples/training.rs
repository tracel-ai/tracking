//! A training loop shown in the terminal.
//!
//! ```text
//! cargo run -p tracking-term --example training
//! ```

use std::thread;
use std::time::Duration;
use tracking::IteratorExt;
use tracking_term::TerminalSubscriber;

fn main() {
    tracking::set_global_subscriber(TerminalSubscriber::stderr()).unwrap();

    let train = tracking::task!("train", model = "resnet18");
    for epoch in (0..4).track_with(train) {
        train_epoch(epoch, 50);
        evaluate(epoch);
    }
}

#[tracking::instrument(name = "epoch", fields(index = epoch), total = batches)]
fn train_epoch(epoch: u64, batches: u64) {
    for batch in 0..batches {
        thread::sleep(Duration::from_millis(20));
        let step = epoch * batches + batch;
        let loss = 2.0 / (1.0 + step as f64 / 25.0);
        tracking::point("loss").step(step).record(loss);
        tracking::inc(1);
    }
}

#[tracking::instrument(fields(epoch), ret(metric = "accuracy", higher_is_better))]
fn evaluate(epoch: u64) -> f64 {
    thread::sleep(Duration::from_millis(300));
    0.6 + 0.08 * epoch as f64
}
