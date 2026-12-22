//! GEO.CAD.TOPO.VALID on sound and on crossed outlines at many placements: turning a body
//! changes the rounding of its derived pcurves, never the defects reported.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/outline.rs"]
mod outline;
#[path = "common/solids.rs"]
mod solids;

use std::f64::consts::{FRAC_PI_2, FRAC_PI_6};

use fid_geo_cad::{validate, Defect, DEFAULT_VALID_TOL_M};
use outline::outline;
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
    let r = validate(&outline(pts, at), DEFAULT_VALID_TOL_M, None).unwrap();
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
