//! Signed distances to project-authored solids at 100 seeded rotations against the closed-form
//! distance (GEO.DIST.FACE.BODY on GEO.CAD.TOPO.TRIM). Every rotation gives the derived pcurves
//! other rounding errors; none may change an answer or make a sound body refuse.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../../fid-geo-cad/tests/common/solids.rs"]
mod solids;

use fid_geo_dist::{
    summary, BodyTarget, HitSign, Projection, ProjectionOptions, ProjectionTarget, SignStatus, SignUndefined,
};
use fid_geo_types::FrameRef;
use solids::{metres, turns, Place, Rng, Shape, IDENTITY, SKEW};

/// REQ-GEO.DIST.FACE's distance tolerance, 1e-9 m, in millimetres.
const TOL_MM: f64 = 1e-6;

/// Whether the closest point of `shape` to `l` is a cone's apex, where no sign is defined
/// (GEO.DIST.FACE.INCID: the normals round an apex have no angles to weigh them by).
fn at_apex(shape: Shape, l: [f64; 3]) -> bool {
    match shape {
        Shape::Cone(r, 0.0, h) => l[0].hypot(l[1]) * r <= (l[2] - h) * h,
        _ => false,
    }
}

/// `queries` seeded points about `shape` at each placement: a list of the ones that are wrong,
/// refused or without a sign (at an apex: with one).
fn faults(shape: Shape, places: &[Place], queries: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut rng = Rng::new("dist-placed");
    for at in places {
        let body = shape.body(*at).unwrap().body;
        let t = BodyTarget::new(&body, FrameRef::from_bytes([7; 16])).unwrap();
        for _ in 0..queries {
            let l = rng.point(shape.local_box(), 5.0);
            let want = shape.sdf(l);
            match t.project(metres(at.point(l)), &ProjectionOptions::default()) {
                Ok(Projection::Hit(h)) => {
                    let off = h.distance * 1e3 - want.abs();
                    let expected = if at_apex(shape, l) {
                        SignStatus::Undefined(SignUndefined::Degenerate)
                    } else if want < 0.0 {
                        SignStatus::Inside
                    } else {
                        SignStatus::Outside
                    };
                    let side = h.sign == HitSign::Cad(expected) || want.abs() < TOL_MM;
                    if off.abs() > TOL_MM || !side {
                        out.push(format!("{at:?} at {l:?}: off by {off:e} mm, sign {:?}, exact {want}", h.sign));
                    }
                }
                other => out.push(format!("{at:?} at {l:?}: {other:?}")),
            }
        }
    }
    out
}

fn check(shape: Shape) {
    let places: Vec<Place> = [IDENTITY, SKEW].into_iter().chain(turns(100)).collect();
    let bad = faults(shape, &places, 20);
    assert!(bad.is_empty(), "{shape:?}: {} faults, first {}", bad.len(), bad[0]);
}

/// The smallest reproducer: a hole of radius 6 in a plate turned by the quaternion (0, 0, 5, 4),
/// and a query inside it 2 mm off the axis. The answer was 5.657 mm to a rim; it is 4 mm.
#[test]
fn hole_wall_of_a_turned_plate() {
    let shape = Shape::Plate(60.0, 40.0, 8.0, 22.0, 17.0, 6.0);
    let at = Place::turned([0, 0, 5, 4]);
    let body = shape.body(at).unwrap().body;
    let t = BodyTarget::new(&body, FrameRef::from_bytes([7; 16])).unwrap();
    let r = t.project(metres(at.point([20.0, 17.0, 4.0])), &ProjectionOptions::default()).unwrap();
    let Projection::Hit(h) = r else { panic!("{r:?}") };
    assert!((h.distance * 1e3 - 4.0).abs() < TOL_MM, "{}", h.distance * 1e3);
}

#[test]
fn drilled_plate() {
    check(Shape::Plate(60.0, 40.0, 8.0, 22.0, 17.0, 6.0));
}

#[test]
fn filleted_block() {
    check(Shape::Fillet4(50.0, 30.0, 12.0, 4.0, false));
}

#[test]
fn block_rounded_on_all_edges() {
    check(Shape::Round(20.0, 14.0, 9.0, 3.0));
}

#[test]
fn turned_solids() {
    check(Shape::Cylinder(12.5, 30.0));
    check(Shape::Cone(15.0, 6.0, 20.0));
    check(Shape::Sphere(17.0));
}

/// A cone that ends in its apex: PCURVE reports its seamed loop as winding.
#[test]
fn cone_with_its_apex() {
    check(Shape::Cone(9.0, 0.0, 14.0));
}

/// Beyond the apex, where the apex itself is the closest point, the sign is refused by name at
/// every placement: the hit says so, and a batch counts it instead of averaging it. The
/// distance is still right; `signed_distance` holds it unsigned, as documented.
#[test]
fn no_sign_beyond_an_apex() {
    let shape = Shape::Cone(9.0, 0.0, 14.0);
    let opts = ProjectionOptions::default();
    for at in [IDENTITY, SKEW].into_iter().chain(turns(100)) {
        let body = shape.body(at).unwrap().body;
        let t = BodyTarget::new(&body, FrameRef::from_bytes([7; 16])).unwrap();
        let mut rows = Vec::new();
        // On the axis; off it; a little inside the cone of normals at the apex, whose
        // half-angle has the tangent 14 / 9.
        for l in [[0.0, 0.0, 17.0], [1.0, -2.0, 16.0], [1.5, 0.0, 15.0], [0.0, 0.0, 14.001]] {
            assert!(at_apex(shape, l));
            let r = t.project(metres(at.point(l)), &opts).unwrap();
            let Projection::Hit(h) = r else { panic!("{at:?} {l:?}: {r:?}") };
            assert_eq!(h.sign, HitSign::Cad(SignStatus::Undefined(SignUndefined::Degenerate)), "{at:?} {l:?}");
            assert!(!h.sign_defined());
            assert!((h.distance * 1e3 - shape.sdf(l)).abs() < TOL_MM, "{at:?} {l:?}: {}", h.distance * 1e3);
            assert_eq!(h.signed_distance.to_bits(), h.distance.to_bits());
            rows.push(r);
        }
        let s = summary(&rows).unwrap();
        assert_eq!((s.hits, s.sign_undefined, s.min_signed, s.max_signed, s.mean_signed), (4, 4, None, None, None));
    }
}
