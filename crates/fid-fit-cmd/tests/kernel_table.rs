//! D-090, point 7: the algorithms of the fit commands that the table of the kernel lacks. The commands call the
//! crates of the kernel directly, so a manifest does not cover these; each one is here with the reason, and a
//! new one fails the test.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use fid_fit_cmd::command_defs;

const NOT_IN_THE_TABLE: [(&str, &str); 3] = [
    ("fit.curve2d.mz@1.0.0", "a setting beside the fit parameters: the nominal curve"),
    ("fit.polyline.ls@1.0.0", "a setting beside the fit parameters: the number of vertices"),
    ("fit.spline.ls@1.0.0", "settings beside the fit parameters: degree, knots and smoothing"),
];

#[test]
fn every_algorithm_outside_the_table_is_named() {
    let table: BTreeSet<String> = fid_kernel::table().unwrap().ids().iter().map(ToString::to_string).collect();
    let mut outside = BTreeSet::new();
    let mut inside = 0;
    for d in command_defs().unwrap() {
        for id in d.algorithms.iter().map(ToString::to_string) {
            if table.contains(&id) {
                inside += 1;
            } else if id.starts_with("fit.") {
                outside.insert(id);
            }
        }
    }
    let named: BTreeSet<String> = NOT_IN_THE_TABLE.iter().map(|(id, _)| (*id).to_string()).collect();
    assert_eq!(outside, named);
    assert!(inside > 35);
}
