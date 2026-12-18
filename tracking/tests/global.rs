//! A global subscriber set after the program started reporting. It is set once per process,
//! so this binary holds this one test.

use tracking::record::Record;
use tracking::subscriber::Capture;

#[test]
fn a_global_subscriber_receives_the_tasks_started_after_it_is_set() {
    let early = tracking::task("early").start();
    let capture = Capture::new();

    tracking::set_global_subscriber(capture.clone()).unwrap();
    let _late = tracking::task("late").entered();
    tracking::metric("rows").record(1.0);

    let records: Vec<String> = capture
        .records()
        .iter()
        .map(|record| match record {
            Record::TaskStart(view) => format!("start {}", view.name()),
            Record::Metric(metric) => format!("metric {}", metric.name()),
            _ => "other".to_owned(),
        })
        .collect();
    assert_eq!(
        (early.is_disabled(), records),
        (
            true,
            vec!["start late".to_owned(), "metric rows".to_owned()]
        )
    );
}
