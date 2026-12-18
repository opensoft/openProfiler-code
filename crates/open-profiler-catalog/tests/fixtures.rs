mod support;

use opensoft_open_profiler_catalog::Query;
use support::*;

#[test]
fn output_guard_has_a_positive_and_negative_control() {
    let c = catalog("red");
    let page = c
        .page(&actor(), || Ok(grant("red")), Query::default(), 100)
        .unwrap();
    // The private fixture must actually contain the marker for the
    // absence check on the public response to mean anything.
    assert!(serde_json::to_string(&document("red"))
        .unwrap()
        .contains(HIDDEN));
    assert!(!serde_json::to_string(&page).unwrap().contains(HIDDEN));
}
