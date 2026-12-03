//! A training loop shown in the terminal.
//!
//! ```text
//! cargo run -p tally-term --example training
//! ```

use std::thread;
use std::time::Duration;
use tally_term::TerminalSubscriber;

fn main() {
    tally::set_global_subscriber(TerminalSubscriber::stderr()).unwrap();

    let (epochs, batches) = (4, 50);
    let train = tally::task!("train", model = "resnet18")
        .total(epochs)
        .entered();
    for epoch in 0..epochs {
        let current = tally::task!("epoch", index = epoch)
            .total(batches)
            .entered();
        for batch in 0..batches {
            thread::sleep(Duration::from_millis(20));
            let step = epoch * batches + batch;
            let loss = 2.0 / (1.0 + step as f64 / 25.0);
            tally::point("loss").step(step).record(loss);
            current.inc(1);
        }
        let _eval = tally::task("eval").entered();
        thread::sleep(Duration::from_millis(300));
        let accuracy = 0.6 + 0.08 * epoch as f64;
        tally::metric("accuracy")
            .higher_is_better()
            .record(accuracy);
        train.inc(1);
    }
}
