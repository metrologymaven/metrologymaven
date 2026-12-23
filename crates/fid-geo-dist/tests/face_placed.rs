//! Signed distances to project-authored solids at 100 seeded rotations against the closed-form
//! distance (GEO.DIST.FACE.BODY on GEO.CAD.TOPO.TRIM). Every rotation gives the derived pcurves
//! other rounding errors; none may change an answer or make a sound body refuse.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../../fid-geo-cad/tests/common/outline.rs"]
mod outline;
#[path = "../../fid-geo-cad/tests/common/solids.rs"]
mod solids;
#[path = "../../fid-geo-cad/tests/common/torus.rs"]
mod torus;

use std::f64::consts::{FRAC_PI_2, FRAC_PI_6, PI, TAU};

use fid_geo_cad::Sense;
use fid_geo_dist::{
    project_face, summary, BodyTarget, FaceProjection, FaceQueryOptions, HitSign, Projection, ProjectionOptions,
    ProjectionTarget, SignStatus, SignUndefined,
};
use fid_geo_types::FrameRef;
use outline::outline;
use solids::{half_cone, metres, turns, Place, Rng, Shape, IDENTITY, SKEW};
use torus::{holds, torus_face, Rect};

/// REQ-GEO.DIST.FACE's distance tolerance, 1e-9 m, in millimetres.
const TOL_MM: f64 = 1e-6;

/// Whether the closest point of `shape` to `l` is a cone's apex, where no sign is defined
/// (GEO.DIST.FACE.INCID: the normals round an apex have no angles to weigh them by).
fn at_apex(shape: Shape, l: [f64; 3]) -> bool {
    match shape {
        Shape::Cone(r, 0.0, h) => l[0].hypot(l[1]) * r <= (l[2] - h) * h,
        Shape::SlitCone(r, h, ..) => at_apex(Shape::Cone(r, 0.0, h), l),
        Shape::HalfCone(r, h) => l[0].hypot(l[1].max(0.0)) * r <= (l[2] - h) * h,
        _ => false,
    }
}

/// What is wrong with the answer at `l`: the distance, the sign or a refusal, or no sign (at an
/// apex: one).
fn fault(shape: Shape, at: &Place, t: &BodyTarget<'_>, l: [f64; 3]) -> Option<String> {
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
            // GEO.DIST.FACE.INCID leaves the side open when `|(p - foot) . N| <= 1e-9 m |N|_1`.
            // At a box corner `(p - foot) . N >= d |N| / sqrt 3`, and `|N|_1 <= sqrt 3 |N|`.
            let open = h.sign == HitSign::Cad(SignStatus::Undecidable) && want.abs() < 3.0 * TOL_MM;
            let side = h.sign == HitSign::Cad(expected) || want.abs() < TOL_MM || open;
            (off.abs() > TOL_MM || !side)
                .then(|| format!("{at:?} at {l:?}: off by {off:e} mm, sign {:?}, exact {want}", h.sign))
        }
        other => Some(format!("{at:?} at {l:?}: {other:?}")),
    }
}

/// The faults of `shape` at every placement for the points `gen` gives.
fn faults(shape: Shape, places: &[Place], gen: &mut dyn FnMut() -> Vec<[f64; 3]>) -> Vec<String> {
    let mut out = Vec::new();
    for at in places {
        let body = shape.body(*at).unwrap().body;
        let t = BodyTarget::new(&body, FrameRef::from_bytes([7; 16])).unwrap();
        out.extend(gen().into_iter().filter_map(|l| fault(shape, at, &t, l)));
    }
    out
}

fn none(shape: Shape, bad: &[String]) {
    assert!(bad.is_empty(), "{shape:?}: {} faults, first {}", bad.len(), bad[0]);
}

fn check(shape: Shape) {
    let places: Vec<Place> = [IDENTITY, SKEW].into_iter().chain(turns(100)).collect();
    let mut rng = Rng::new("dist-placed");
    none(shape, &faults(shape, &places, &mut || (0..20).map(|_| rng.point(shape.local_box(), 5.0)).collect()));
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

/// Lead-in cones down to a hundredth of a degree: a query above the apex is as near to the other
/// nappe as to the apex, but that nappe is no part of the face. It never answers, so the sign is
/// refused there and right everywhere else.
#[test]
fn above_the_apex_of_a_flat_cone() {
    let r = 10.0;
    let mut rng = Rng::new("flat-cone");
    let mut out = Vec::new();
    for angle in [0.01_f64, 0.1, 1.0, 5.0, 31.0] {
        let slope = angle.to_radians().tan();
        let h = r * slope;
        let shape = Shape::Cone(r, 0.0, h);
        for at in [IDENTITY, SKEW].into_iter().chain(turns(20)) {
            let body = shape.body(at).unwrap().body;
            let t = BodyTarget::new(&body, FrameRef::from_bytes([7; 16])).unwrap();
            for i in 0..60 {
                // From 0.1 nm to 100 mm above the apex, on the axis and out to three times the
                // cone of normals.
                let up = 10f64.powf(rng.within(-7.0, 2.0));
                let ratio = if i % 3 == 0 { 0.0 } else { rng.within(0.0, 3.0) };
                let turn = rng.within(0.0, 6.0);
                let rho = ratio * up * slope;
                let l = [rho * turn.cos(), rho * turn.sin(), h + up];
                // The placed query is rounded by about 1e-14 mm.
                if (ratio - 1.0).abs() * up * slope < 1e-10 {
                    continue;
                }
                let hit = match t.project(metres(at.point(l)), &ProjectionOptions::default()) {
                    Ok(Projection::Hit(hit)) => hit,
                    got => panic!("{got:?}"),
                };
                let off = hit.distance * 1e3 - shape.sdf(l);
                // Outside the cone of normals the foot is on the face. GEO.DIST.FACE.INCID still
                // refuses the sign where the foot is within a millionth of the base radius of the axis.
                let foot = at.local(hit.foot.map(|x| x * 1e3));
                let near = foot[0].hypot(foot[1]) < 1.001e-6 * r;
                let refused = HitSign::Cad(SignStatus::Undefined(SignUndefined::Degenerate));
                let sign = match hit.sign {
                    HitSign::Cad(SignStatus::Outside) => ratio > 1.0,
                    s => s == refused && (ratio < 1.0 || near),
                };
                if off.abs() > TOL_MM || !sign {
                    out.push(format!("{angle} deg {at:?} at {l:?} ({up:e} mm up, {ratio}): {off:e} mm, {hit:?}"));
                }
            }
        }
    }
    assert!(out.is_empty(), "{} faults, first {}", out.len(), out[0]);
}

/// A line that passes 5 nm over the apex of a flat cone meets the other nappe tens of micrometres
/// away, but not the cone; a line 5 nm below the apex enters the cone where the slope says. A
/// line through the apex itself only touches it: rounding decides between the apex and no hit.
#[test]
fn a_line_over_the_apex_of_a_flat_cone_misses_it() {
    let h = 10.0 * 0.01_f64.to_radians().tan();
    let shape = Shape::Cone(10.0, 0.0, h);
    for at in [IDENTITY, SKEW].into_iter().chain(turns(20)) {
        let body = shape.body(at).unwrap().body;
        let t = BodyTarget::new(&body, FrameRef::from_bytes([7; 16])).unwrap();
        let line = |up: f64| {
            let from = metres(at.point([-20.0, 0.0, h + up]));
            t.project_along(from, at.dir([1.0, 0.0, 0.0]), &ProjectionOptions::default())
        };
        let along = |up: f64| line(up).unwrap();
        assert_eq!(along(5e-6), Projection::NoHit, "{at:?}");
        let Projection::Hit(hit) = along(-5e-6) else { panic!("{at:?}: no hit below the apex") };
        let want = 20.0 - 5e-6 * 10.0 / h;
        assert!((hit.distance * 1e3 - want).abs() < 1e-4, "{at:?}: {}, exact {want}", hit.distance * 1e3);
        if let Projection::Hit(hit) = along(0.0) {
            assert!((hit.distance * 1e3 - 20.0).abs() < 1e-4, "{at:?}: {}", hit.distance * 1e3);
        }
    }
}

/// A torus face with a window and no seam: beyond the window the face is as near as the torus.
/// At (-45, 0, 0) the answer was 75.97 mm, to the window's edge; it is 5 mm.
#[test]
fn a_torus_with_a_window() {
    let window = [Rect::new([0.5, 0.9], [-0.4, 0.4], true)];
    let mut rng = Rng::new("torus-window");
    for at in [IDENTITY, SKEW].into_iter().chain(turns(20)) {
        for sense in [Sense::Same, Sense::Reversed] {
            let body = torus_face(at, 30.0, 10.0, sense, &window, false).unwrap();
            let t = BodyTarget::new(&body, FrameRef::from_bytes([7; 16])).unwrap();
            for i in 0..40 {
                let l = if i == 0 {
                    [-45.0, 0.0, 0.0]
                } else {
                    rng.point([[-40.0, -40.0, -10.0], [40.0, 40.0, 10.0]], 5.0)
                };
                let rho = l[0].hypot(l[1]);
                let uv = [l[1].atan2(l[0]), l[2].atan2(rho - 30.0)];
                let torus = (rho - 30.0).hypot(l[2]) - 10.0;
                let Projection::Hit(h) = t.project(metres(at.point(l)), &ProjectionOptions::default()).unwrap() else {
                    panic!("{at:?} {l:?}")
                };
                if holds(&window, uv) {
                    assert!((h.distance * 1e3 - torus.abs()).abs() < TOL_MM, "{at:?} {l:?}: {h:?}, exact {torus}");
                    let outside = (torus > 0.0) == (sense == Sense::Same);
                    let side = if outside { SignStatus::Outside } else { SignStatus::Inside };
                    assert!(h.sign == HitSign::Cad(side) || torus.abs() < TOL_MM, "{at:?} {l:?}: {h:?}, exact {torus}");
                } else {
                    // Over the window the nearest point is on its edge, farther than the torus.
                    assert!(h.distance * 1e3 > torus.abs() - TOL_MM, "{at:?} {l:?}: {h:?}");
                }
            }
        }
    }
}

/// A pin with a ball end whose surface has its own axis, so that the seam of the ball is no
/// meridian of it. On the pin's axis the nearest point lies on the seam: the answer was the
/// distance to the rim, 5.55 mm where 2.59 mm is right.
#[test]
fn a_ball_end_with_its_own_axis() {
    let mut out = Vec::new();
    let mut rng = Rng::new("ball-end");
    for at in [IDENTITY, SKEW].into_iter().chain(turns(40)) {
        // At a right angle the ball's poles lie on the rim.
        for tilt in [0.0, 0.8, FRAC_PI_2, rng.within(0.05, 1.5), rng.within(1.6, 3.1)] {
            let shape = Shape::Pin(5.0, 12.0, tilt, rng.within(0.0, 6.0));
            let body = shape.body(at).unwrap().body;
            let t = BodyTarget::new(&body, FrameRef::from_bytes([7; 16])).unwrap();
            for i in 0..16 {
                // On the axis; in the plane of the seam, a little off it and on it; anywhere.
                let l = match i % 4 {
                    0 => [0.0, 0.0, rng.within(10.0, 25.0)],
                    1 => [rng.within(0.0, 8.0), 0.0, rng.within(12.0, 20.0)],
                    2 => [rng.within(0.0, 8.0), rng.within(-1e-4, 1e-4), rng.within(12.0, 20.0)],
                    _ => rng.point(shape.local_box(), 5.0),
                };
                let want = shape.sdf(l);
                match t.project(metres(at.point(l)), &ProjectionOptions::default()) {
                    Ok(Projection::Hit(h)) => {
                        let off = h.distance * 1e3 - want.abs();
                        let side = if want < 0.0 { SignStatus::Inside } else { SignStatus::Outside };
                        if off.abs() > TOL_MM || (h.sign != HitSign::Cad(side) && want.abs() > TOL_MM) {
                            out.push(format!(
                                "tilt {tilt} {at:?} at {l:?}: off by {off:e}, {:?}, exact {want}",
                                h.sign
                            ));
                        }
                    }
                    other => out.push(format!("{shape:?} {at:?} at {l:?}: {other:?}")),
                }
            }
        }
    }
    assert!(out.is_empty(), "{} faults, first {}", out.len(), out[0]);
}

/// A torus, whose one face has two seams and no other edge.
#[test]
fn a_whole_torus() {
    check(Shape::Torus(30.0, 7.0));
}

/// Whole balls: with a seam that is no meridian of the surface, and without any edge.
#[test]
fn whole_balls() {
    check(Shape::Whole(17.0));
    check(Shape::Ball(17.0, 0.0, 2.0));
    check(Shape::Ball(17.0, 1.1, 4.0));
    check(Shape::Ball(17.0, FRAC_PI_2, 0.7));
}

/// Round angles, first of all without a placement: seams that run through a pole, half cones.
#[test]
fn special_positions() {
    let angles = [0.0, FRAC_PI_6, FRAC_PI_2, PI];
    let mut shapes = vec![
        Shape::HalfCone(5.0, 9.0),
        Shape::Slit(17.0, -1.0, 2.0),
        Shape::Slit(17.0, -2.0, 2.0),
        Shape::Slit(17.0, -PI, FRAC_PI_2),
        Shape::Pin(530.0, 600.0, FRAC_PI_6, 0.0),
    ];
    for tilt in angles {
        for lean in angles {
            shapes.extend([Shape::Ball(17.0, tilt, lean), Shape::Pin(5.0, 12.0, tilt, lean)]);
        }
    }
    let places: Vec<Place> = [IDENTITY, SKEW].into_iter().chain(turns(5)).collect();
    let mut rng = Rng::new("dist-special");
    for shape in shapes {
        let mut points = || (0..40).map(|_| rng.point(shape.local_box(), 5.0)).collect();
        none(shape, &faults(shape, &places, &mut points));
    }
}

/// A seam that runs over the apex or the pole and on down the other side: up to 22 mm off and with
/// a wrong sign, because the side was inside out.
#[test]
fn seams_beyond_an_apex_or_a_pole() {
    let places: Vec<Place> = [IDENTITY, SKEW].into_iter().chain(turns(3)).collect();
    let mut rng = Rng::new("dist-beyond");
    let mut turns = vec![0.9121287004309584, 0.0, FRAC_PI_6, FRAC_PI_2, PI, -FRAC_PI_2];
    turns.extend((0..6).map(|_| rng.within(-PI, PI)));
    for turn in turns {
        let (r, h) = (4.88639154065472, 12.957796884477759);
        let shapes = [
            Shape::SlitCone(r, h, turn, 0.4442610600248996),
            Shape::SlitCone(r, h, turn, 0.5),
            Shape::SlitPin(5.0, 12.0, turn, 0.7, false),
            Shape::SlitPin(5.0, 12.0, turn, 0.7, true),
        ];
        for shape in shapes {
            none(shape, &faults(shape, &places, &mut || (0..20).map(|_| rng.point(shape.local_box(), 5.0)).collect()));
        }
    }
}

/// O6: queries up to 2e-5 mm (twice the trim band) from a corner of the solid, where the foot on
/// a face's plane is just outside its trim. It was taken for a point of the face.
#[test]
fn beside_corners_and_edges() {
    let mut rng = Rng::new("dist-corners");
    for (shape, x, y, z) in [
        (Shape::Box(40.0, 25.0, 10.0), [0.0, 40.0], [0.0, 25.0], [0.0, 10.0]),
        (Shape::Plate(60.0, 40.0, 8.0, 22.0, 17.0, 6.0), [0.0, 60.0], [0.0, 40.0], [0.0, 8.0]),
    ] {
        let places: Vec<Place> = [IDENTITY, SKEW].into_iter().chain(turns(10)).collect();
        let mut points = || {
            let mut out = vec![[x[1] + 5e-6, y[1] + 5e-6, z[1] + 1e-6]];
            for k in 0..8 {
                let c = [x[k & 1], y[(k >> 1) & 1], z[k >> 2]];
                for size in [2e-5, 4e-6] {
                    out.extend((0..4).map(|_| c.map(|v| v + rng.within(-size, size))));
                }
                // The same beside the edge that leaves the corner along x.
                let along = rng.within(1.0, x[1] - 1.0);
                let near = [along, c[1] + rng.within(-2e-5, 2e-5), c[2] + rng.within(-2e-5, 2e-5)];
                out.push(near);
            }
            out
        };
        none(shape, &faults(shape, &places, &mut points));
    }
}

/// Half a cone of a micrometre, a hundred times the trim band. Beside its flat side the round side
/// was dropped and the edge between them taken, whose foot lies 2.8 nm farther off and across the
/// edge: a point outside was inside.
#[test]
fn half_a_cone_of_a_micrometre() {
    let (r, h) = (9.787665661390116e-4, 6.786119211816878e-2);
    let shape = Shape::HalfCone(r, h);
    let mut rng = Rng::new("dist-half-cone");
    let (mut wrong, mut refused, mut asked) = (Vec::new(), 0, 0);
    for at in turns(400) {
        let body = half_cone(at, r, h, rng.within(0.0, 0.9 * h), rng.within(0.0, TAU)).unwrap().body;
        let t = BodyTarget::new(&body, FrameRef::from_bytes([7; 16])).unwrap();
        let first = [-1.1798316442107333e-3, 1.2936376016357094e-3, 6.72923885106283e-2];
        let about = |c: [f64; 3], by: f64, rng: &mut Rng| c.map(|x| x + rng.within(-by, by));
        let mut points = vec![first];
        points.extend((0..5).map(|_| about(first, 1e-5, &mut rng)));
        points.extend((0..5).map(|_| rng.point(shape.local_box(), 2e-3)));
        for l in points {
            asked += 1;
            let want = shape.sdf(l);
            match t.project(metres(at.point(l)), &ProjectionOptions::default()) {
                Ok(Projection::Hit(hit)) => {
                    let off = hit.distance * 1e3 - want.abs();
                    let other = if want < 0.0 { SignStatus::Outside } else { SignStatus::Inside };
                    if off.abs() > TOL_MM || hit.sign == HitSign::Cad(other) && want.abs() > TOL_MM {
                        wrong.push(format!("{at:?} at {l:?}: off by {off:e} mm, {:?}, exact {want}", hit.sign));
                    }
                }
                _ => refused += 1,
            }
        }
    }
    println!("{asked} asked, {refused} refused");
    assert!(wrong.is_empty(), "{} of {asked}, first {}", wrong.len(), wrong[0]);
    assert!(refused * 20 < asked, "{refused} of {asked} refused");
}

/// Plates of 5 to 200 nm, about the width of the trim band: past the far edge of a side face is
/// outside too, which was taken for the side of the candidate. No answer may be wrong; a refusal
/// is one.
#[test]
fn plates_of_some_nanometres() {
    let mut rng = Rng::new("dist-narrow");
    let (mut wrong, mut refused, mut asked) = (Vec::new(), 0, 0);
    for w in [5e-6, 2e-5, 5e-5, 1e-4, 2e-4] {
        let shape = Shape::Box(5.0, 3.0, w);
        for at in [IDENTITY, SKEW].into_iter().chain(turns(10)) {
            let body = shape.body(at).unwrap().body;
            let t = BodyTarget::new(&body, FrameRef::from_bytes([7; 16])).unwrap();
            for i in 0..40 {
                let off = [1e-6, 1e-5, 1e-4, 1.0][i % 4];
                let z = w * rng.within(-0.5, 1.5);
                let along = rng.within(0.1, 2.9);
                let l = [[5.0 + rng.within(-off, off), along, z], [along, rng.within(-off, off), z]][i / 4 % 2];
                let want = shape.sdf(l);
                asked += 1;
                let Ok(Projection::Hit(h)) = t.project(metres(at.point(l)), &ProjectionOptions::default()) else {
                    refused += 1;
                    continue;
                };
                let other = if want < 0.0 { SignStatus::Outside } else { SignStatus::Inside };
                let d = h.distance * 1e3 - want.abs();
                if d.abs() > TOL_MM || h.sign == HitSign::Cad(other) && want.abs() > TOL_MM {
                    wrong.push(format!("{w} {at:?} at {l:?}: off by {d:e} mm, {:?}, exact {want}", h.sign));
                }
            }
        }
    }
    println!("{asked} asked, {refused} refused");
    assert!(wrong.is_empty(), "{} of {asked}, first {}", wrong.len(), wrong[0]);
}

/// The same where the rounds are B-splines that end at their edges: beyond those there is no
/// surface to classify.
#[test]
fn beside_the_corners_of_spline_rounds() {
    let (a, b, c, r) = (50.0, 30.0, 12.0, 4.0);
    let shape = Shape::Fillet4(a, b, c, r, true);
    let mut rng = Rng::new("dist-rounds");
    let mut points = || {
        let mut out = vec![[49.99999708493792, 3.9999902445233073, 1.4700760479156144e-6]];
        for [x, y] in [[a, r], [a, b - r], [a - r, b], [r, b], [0.0, b - r], [0.0, r], [r, 0.0], [a - r, 0.0]] {
            for z in [0.0, c] {
                out.extend((0..4).map(|_| [x, y, z].map(|v| v + rng.within(-2e-5, 2e-5))));
                // The same beside the edge along z.
                out.push([x + rng.within(-2e-5, 2e-5), y + rng.within(-2e-5, 2e-5), rng.within(1.0, 11.0)]);
            }
        }
        out
    };
    let places: Vec<Place> = [IDENTITY, SKEW].into_iter().chain(turns(3)).collect();
    none(shape, &faults(shape, &places, &mut points));
}

/// Distance in the plane from `p` to the triangle `t` (zero inside).
fn to_triangle(p: [f64; 2], t: [[f64; 2]; 3]) -> f64 {
    let mut inside = true;
    let mut d = f64::INFINITY;
    for i in 0..3 {
        let (a, b) = (t[i], t[(i + 1) % 3]);
        let (e, q) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
        inside &= e[0] * q[1] - e[1] * q[0] >= 0.0;
        let s = ((q[0] * e[0] + q[1] * e[1]) / (e[0] * e[0] + e[1] * e[1])).clamp(0.0, 1.0);
        d = d.min((q[0] - s * e[0]).hypot(q[1] - s * e[1]));
    }
    if inside {
        0.0
    } else {
        d
    }
}

/// A planar face with a corner of 11 degrees: within the trim band of one edge the other one is
/// just as near, so a point is easily taken for the wrong side of either.
#[test]
fn beside_a_sharp_corner() {
    let tri = [[0.0, 0.0], [50.0, 0.0], [50.0, 10.0]];
    let mut rng = Rng::new("dist-sharp");
    let mut bad = Vec::new();
    for at in [IDENTITY, SKEW].into_iter().chain(turns(30)) {
        let body = outline(&tri, at);
        let face = body.loops()[0].face();
        for _ in 0..40 {
            let along = rng.within(0.0, 2e-4);
            let l = [along, 0.2 * along + rng.within(-3e-5, 3e-5), rng.within(-2e-6, 2e-6)];
            let want = to_triangle([l[0], l[1]], tri).hypot(l[2]);
            let got = project_face(&body, face, metres(at.point(l)), FaceQueryOptions::default());
            let Ok(FaceProjection::Hit(h)) = got else { panic!("{at:?} {l:?}: {got:?}") };
            let off = h.distance * 1e3 - want;
            if off.abs() > TOL_MM {
                bad.push(format!("{at:?} at {l:?}: off by {off:e} mm, exact {want:e}, on {:?}", h.feature));
            }
        }
    }
    assert!(bad.is_empty(), "{} faults, first {}", bad.len(), bad[0]);
}

/// O8: beside the poles of the corner spheres of a rounded block, where three faces and a
/// pole's degenerate edge meet.
#[test]
fn beside_the_pole_of_a_corner_sphere() {
    let shape = Shape::Round(20.0, 14.0, 9.0, 3.0);
    let mut rng = Rng::new("dist-poles");
    let places: Vec<Place> = [IDENTITY, SKEW].into_iter().chain(turns(10)).collect();
    let mut points = || {
        let mut out = vec![[16.999992385749145, -10.999990259806866, -9.000000784666982]];
        for k in 0..8 {
            let s = |bit: usize| if k >> bit & 1 == 0 { -1.0 } else { 1.0 };
            let pole = [17.0 * s(0), 11.0 * s(1), 9.0 * s(2)];
            for size in [3e-5, 1e-5, 1e-6] {
                out.push(pole.map(|v| v + rng.within(-size, size)));
            }
        }
        out
    };
    none(shape, &faults(shape, &places, &mut points));
}

/// Balls cut by a plane that passes beside a pole of their surface, from nothing to 0.3 mm away,
/// and with a small flat round it. A circle that misses a pole by 1e-5 mm to some micrometres was
/// refused: its azimuth turns by half a period within a millionth of its length.
#[test]
fn balls_cut_beside_a_pole() {
    let r = 17.0;
    let mut shapes = Vec::new();
    for tilt in [FRAC_PI_2, FRAC_PI_6] {
        for miss in [0.0, 1e-7, 1e-6, 9e-6, 1.1e-5, 1e-4, 1e-3, 1e-2, 0.3] {
            for lean in [0.0, 0.7] {
                shapes.extend([miss, -miss].map(|m| Shape::Cut(r, r * tilt.cos() + m, tilt, lean)));
            }
        }
    }
    for tilt in [0.0, PI] {
        shapes.extend([1e-4, 1e-2, 1.0, 30.0].map(|cut| Shape::Cut(r, r - cut, tilt, 0.0)));
    }
    let places: Vec<Place> = [IDENTITY, SKEW].into_iter().chain(turns(3)).collect();
    let mut rng = Rng::new("dist-cut");
    for shape in shapes {
        let Shape::Cut(_, _, tilt, lean) = shape else { unreachable!() };
        let pole = [tilt.sin() * lean.cos(), tilt.sin() * lean.sin(), tilt.cos()].map(|x| x * r);
        let mut points = || {
            let mut out: Vec<[f64; 3]> = (0..12).map(|_| rng.point(shape.local_box(), 5.0)).collect();
            for size in [1.0, 1e-2, 1e-3, 1e-4] {
                out.extend((0..3).map(|_| pole.map(|x| x + rng.within(-size, size))));
            }
            out
        };
        none(shape, &faults(shape, &places, &mut points));
    }
}

/// O9: a B-spline face whose own search did not converge refused queries that it answered
/// rightly, and queries that other faces answer.
#[test]
fn a_domed_post() {
    let shape = Shape::Dome(11.0, 18.0, 0.03, 16.0);
    let mut rng = Rng::new("dist-dome");
    let mut points = || {
        let mut out = vec![
            [-9.778913892086479, -7.6422292473085385, 10.957233221522054],
            [15.349088623460204, -7.002548983477418, 19.95184361908741],
            [0.0; 3],
        ];
        out.extend((0..10).map(|_| rng.point(shape.local_box(), 5.0)));
        out
    };
    let places: Vec<Place> = [IDENTITY, SKEW].into_iter().chain(turns(1)).collect();
    none(shape, &faults(shape, &places, &mut points));
}
