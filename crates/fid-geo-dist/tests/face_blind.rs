//! GEO.DIST.FACE.BODY: a face without an answer takes no point with it that another face is nearest to.
//!
//! In every solid each face in turn gets its surface moved a millimetre off its edges, without trimming curves: which
//! part of that surface the face is cannot be told. Distances are held against the closed form.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../../fid-geo-cad/tests/common/solids.rs"]
mod solids;

#[path = "common/blind.rs"]
mod blind;

use blind::{faces, without_an_answer};
use fid_geo_cad::SurfaceParams;
use fid_geo_dist::{BodyError, FaceSetTarget, ProjectionOptions, Unanswered};
use fid_geo_types::FrameRef;
use solids::{metres, turns, Rng, Shape};

const FRAME: FrameRef = FrameRef::from_bytes([7; 16]);
#[test]
fn only_points_near_the_face_are_lost() {
    let shapes = [
        Shape::Box(20.0, 14.0, 9.0),
        Shape::Cylinder(6.0, 15.0),
        Shape::Cone(9.0, 4.0, 12.0),
        Shape::Cone(9.0, 0.0, 12.0),
        Shape::Plate(30.0, 20.0, 6.0, 12.0, 9.0, 4.0),
        Shape::Fillet4(24.0, 16.0, 10.0, 3.0, false),
        Shape::Fillet4(24.0, 16.0, 10.0, 3.0, true),
        Shape::Round(10.0, 7.0, 5.0, 2.0),
        Shape::Dome(11.0, 18.0, 0.03, 16.0),
        Shape::Pin(5.0, 20.0, 0.0, 0.0),
    ];
    let (mut kinds, mut answers, mut lost) = ([0; 6], 0, 0);
    for shape in shapes {
        for at in turns(3) {
            let body = shape.body(at).unwrap().body;
            let sound = FaceSetTarget::new(&body, FRAME, &faces(&body)).unwrap();
            for (k, face) in body.faces().iter().enumerate() {
                let blind = without_an_answer(&body, k, true);
                let all = faces(&blind);
                let target = FaceSetTarget::new(&blind, FRAME, &all).unwrap();
                assert!(!target.bounds().whole().iter().any(|w| *w), "{shape:?} {k}");
                kinds[match face.surface().params() {
                    None => 0,
                    Some(SurfaceParams::Plane { .. }) => 1,
                    Some(SurfaceParams::Cylinder { .. }) => 2,
                    Some(SurfaceParams::Cone { .. }) => 3,
                    Some(SurfaceParams::Sphere { .. }) => 4,
                    Some(SurfaceParams::Torus { .. }) => 5,
                }] += 1;
                let mut others = faces(&body);
                others.remove(k);
                let rest = FaceSetTarget::new(&body, FRAME, &others).unwrap();
                let mut rng = Rng::new("blind");
                for _ in 0..60 {
                    let local = rng.point(shape.local_box(), 5.0);
                    let p = metres(at.point(local));
                    let opts = ProjectionOptions::default();
                    if !matches!(sound.closest(p, &opts), Ok(Some(_))) {
                        continue;
                    }
                    let brute = target.closest_brute(p, &opts);
                    let found = target.closest(p, &opts);
                    match &found {
                        Ok(hit) => {
                            let (_, hit) = hit.as_ref().unwrap();
                            // That of the nearest other face, and the moved one cannot be nearer.
                            let (d, whole) = (hit.distance, shape.sdf(local).abs() * 1e-3);
                            let other = rest.closest(p, &opts).unwrap().unwrap().1.distance;
                            assert!((d - other).abs() < 1e-11, "{shape:?} {k} {local:?}: {d} {other}");
                            assert!(d > whole - 1e-11 && d < whole + 1.001e-3, "{shape:?} {k} {local:?}: {d} {whole}");
                            assert_eq!(brute.unwrap().unwrap().1.distance, d);
                            answers += 1;
                        }
                        Err(e @ BodyError::Face { face, .. }) => {
                            assert_eq!(face, blind.face(all[k]).unwrap().id());
                            assert_eq!(e.of_the_point(), Some(Unanswered::Refused), "{e}");
                            assert_eq!(brute.unwrap_err(), *e);
                            lost += 1;
                        }
                        Err(e) => panic!("{shape:?} {k}: {e}"),
                    }
                }
            }
        }
    }
    eprintln!("{kinds:?} {answers} {lost}");
    assert!(kinds.iter().all(|n| *n > 0), "{kinds:?}");
    assert!(answers > 3000, "{answers} of {}", answers + lost);
}

/// Nothing says that a face of an open shell is the bounded side of its loops.
#[test]
fn a_flat_face_of_an_open_shell_has_no_bound() {
    let body = Shape::Box(20.0, 14.0, 9.0).body(solids::IDENTITY).unwrap().body;
    let blind = without_an_answer(&body, 0, false);
    let target = FaceSetTarget::new(&blind, FRAME, &faces(&blind)).unwrap();
    assert_eq!(target.bounds().whole(), [true, false, false, false, false, false]);
}
