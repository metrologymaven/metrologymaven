//! GEO.CAD.TOPO.VALID on sound and on crossed outlines at many placements: turning a body
//! changes the rounding of its derived pcurves, never the defects reported.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/outline.rs"]
mod outline;
#[path = "common/solids.rs"]
mod solids;

use std::f64::consts::{FRAC_PI_2, FRAC_PI_6};

use fid_geo_cad::{validate, Body, Defect, DEFAULT_VALID_TOL_M};
use outline::{outline, slit_outline};
use solids::{turns, Place, Shape, IDENTITY, SKEW};

fn places(n: usize) -> impl Iterator<Item = Place> {
    [IDENTITY, SKEW].into_iter().chain(turns(n))
}

/// No defect at any of 102 placements.
#[test]
fn sound_solids_have_no_defects() {
    let shapes = [
        Shape::Box(40.0, 25.0, 10.0),
        Shape::Plate(60.0, 40.0, 8.0, 22.0, 17.0, 6.0),
        Shape::Fillet4(50.0, 30.0, 12.0, 4.0, false),
        Shape::Cylinder(12.5, 30.0),
        Shape::Cone(15.0, 6.0, 20.0),
        Shape::Cone(9.0, 0.0, 14.0),
        Shape::Sphere(17.0),
        Shape::Round(20.0, 14.0, 9.0, 3.0),
        Shape::HalfCone(5.0, 9.0),
        // Seams through a pole.
        Shape::Ball(17.0, FRAC_PI_2, 0.0),
        Shape::Pin(5.0, 12.0, FRAC_PI_6, 0.0),
        Shape::Slit(17.0, -2.0, 2.0),
        Shape::SlitCone(5.0, 13.0, 0.9, 0.4),
        Shape::SlitCone(5.0, 13.0, FRAC_PI_2, 0.4),
        Shape::SlitPin(5.0, 12.0, 0.0, 0.7, false),
        Shape::SlitPin(5.0, 12.0, FRAC_PI_6, 0.7, true),
    ];
    let mut bad = Vec::new();
    for shape in shapes {
        for at in places(100) {
            let r = validate(&shape.body(at).unwrap().body, DEFAULT_VALID_TOL_M, None).unwrap();
            if !r.defects.is_empty() {
                bad.push(format!("{shape:?} {at:?}: {:?}", r.defects));
            }
        }
    }
    assert!(bad.is_empty(), "{} bodies, first {}", bad.len(), bad[0]);
}

fn crossings(pts: &[[f64; 2]], at: Place) -> usize {
    crossed(&outline(pts, at))
}

fn crossed(body: &Body) -> usize {
    let r = validate(body, DEFAULT_VALID_TOL_M, None).unwrap();
    r.defects.iter().filter(|d| matches!(d, Defect::SelfIntersectingLoop { .. })).count()
}

/// Two sides that run `over` mm past the corner they should meet in, joined by a short edge.
fn overrun(over: f64) -> [[f64; 2]; 5] {
    [[-over, 0.0], [40.0, 0.0], [40.0, 30.0], [0.0, 30.0], [0.0, -over]]
}

#[test]
fn real_crossings_are_found_at_every_placement() {
    let bow_tie = [[0.0, 0.0], [40.0, 30.0], [40.0, 0.0], [0.0, 30.0]];
    // Out along a side and back over part of it.
    let retraced = [[0.0, 0.0], [40.0, 0.0], [25.0, 0.0], [25.0, 30.0], [0.0, 30.0]];
    for at in places(100) {
        assert_eq!(crossings(&bow_tie, at), 1, "{at:?}");
        // Ten times the tolerance is a crossing, a tenth of it is a corner.
        assert_eq!(crossings(&overrun(1e-3), at), 1, "{at:?}");
        assert_eq!(crossings(&overrun(1e-5), at), 0, "{at:?}");
    }
    // Turned, the two sides are no longer collinear to the last bit.
    assert_eq!(crossings(&retraced, IDENTITY), 1);
}

/// A slit may touch what hangs on it, and nothing else of the loop. Where it only touches in one
/// point, the exact predicates find that where rounding leaves the point in place: unturned.
#[test]
fn slits_that_touch_the_outline_are_found() {
    let square = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
    let with = |more: &[[f64; 2]]| square.iter().chain(more).copied().collect::<Vec<_>>();
    // Vertices, their order and whether the loop crosses or touches itself.
    type Case = (&'static str, Vec<[f64; 2]>, Vec<usize>, usize);
    let cases: Vec<Case> = vec![
        ("a slit", with(&[[5.0, 0.0], [5.0, 6.0]]), vec![0, 4, 5, 4, 1, 2, 3], 0),
        ("in two parts", with(&[[5.0, 0.0], [5.0, 3.0], [5.0, 6.0]]), vec![0, 4, 5, 6, 5, 4, 1, 2, 3], 0),
        ("a fork", with(&[[5.0, 0.0], [5.0, 3.0], [3.0, 6.0], [7.0, 6.0]]), vec![0, 4, 5, 6, 5, 7, 5, 4, 1, 2, 3], 0),
        ("from a corner", with(&[[4.0, 5.0]]), vec![0, 4, 0, 1, 2, 3], 0),
        ("out through a side", with(&[[5.0, 0.0], [5.0, 10.0], [5.0, 15.0]]), vec![0, 4, 5, 6, 5, 4, 1, 2, 3], 1),
        ("beside its middle", with(&[[4.7, 0.0], [4.7, 10.0], [4.7, 15.0]]), vec![0, 4, 5, 6, 5, 4, 1, 2, 3], 1),
        ("out through a corner", with(&[[5.0, 0.0], [15.0, 20.0]]), vec![0, 4, 5, 4, 1, 2, 3], 1),
        ("a vertex on a corner", with(&[[5.0, 0.0], [10.0, 10.0], [15.0, 20.0]]), vec![0, 4, 5, 6, 5, 4, 1, 2, 3], 1),
        ("the corner itself", with(&[[5.0, 0.0], [15.0, 20.0]]), vec![0, 4, 2, 5, 2, 4, 1, 2, 3], 1),
        ("up to a side", with(&[[5.0, 0.0], [5.0, 10.0]]), vec![0, 4, 5, 4, 1, 2, 3], 1),
        ("up to a vertex", with(&[[5.0, 0.0], [5.0, 10.0]]), vec![0, 4, 5, 4, 1, 2, 5, 3], 1),
        ("tip to tip", with(&[[5.0, 0.0], [5.0, 5.0], [5.0, 10.0], [5.0, 5.0]]), vec![0, 4, 5, 4, 1, 2, 6, 7, 6, 3], 1),
        ("at one tip", with(&[[5.0, 0.0], [5.0, 5.0], [5.0, 10.0]]), vec![0, 4, 5, 4, 1, 2, 6, 5, 6, 3], 1),
        (
            "through a tip",
            with(&[[5.0, 0.0], [5.0, 5.0], [0.0, 5.0], [5.0, 5.0], [8.0, 5.0]]),
            vec![0, 4, 5, 4, 1, 2, 3, 6, 7, 8, 7, 6],
            1,
        ),
    ];
    let mut bad = Vec::new();
    for (name, pts, path, want) in &cases {
        let touches = name.starts_with("up to") || name.contains("tip");
        for at in places(if touches { 0 } else { 58 }).take(if touches { 1 } else { 60 }) {
            let got = crossed(&slit_outline(pts, path, at));
            if got != *want {
                bad.push(format!("{name}: {got}, {at:?}"));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "{}, {:?}",
        bad.len(),
        bad.iter().map(|b| b.split(',').next()).collect::<std::collections::BTreeSet<_>>()
    );
}
