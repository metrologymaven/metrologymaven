//! GEO.CAD.TOPO.TRIM on derived pcurves at many placements. Turning a solid must not change
//! which points its faces hold, although every rotation gives the derived pcurves other
//! rounding errors. The answers come from the solid's closed-form signed distance: a point of a
//! face's surface belongs to the face exactly when that distance is zero.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/solids.rs"]
mod solids;

use std::collections::BTreeSet;
use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, FRAC_PI_6, PI, TAU};

use fid_geo_cad::{
    classify_uv, derive_pcurves, Body, BodyBuilder, Curve2, CurveDef, CurveParams, FaceIx, Frame, Pcurves, Sense,
    SurfaceDef, SurfaceParams, TrimClass, TrimCurve, TrimError, TrimIndex, Undecidable, DEFAULT_TOL_M,
};
use fid_geo_nurbs::{AnalyticSurface, Surface};
use solids::{turns, Rng, Shape, IDENTITY, SKEW};

const TOL_M: f64 = 1e-7;

/// The angles CAD systems write.
const ANGLES: [f64; 4] = [0.0, FRAC_PI_6, FRAC_PI_2, PI];

fn point(s: &SurfaceDef, uv: [f64; 2]) -> [f64; 3] {
    match s.as_analytic() {
        Some(a) => a.eval(uv[0], uv[1], 0).unwrap().p,
        None => s.as_nurbs().unwrap().eval(uv[0], uv[1], 0).unwrap().p,
    }
}

/// Moves every derived vertex up to `noise` metres along each parameter line of its surface.
fn shake(body: &Body, pc: &mut Pcurves, noise: f64, rng: &mut Rng) {
    for lp in body.loops() {
        let s = body.face(lp.face()).unwrap().surface();
        for &c in lp.coedges() {
            let Ok(TrimCurve::Derived { uv, .. }) = &mut pc.curves[c.index()] else { panic!("not derived") };
            for q in uv {
                let speed = match s.as_analytic() {
                    Some(AnalyticSurface::Plane(_)) => [1.0, 1.0],
                    Some(AnalyticSurface::Cylinder(c)) => [c.radius(), 1.0],
                    Some(AnalyticSurface::Cone(c)) => [(c.radius() + q[1] * c.half_angle().tan()).abs(), 1.5],
                    Some(AnalyticSurface::Sphere(c)) => [c.radius() * q[1].cos(), c.radius()],
                    _ => panic!("surface"),
                };
                for d in 0..2 {
                    // Next to a pole u means nothing: PCURVE takes it from the neighbour.
                    if speed[d] > 100.0 * noise {
                        q[d] += rng.within(-noise, noise) / speed[d];
                    }
                }
            }
        }
    }
}

/// Classifies seeded points of every face of `shape` at every placement; returns (classified,
/// wrong, refused faces) and the first wrong one.
fn sweep(shape: Shape, per_face: usize, places: usize, noise_m: f64) -> (usize, usize, usize, String) {
    let (mut done, mut wrong, mut refused, mut first) = (0, 0, 0, String::new());
    let mut rng = Rng::new("trim-placed");
    for at in [IDENTITY, SKEW].into_iter().chain(turns(places)) {
        let body = shape.body(at).unwrap().body;
        let mut pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
        if noise_m > 0.0 {
            shake(&body, &mut pc, noise_m, &mut rng);
        }
        let faces: BTreeSet<FaceIx> = body.loops().iter().map(|l| l.face()).collect();
        for f in faces {
            let i = f.index();
            let ix = TrimIndex::build(&body, &pc, f).unwrap();
            if let Some(u) = ix.undecidable() {
                refused += 1;
                first = format!("{at:?} face {i}: {u:?}");
                continue;
            }
            let s = body.faces()[i].surface();
            let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
            for g in ix.segments() {
                for d in 0..2 {
                    lo[d] = lo[d].min(g.bbox[0][d]);
                    hi[d] = hi[d].max(g.bbox[1][d]);
                }
            }
            for _ in 0..per_face {
                let mut uv = [0.0; 2];
                for d in 0..2 {
                    let w = 0.4 * (hi[d] - lo[d]);
                    uv[d] = rng.within(lo[d] - w, hi[d] + w);
                }
                // Beyond the apex the chart shows the other nappe, which no solid here has.
                if let Some(AnalyticSurface::Cone(c)) = s.as_analytic() {
                    if c.radius() + uv[1] * c.half_angle().tan() < 0.0 {
                        continue;
                    }
                }
                let got = match classify_uv(&ix, uv[0], uv[1], TOL_M) {
                    Err(TrimError::OutsideDomain { .. }) => continue,
                    r => r.unwrap(),
                };
                let far = shape.sdf(at.local(point(s, uv).map(|x| x * 1000.0))).abs();
                let want = if far < 1e-9 { TrimClass::Inside } else { TrimClass::Outside };
                done += 1;
                if got != TrimClass::OnBoundary && got != want {
                    wrong += 1;
                    if first.is_empty() {
                        first = format!("{at:?} face {i} uv {uv:?}: {got:?}, {far:e} mm from the solid");
                    }
                }
            }
        }
    }
    (done, wrong, refused, first)
}

fn check(shape: Shape, per_face: usize) {
    let (done, wrong, refused, first) = sweep(shape, per_face, 100, 0.0);
    assert!(done > 1000, "{done}");
    assert_eq!((wrong, refused), (0, 0), "{shape:?}, {done} points; {first}");
}

/// Unplaced, skewed and at four rotations.
fn check_few(shape: Shape) {
    let (done, wrong, refused, first) = sweep(shape, 40, 4, 0.0);
    assert!(done > 200, "{done}");
    assert_eq!((wrong, refused), (0, 0), "{shape:?}, {done} points; {first}");
}

#[test]
fn drilled_plate() {
    check(Shape::Plate(60.0, 40.0, 8.0, 22.0, 17.0, 6.0), 20);
}

#[test]
fn filleted_block() {
    check(Shape::Fillet4(50.0, 30.0, 12.0, 4.0, false), 20);
}

#[test]
fn block_rounded_on_all_edges() {
    check(Shape::Round(20.0, 14.0, 9.0, 3.0), 10);
}

#[test]
fn turned_solids() {
    check(Shape::Cylinder(12.5, 30.0), 40);
    check(Shape::Cone(15.0, 6.0, 20.0), 40);
    check(Shape::Sphere(17.0), 40);
}

#[test]
fn cone_with_its_apex() {
    check(Shape::Cone(9.0, 0.0, 14.0), 40);
    // Lead-in chamfers and drill tips: the seam ends on the axis, where rounding may leave the
    // last sample on it exactly.
    for angle in [0.1_f64, 5.0, 31.0, 45.0, 80.0] {
        check(Shape::Cone(9.0, 0.0, 9.0 * angle.to_radians().tan()), 10);
    }
}

/// A ball end whose surface axis lies across the pin: the rim runs through both poles.
#[test]
fn ball_ends() {
    let mut rng = Rng::new("ball-ends");
    for _ in 0..4 {
        let lean = rng.within(0.0, 6.0);
        check(Shape::Pin(5.0, 12.0, std::f64::consts::FRAC_PI_2, lean), 20);
        check(Shape::Pin(5.0, 12.0, rng.within(0.1, 3.0), lean), 20);
    }
}

/// A ball whose seam is a great circle but no meridian of its surface (or another meridian than
/// that of u = 0), and a sphere without any edge: nothing bounds them, so every point off the
/// seam is inside.
#[test]
fn whole_balls() {
    let mut rng = Rng::new("whole-balls");
    for at in [IDENTITY, SKEW].into_iter().chain(turns(100)) {
        let lean = rng.within(0.0, 6.0);
        for shape in [Shape::Ball(17.0, rng.within(0.1, 3.0), lean), Shape::Ball(17.0, 0.0, lean), Shape::Whole(17.0)] {
            let body = shape.body(at).unwrap().body;
            let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
            let ix = TrimIndex::build(&body, &pc, body.shells()[0].faces()[0]).unwrap();
            assert_eq!(ix.undecidable(), None, "{shape:?} {at:?}");
            for _ in 0..20 {
                let uv = [rng.within(-6.0, 12.0), rng.within(-1.57, 1.57)];
                let l = at.local(point(body.faces()[0].surface(), uv).map(|x| x * 1000.0));
                if l[0] > 0.0 && l[1].abs() < 1e-3 {
                    continue;
                }
                assert_eq!(classify_uv(&ix, uv[0], uv[1], TOL_M), Ok(TrimClass::Inside), "{shape:?} {at:?} {uv:?}");
            }
        }
    }
}

/// Round angles and no placement, as CAD systems write their parts: seams along a meridian,
/// through one pole and through both. There the azimuth turns by exactly half a period, and the
/// two uses of the seam must turn the same way (they landed a period apart, and all of the ball
/// but a strip was outside).
#[test]
fn seams_through_poles_in_special_positions() {
    let mut shapes = vec![
        Shape::Slit(17.0, -1.0, 2.0),
        Shape::Slit(17.0, -2.0, 2.0),
        Shape::Slit(17.0, -PI, FRAC_PI_2),
        Shape::Slit(17.0, -FRAC_PI_2, PI),
    ];
    for tilt in ANGLES {
        shapes.extend(ANGLES.map(|lean| Shape::Ball(17.0, tilt, lean)));
    }
    let mut rng = Rng::new("special");
    for shape in shapes {
        for at in [IDENTITY, SKEW].into_iter().chain(turns(20)) {
            let body = shape.body(at).unwrap().body;
            let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
            assert!(pc.windings.is_empty(), "{shape:?} {at:?}: {:?}", pc.windings);
            let ix = TrimIndex::build(&body, &pc, body.shells()[0].faces()[0]).unwrap();
            assert_eq!(ix.undecidable(), None, "{shape:?} {at:?}");
            for i in 0..40 {
                // Seeded points and the round ones.
                let round = [f64::from(i % 8) * FRAC_PI_4 - PI, f64::from(i / 8) * FRAC_PI_4 - FRAC_PI_2];
                let uv = if i % 2 == 0 { [rng.within(-6.0, 12.0), rng.within(-1.57, 1.57)] } else { round };
                let l = at.local(point(body.faces()[0].surface(), uv).map(|x| x * 1000.0));
                // On the great circle of the seam.
                if l[1].abs() < 1e-3 {
                    continue;
                }
                assert_eq!(classify_uv(&ix, uv[0], uv[1], TOL_M), Ok(TrimClass::Inside), "{shape:?} {at:?} {uv:?}");
            }
        }
    }
    for tilt in ANGLES {
        for lean in ANGLES {
            check_few(Shape::Pin(5.0, 12.0, tilt, lean));
        }
    }
    check_few(Shape::HalfCone(5.0, 9.0));
}

/// A seam that runs over an apex or a pole and on down the other side, each edge used twice. The
/// azimuth steps by half a period there and back, and rounding chose the side: faces came out
/// inside out near the rim, or were refused.
#[test]
fn seams_beyond_an_apex_or_a_pole() {
    // The reviewer's cone, in millimetres.
    let (r, h) = (4.88639154065472, 12.957796884477759);
    check_few(Shape::SlitCone(r, h, 0.9121287004309584, 0.4442610600248996));
    let mut rng = Rng::new("beyond");
    let mut turns = vec![0.0, FRAC_PI_6, FRAC_PI_4, FRAC_PI_2, 2.5, PI, -FRAC_PI_2, -FRAC_PI_4];
    turns.extend((0..8).map(|_| rng.within(-PI, PI)));
    for turn in turns {
        for part in [0.2, 0.5, rng.within(0.1, 0.9)] {
            check_few(Shape::SlitCone(r, h, turn, part));
            for one in [false, true] {
                check_few(Shape::SlitPin(5.0, 12.0, turn, part * FRAC_PI_2, one));
            }
        }
    }
}

/// A circle beside a pole, from nothing to 0.3 mm (at 1e-5 mm to some micrometres it was refused).
#[test]
fn balls_cut_beside_a_pole() {
    for tilt in [FRAC_PI_2, FRAC_PI_6] {
        for miss in [0.0, 1e-6, 1.1e-5, 1e-4, 1e-3, 1e-2, 0.3] {
            for m in [miss, -miss] {
                check_few(Shape::Cut(17.0, 17.0 * tilt.cos() + m, tilt, 0.0));
            }
        }
    }
    check_few(Shape::Cut(17.0, 17.0 - 1e-4, 0.0, 0.0));
    check_few(Shape::Cut(17.0, 17.0 - 1.0, PI, 0.0));
}

/// Two uses of a seam whose ends lie together, but of which one goes the other way round the
/// pole: neither a slit nor a seam.
#[test]
fn uses_that_part_are_refused() {
    let body = Shape::Ball(17.0, FRAC_PI_2, 0.0).body(IDENTITY).unwrap().body;
    let mut pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
    let f = body.shells()[0].faces()[0];
    let c = body.loops()[0].coedges()[1];
    let whole = pc.curves[c.index()].clone();
    assert_eq!(TrimIndex::build(&body, &pc, f).unwrap().undecidable(), None);
    for half in [0, 1] {
        pc.curves[c.index()] = whole.clone();
        let Ok(TrimCurve::Derived { uv, .. }) = &mut pc.curves[c.index()] else { panic!("not derived") };
        let pole = uv.iter().position(|q| q[1].abs() > 1.57).unwrap();
        for (k, q) in uv.iter_mut().enumerate() {
            if (k <= pole) == (half == 0) {
                q[0] += TAU;
            }
        }
        let ix = TrimIndex::build(&body, &pc, f).unwrap();
        assert_eq!(ix.undecidable(), Some(Undecidable::SeamCoincident { coedge: c }), "{half}");
    }
}

/// Noise as large as PCURVE's whole tolerance, some 10^7 times what rounding gives, does not
/// change the class of a point outside the band: the far end does not hang on one vertex.
#[test]
fn noise_of_the_curve_tolerance_flips_nothing() {
    for shape in [
        Shape::Plate(60.0, 40.0, 8.0, 22.0, 17.0, 6.0),
        Shape::Fillet4(50.0, 30.0, 12.0, 4.0, false),
        Shape::Round(20.0, 14.0, 9.0, 3.0),
        Shape::Cylinder(12.5, 30.0),
        Shape::Cone(15.0, 6.0, 20.0),
        Shape::Cone(9.0, 0.0, 14.0),
    ] {
        let (done, wrong, refused, first) = sweep(shape, 10, 20, DEFAULT_TOL_M);
        assert!(done > 100, "{done}");
        assert_eq!((wrong, refused), (0, 0), "{shape:?}, {done} points; {first}");
    }
}

/// A rounded face 1 nm high is thinner than its curves are accurate: refused, not guessed.
#[test]
fn a_face_thinner_than_its_curves_is_refused() {
    let body = Shape::Fillet4(50.0, 30.0, 1e-6, 4.0, false).body(SKEW).unwrap().body;
    let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
    let mut rounds = 0;
    for f in body.loops().iter().map(|l| l.face()) {
        if matches!(body.face(f).unwrap().surface().as_analytic(), Some(AnalyticSurface::Cylinder(_))) {
            let ix = TrimIndex::build(&body, &pc, f).unwrap();
            assert_eq!(ix.undecidable(), Some(Undecidable::FarEnd));
            rounds += 1;
        }
    }
    assert_eq!(rounds, 4);
}

/// A sector of a cone between two edges into its apex, one line pcurve each. Near the apex an
/// error of the curves turns the azimuth far, so the sector is trusted only when it is wider than
/// that effect summed along the whole edge, some 17 times the effect at the edge's middle over
/// two; four times the middle's value would have accepted the first width here.
#[test]
fn a_sector_too_narrow_at_the_apex_is_refused() {
    let (a, l) = (std::f64::consts::FRAC_PI_4, 0.01);
    let sector = |w: f64| {
        let frame = |axis: [f64; 3], ref_dir: [f64; 3]| Frame { origin: [0.0; 3], axis, ref_dir };
        let mut b = BodyBuilder::new(*b"cone-sector-test");
        let rim = |u: f64| [l * u.cos(), l * u.sin(), l];
        let [o, p, q] = [[0.0; 3], rim(0.0), rim(w)].map(|x| b.add_vertex(x, None));
        let side = |u: f64| {
            let d = rim(u).map(|x| x / (l * 2f64.sqrt()));
            CurveDef::analytic(CurveParams::Line { frame: frame([-u.sin(), u.cos(), 0.0], d) }).unwrap()
        };
        let top = Frame { origin: [0.0, 0.0, l], ..frame([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]) };
        let arc = CurveDef::analytic(CurveParams::Circle { frame: top, radius: l }).unwrap();
        let len = l * 2f64.sqrt();
        let along = 0.5f64.sqrt();
        let es = [
            b.add_edge(Some(side(0.0)), o, p, [0.0, len], None),
            b.add_edge(Some(arc), p, q, [0.0, w], None),
            b.add_edge(Some(side(w)), o, q, [0.0, len], None),
        ];
        let line = |o, d| Some(Curve2::line(o, d).unwrap());
        // The cone's v runs along z from the apex.
        let walk = [
            (es[2], Sense::Same, line([w, 0.0], [0.0, along])),
            (es[1], Sense::Reversed, line([0.0, l], [1.0, 0.0])),
            (es[0], Sense::Reversed, line([0.0, 0.0], [0.0, along])),
        ];
        let cs = walk.into_iter().map(|(e, s, pc)| b.add_coedge(e, s, pc, None)).collect();
        let lp = b.add_loop(cs, true, None);
        let cone = SurfaceParams::Cone { frame: frame([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]), radius: 0.0, half_angle: a };
        let f = b.add_face(SurfaceDef::analytic(cone).unwrap(), Sense::Same, vec![lp], None);
        b.add_shell(vec![f], false);
        let body = b.build().unwrap();
        let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
        TrimIndex::build(&body, &pc, body.loops()[0].face()).unwrap().undecidable()
    };
    // The sector's area is `w l`; the error's scale is that of one curve tolerance along v.
    let unit = DEFAULT_TOL_M / l;
    assert_eq!(sector(24.0 * unit), Some(Undecidable::FarEnd));
    assert_eq!(sector(1000.0 * unit), None);
}

/// PCURVE unwraps both uses of a pointed cone's seam to the same side and reports that the loop
/// winds. TRIM's chart must not repeat that: its polygon closes and holds `2 pi` times the
/// slant range, so the validator can check the face's orientation.
#[test]
fn a_pointed_cone_closes_in_the_chart() {
    for at in [IDENTITY, SKEW].into_iter().chain(turns(20)) {
        let body = Shape::Cone(9.0, 0.0, 14.0).body(at).unwrap().body;
        let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
        assert_eq!(pc.windings.len(), 1, "PCURVE's chart winds");
        let f = body
            .loops()
            .iter()
            .map(|l| l.face())
            .find(|&f| matches!(body.face(f).unwrap().surface().as_analytic(), Some(AnalyticSurface::Cone(_))));
        let ix = TrimIndex::build(&body, &pc, f.unwrap()).unwrap();
        let mut area = 0.0;
        let mut end = ix.segments().last().unwrap().b;
        for g in ix.segments() {
            assert!((0..2).all(|d| (g.a[d] - end[d]).abs() < 1e-14), "{at:?}: {end:?} to {:?}", g.a);
            area += 0.5 * (g.a[0] * g.b[1] - g.a[1] * g.b[0]);
            end = g.b;
        }
        assert!((area - std::f64::consts::TAU * 0.014).abs() < 1e-12, "{at:?}: {area}");
    }
    let body = Shape::Cone(9.0, 0.0, 14.0).body(IDENTITY).unwrap().body;
    let v = fid_geo_cad::validate(&body, 1e-9, None).unwrap();
    assert!(v.unchecked.is_empty(), "{v:?}");
}
