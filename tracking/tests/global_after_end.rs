//! A global subscriber after a task reporting to it ended. It is set once per process, so this
//! binary holds this one test.

use tracking::record::Record;
use tracking::subscriber::Capture;

#[test]
fn a_global_subscriber_receives_the_tasks_started_after_one_ended() {
    let capture = Capture::new();
    tracking::set_global_subscriber(capture.clone()).unwrap();

    drop(tracking::task("first").start());
    let _second = tracking::task("second").start();

    let started: Vec<String> = capture
        .records()
        .iter()
        .filter_map(|record| match record {
            Record::TaskStart(view) => Some(view.name().to_owned()),
            _ => None,
        })
        .collect();
    assert_eq!(started, ["first", "second"]);
}
