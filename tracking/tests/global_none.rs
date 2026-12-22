//! Installing `None` as the global subscriber leaves reporting off.

use tracking::subscriber::Capture;

#[test]
fn attributes_are_not_evaluated_when_none_is_installed() {
    let mut evaluated = false;
    tracking::set_global_subscriber(None::<Capture>).unwrap();

    let _task = tracking::task!(
        "load",
        size = {
            evaluated = true;
            1
        }
    );

    assert!(!evaluated);
}
