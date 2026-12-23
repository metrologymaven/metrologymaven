//! A line right beside a wall meets the face at the end of the wall (SCAN.CMP.CPT): the steps along it are not as
//! short as the way to the wall. Closed forms, on parts as drawn and turned.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../../fid-geo-cad/tests/common/solids.rs"]
mod solids;

use fid_geo_cad::FaceIx;
use fid_geo_dist::FaceSetTarget;
use fid_geo_types::FrameRef;
use fid_scan_cmp::dev::place::{crossing, Crossing};
use fid_scan_cmp::NominalRef;
use solids::{metres, Place, Shape, IDENTITY, SKEW};

/// Where the line from `from` along `d`, both in the coordinates of the shape, meets it, mm.
fn meets(shape: Shape, at: Place, from: [f64; 3], d: [f64; 3], reach: f64) -> Option<f64> {
    let body = shape.body(at).unwrap().body;
    let faces: Vec<FaceIx> = body.shells().iter().flat_map(|s| s.faces().iter().copied()).collect();
    let set = FaceSetTarget::new(&body, FrameRef::from_bytes([1; 16]), &faces).unwrap();
    let (a, b) = (at.point(from), at.point([0, 1, 2].map(|k| from[k] + d[k])));
    let along = [0, 1, 2].map(|k| b[k] - a[k]);
    let reach = [-1e-3 * reach, 1e-3 * reach];
    match crossing(metres(a), along, NominalRef::Cad(&set), reach, 45f64.to_radians().cos()).unwrap() {
        Crossing::At(t) => Some(1e3 * t),
        Crossing::Nothing => None,
        Crossing::Unknown => panic!("{shape:?} {from:?}: no answer"),
    }
}

#[test]
fn a_line_beside_a_wall_meets_the_face_at_its_end() {
    let up = [0., 0., 1.];
    let hole = Shape::Plate(20., 20., 40., 10., 10., 3.);
    // A cone that gets 1 mm narrower over 40 mm, and a line that runs up along its wall.
    let long = 40f64.hypot(1.);
    let leaning = [-1. / long, 0., 40. / long];
    for at in [IDENTITY, SKEW] {
        for beside in [0., 1e-6, 1e-4, 1e-3, 5e-3, 0.1] {
            let near = |found: Option<f64>, want: Option<f64>, what: &str| match (found, want) {
                (Some(a), Some(b)) => assert!((a - b).abs() < 3e-3, "{what} {beside}: {a} for {b}"),
                (None, None) => {}
                _ => panic!("{what} {beside}: {found:?} for {want:?}"),
            };
            // A plane wall, inside the material and, where that is not the wall itself, outside.
            let cube = Shape::Box(20., 20., 40.);
            near(meets(cube, at, [beside, 7., 10.], up, 39.), Some(30.), "plane");
            near(meets(hole, at, [13. + beside, 10., 10.], up, 39.), Some(30.), "hole");
            let cone = Shape::Cone(6., 5., 40.);
            near(meets(cone, at, [5.75 - beside, 0., 10.], leaning, 39.), Some(30. * long / 40.), "cone");
            if beside > 2e-3 {
                near(meets(cube, at, [0. - beside, 7., 10.], up, 39.), None, "outside the plane");
                near(meets(hole, at, [13. - beside, 10., 10.], up, 39.), None, "in the hole");
            }
            // The end of the wall is out of reach.
            near(meets(cube, at, [beside, 7., 10.], up, 29.), None, "short");
        }
    }
}
