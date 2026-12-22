//! D-090, point 7: the algorithms of the fit commands that the table of the kernel lacks. The commands call the
//! crates of the kernel directly, so a manifest does not cover these; each one is here with the reason, and a
//! new one fails the test.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;

use fid_fit_cmd::command_defs;

const TRUST: &str = "a setting beside the fit parameters: the trust region";
const SIDE: &str = "settings beside the fit parameters: the side of the material and the tolerances";

const NOT_IN_THE_TABLE: [(&str, &str); 15] = [
    ("fit.circle2.mi@1.0.0", TRUST),
    ("fit.curve2d.mz@1.0.0", "the nominal curve"),
    ("fit.polyline.ls@1.0.0", "the number of vertices"),
    ("fit.spline.ls@1.0.0", "degree, knots and smoothing"),
    ("fit.cylinder.mi@1.0.0", TRUST),
    ("fit.cylinder.tan_l1@1.0.0", SIDE),
    ("fit.cylinder.tan_l2@1.0.0", SIDE),
    ("fit.cylinder.tan_minimax@1.0.0", SIDE),
    ("fit.line2.tan_l1@1.0.0", SIDE),
    ("fit.line2.tan_l2@1.0.0", SIDE),
    ("fit.line2.tan_minimax@1.0.0", SIDE),
    ("fit.plane.tan_l1@1.0.0", SIDE),
    ("fit.plane.tan_l2@1.0.0", SIDE),
    ("fit.plane.tan_minimax@1.0.0", SIDE),
    ("fit.sphere.mi@1.0.0", TRUST),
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
    assert!(inside > 20);
}
