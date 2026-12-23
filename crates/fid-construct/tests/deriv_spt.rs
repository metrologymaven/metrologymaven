//! KRN.CONS.DERIV.SPT. References: closed forms at 50 digits (`fixtures/cons/spt-analytic-v1`), the
//! closed form of a biquadratic face, and hand-labelled points of a box and a cube.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod nominal_common;
use fid_construct::compound::Geometry;
use fid_construct::contract::{harness, ConstructError, UndefinedReason};
use fid_construct::deriv_spt::{Outcome, PointReason, SurfacePoint, SurfacePoints, TOPO_TOL_M};
use fid_construct::nominal::Nominal;
use fid_geo_cad::{Frame, Sense, SurfaceParams};
use nominal_common::*;

fn outcomes(c: &SurfacePoints, n: &Nominal) -> Vec<Outcome> {
    let e = eval(c, c.params(), n).unwrap();
    let Some(Geometry::SurfacePoints(p)) = e.output().as_compound() else { panic!() };
    p.0.clone()
}
fn point(o: &Outcome) -> &SurfacePoint {
    match o {
        Outcome::Point(p) => p,
        Outcome::Undefined { .. } => panic!("{o:?}"),
    }
}
fn reason(o: &Outcome) -> (PointReason, usize) {
    match o {
        Outcome::Undefined { reason, index } => (reason.clone(), *index),
        Outcome::Point(_) => panic!("{o:?}"),
    }
}
fn face(body: std::sync::Arc<fid_geo_cad::Body>, name: &str) -> Nominal {
    Nominal::Face { body, face: tid(name) }
}
fn project(n: &Nominal, at: &[V3]) -> Vec<Outcome> {
    outcomes(&SurfacePoints::project(id(1), at, TOPO_TOL_M, None).unwrap(), n)
}
/// The angle between two unit vectors that are nearly the same.
fn angle(a: V3, b: V3) -> f64 {
    len(cross(a, b)).atan2(dot(a, b))
}

/// AC-1, REQ-001: 500 parameter pairs on each kind of face, both senses.
#[test]
fn analytic_faces_agree_with_the_closed_form() {
    type Made = fn(Frame) -> SurfaceParams;
    let kinds: [(&str, Made); 4] = [
        (include_str!("../../../fixtures/cons/spt-analytic-v1/plane.tsv"), |frame| SurfaceParams::Plane { frame }),
        (include_str!("../../../fixtures/cons/spt-analytic-v1/cylinder.tsv"), |frame| SurfaceParams::Cylinder {
            frame,
            radius: 0.02,
        }),
        (include_str!("../../../fixtures/cons/spt-analytic-v1/sphere.tsv"), |frame| SurfaceParams::Sphere {
            frame,
            radius: 0.035,
        }),
        (include_str!("../../../fixtures/cons/spt-analytic-v1/torus.tsv"), |frame| SurfaceParams::Torus {
            frame,
            major_radius: 0.05,
            minor_radius: 0.0125,
        }),
    ];
    for (text, surface) in kinds {
        let head: Vec<f64> =
            text.lines().next().unwrap().split(": ").nth(1).unwrap().split(' ').map(|t| t.parse().unwrap()).collect();
        let v = |k: usize| [head[k], head[k + 1], head[k + 2]];
        let frame = Frame { origin: v(0), axis: v(3), ref_dir: v(6) };
        let rows: Vec<Vec<f64>> =
            text.lines().skip(1).map(|l| l.split('\t').map(|t| t.parse().unwrap()).collect()).collect();
        assert_eq!(rows.len(), 500);
        let uv: Vec<[f64; 2]> = rows.iter().map(|r| [r[0], r[1]]).collect();
        let c = SurfacePoints::uv(id(1), &uv, TOPO_TOL_M).unwrap();
        for (sense, sign) in [(Sense::Same, 1.0), (Sense::Reversed, -1.0)] {
            let nominal = face(whole(surface(frame), sense), "f");
            for ((o, r), uv) in outcomes(&c, &nominal).iter().zip(&rows).zip(&uv) {
                let p = point(o);
                assert!(len(sub(p.c, [r[2], r[3], r[4]])) <= 1e-12, "{p:?}");
                assert!(angle(p.n, [sign * r[5], sign * r[6], sign * r[7]]) <= 1e-12, "{p:?}");
                assert!((len(p.n) - 1.0).abs() <= 4e-16);
                assert_eq!((p.face.as_ref(), p.uv, p.triangle), (Some(&tid("f")), Some(*uv), None));
            }
        }
    }
}

/// AC-2, REQ-002, REQ-003: 1 000 locations along the normals of a trimmed NURBS face. The foot of a
/// location made as `S(u, v) + h n` is `S(u, v)` while `h` is below the radius of curvature, so the
/// closed form says which feet are in the hole.
#[test]
fn feet_on_a_trimmed_nurbs_face() {
    for sense in [Sense::Same, Sense::Reversed] {
        let nominal = face(bump_face(sense), "f");
        let sign = if sense == Sense::Same { 1.0 } else { -1.0 };
        let mut rng = Rng(20261222);
        let (mut at, mut from) = (Vec::new(), Vec::new());
        while at.len() < 1000 {
            let (u, v, h) = (rng.range(0.01, 0.99), rng.range(0.01, 0.99), rng.range(-0.005, 0.005));
            let r = (u - 0.5).hypot(v - 0.5);
            // Within 1 um of the rim the classification band and the parameter speed decide.
            if (r - HOLE).abs() < 2e-5 {
                continue;
            }
            at.push(add(bump(u, v), bump_normal(u, v), h));
            from.push((u, v, r < HOLE));
        }
        let got = project(&nominal, &at);
        let mut holes = 0;
        for (i, (o, (u, v, hole))) in got.iter().zip(&from).enumerate() {
            if *hole {
                holes += 1;
                assert_eq!(reason(o), (PointReason::OutsideTrim, i));
                continue;
            }
            let p = point(o);
            let [pu, pv] = p.uv.unwrap();
            assert!(len(sub(p.c, bump(pu, pv))) <= 1e-9, "on the surface");
            assert!(len(sub(p.c, bump(*u, *v))) <= 1e-9, "{:?} {u} {v}", p.uv);
            assert!(angle(p.n, bump_normal(*u, *v).map(|x| sign * x)) <= 1e-7);
        }
        assert!((60..140).contains(&holes), "{holes}");
        // The same feet by their parameters.
        let uv: Vec<[f64; 2]> = from.iter().map(|(u, v, _)| [*u, *v]).collect();
        let by_uv = outcomes(&SurfacePoints::uv(id(1), &uv, TOPO_TOL_M).unwrap(), &nominal);
        for (o, (u, v, hole)) in by_uv.iter().zip(&from) {
            assert_eq!(matches!(o, Outcome::Undefined { reason: PointReason::OutsideTrim, .. }), *hole);
            if !hole {
                assert!(len(sub(point(o).c, bump(*u, *v))) <= 1e-15);
            }
        }
    }
}

/// REQ-003: what one query gives does not depend on the others, nor on their number.
#[test]
fn one_query_never_changes_another() {
    let nominal = face(bump_face(Sense::Same), "f");
    let good = add(bump(0.2, 0.3), bump_normal(0.2, 0.3), 0.001);
    let hole = add(bump(0.5, 0.5), bump_normal(0.5, 0.5), 0.001);
    let past = [-0.01, 0.03, 0.0];
    let all = project(&nominal, &[hole, good, past, good]);
    assert_eq!(reason(&all[0]), (PointReason::OutsideTrim, 0));
    assert_eq!(reason(&all[2]), (PointReason::OutsideTrim, 2));
    assert_eq!(all[1], all[3]);
    assert_eq!(project(&nominal, &[good])[0], all[1]);
    // Parameters outside the domain are outside the face.
    let uv = SurfacePoints::uv(id(1), &[[0.5, 0.5], [1.5, 0.2], [0.2, 0.2]], TOPO_TOL_M).unwrap();
    let uv = outcomes(&uv, &nominal);
    assert_eq!(reason(&uv[0]), (PointReason::OutsideTrim, 0));
    assert_eq!(reason(&uv[1]), (PointReason::OutsideTrim, 1));
    assert_eq!(point(&uv[2]).c, point(&uv[2]).c);
    // Nothing within the maximum distance.
    let near =
        SurfacePoints::project(id(1), &[good, add(good, [0.0, 0.0, 1.0], 0.1)], TOPO_TOL_M, Some(0.002)).unwrap();
    let near = outcomes(&near, &nominal);
    assert_eq!(near[0], all[1]);
    assert_eq!(reason(&near[1]), (PointReason::NoProjection, 1));
}

/// A box: every expected value is read off its corners.
#[test]
fn a_body_gives_the_foot_on_the_right_face_or_says_why_not() {
    let body = Nominal::Body(block([0.0; 3], [4.0, 3.0, 1.0]));
    type Want = Result<(&'static str, V3, V3), PointReason>;
    let cases: [(V3, Want); 11] = [
        ([1.0, 1.0, 1.25], Ok(("z1", [1.0, 1.0, 1.0], [0.0, 0.0, 1.0]))),
        ([1.0, 1.0, 0.875], Ok(("z1", [1.0, 1.0, 1.0], [0.0, 0.0, 1.0]))),
        ([-0.5, 1.0, 0.5], Ok(("x0", [0.0, 1.0, 0.5], [-1.0, 0.0, 0.0]))),
        ([2.0, 3.125, 0.25], Ok(("y1", [2.0, 3.0, 0.25], [0.0, 1.0, 0.0]))),
        // Right above an edge: the foot is on the rim of the top face, and no foot of the side.
        ([4.0, 1.0, 1.25], Ok(("z1", [4.0, 1.0, 1.0], [0.0, 0.0, 1.0]))),
        // Beyond a convex edge and a corner there is no perpendicular.
        ([4.25, 1.0, 1.25], Err(PointReason::OutsideTrim)),
        ([4.25, 3.25, 1.25], Err(PointReason::OutsideTrim)),
        // Halfway between two faces, and at the same distance from two that meet.
        ([2.0, 1.5, 0.5], Err(PointReason::NotUnique)),
        ([3.75, 1.0, 0.75], Err(PointReason::NotUnique)),
        // On a face, and on an edge, which has two normals.
        ([1.0, 1.0, 1.0], Ok(("z1", [1.0, 1.0, 1.0], [0.0, 0.0, 1.0]))),
        ([4.0, 1.0, 1.0], Err(PointReason::NoNormal)),
    ];
    let at: Vec<V3> = cases.iter().map(|c| c.0).collect();
    for (i, (o, (p, want))) in project(&body, &at).iter().zip(cases).enumerate() {
        match want {
            Ok((name, c, n)) => {
                let got = point(o);
                assert_eq!(got.face, Some(tid(name)), "{p:?}");
                assert!(len(sub(got.c, c)) <= 1e-15 && len(sub(got.n, n)) <= 1e-15, "{p:?} {got:?}");
            }
            Err(r) => assert_eq!(reason(o), (r, i), "{p:?}"),
        }
    }
}

/// A location on the axis has every point of the ring as closest point.
#[test]
fn an_axis_has_no_foot_of_its_own() {
    let cylinder = face(whole(SurfaceParams::Cylinder { frame: Z, radius: 0.5 }, Sense::Same), "f");
    let sphere = face(whole(SurfaceParams::Sphere { frame: Z, radius: 0.5 }, Sense::Same), "f");
    let torus = SurfaceParams::Torus { frame: Z, major_radius: 0.5, minor_radius: 0.125 };
    let torus = face(whole(torus, Sense::Same), "f");
    for (n, at) in
        [(&cylinder, [0.0, 0.0, 0.25]), (&sphere, [0.0; 3]), (&torus, [0.0, 0.0, 0.5]), (&torus, [0.5, 0.0, 0.0])]
    {
        assert_eq!(reason(&project(n, &[at])[0]), (PointReason::NotUnique, 0), "{at:?}");
    }
    // The pole of a sphere is a point like any other, although its parameters are not regular there.
    let top = project(&sphere, &[[0.0, 0.0, 0.75]]);
    assert!(
        len(sub(point(&top[0]).n, [0.0, 0.0, 1.0])) <= 1e-9 && len(sub(point(&top[0]).c, [0.0, 0.0, 0.5])) <= 1e-15
    );
}

/// AC-3: the pseudo-normals of a cube are known: the mean direction of the faces that meet.
#[test]
fn mesh_normals_follow_the_pseudo_normal_rule() {
    let cube = Nominal::Mesh(cube());
    let (a, b) = (0.5f64.sqrt(), (1.0f64 / 3.0).sqrt());
    let cases: [(V3, V3, V3); 5] = [
        ([0.3, 0.6, 1.5], [0.3, 0.6, 1.0], [0.0, 0.0, 1.0]),
        // On the diagonal of a square, where the two triangles have one normal.
        ([0.25, 0.25, 1.5], [0.25, 0.25, 1.0], [0.0, 0.0, 1.0]),
        ([1.5, 0.3, 1.5], [1.0, 0.3, 1.0], [a, 0.0, a]),
        ([1.5, 1.5, 1.5], [1.0, 1.0, 1.0], [b, b, b]),
        ([-0.5, -0.5, -0.5], [0.0, 0.0, 0.0], [-b, -b, -b]),
    ];
    let at: Vec<V3> = cases.iter().map(|c| c.0).collect();
    let c = SurfacePoints::mesh(id(1), &at, None).unwrap();
    for (o, (p, foot, n)) in outcomes(&c, &cube).iter().zip(cases) {
        let got = point(o);
        assert!(len(sub(got.c, foot)) <= 1e-15 && len(sub(got.n, n)) <= 1e-15, "{p:?} {got:?}");
        assert!(got.face.is_none() && got.uv.is_none() && got.triangle.is_some());
    }
    // An open mesh: past its rim there is no foot; inside a triangle there is a normal, as wound.
    let open = Nominal::Mesh(mesh(&[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], &[[0, 1, 2]]));
    let c = SurfacePoints::mesh(id(1), &[[-1.0, 0.5, 0.0], [0.25, 0.25, -1.0], [0.25, 0.25, 9.0]], Some(2.0)).unwrap();
    let got = outcomes(&c, &open);
    assert_eq!(reason(&got[0]), (PointReason::OutsideTrim, 0));
    assert_eq!(point(&got[1]).n, [0.0, 0.0, 1.0]);
    assert_eq!(reason(&got[2]), (PointReason::NoProjection, 2));
    // Three triangles at one edge: no normal there.
    let fan = [[0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.5], [-1.0, 1.0, 0.5], [-1.0, -1.0, 0.5]];
    let fan = Nominal::Mesh(mesh(&fan, &[[0, 1, 2], [0, 1, 3], [0, 1, 4]]));
    let c = SurfacePoints::mesh(id(1), &[[0.0, 0.0, 0.5]], None).unwrap();
    assert_eq!(reason(&outcomes(&c, &fan)[0]), (PointReason::NoNormal, 0));
}

/// AC-5 and the other faults of a whole call.
#[test]
fn a_faulty_call_gives_nothing() {
    let (nan, inf) = (f64::NAN, f64::INFINITY);
    let code = |r: Result<SurfacePoints, ConstructError>| r.map(|_| "").unwrap_err().code();
    assert_eq!(code(SurfacePoints::project(id(1), &[[0.0; 3], [0.0, nan, 0.0]], 1e-8, None)), "numeric");
    assert_eq!(code(SurfacePoints::mesh(id(1), &[[0.0, 0.0, inf]], None)), "numeric");
    assert_eq!(code(SurfacePoints::uv(id(1), &[[-inf, 0.0]], 1e-8)), "numeric");
    assert_eq!(code(SurfacePoints::uv(id(1), &[], 1e-8)), "invalid_params");
    assert_eq!(code(SurfacePoints::uv(id(1), &[[0.0; 2]], 0.0)), "invalid_params");
    assert_eq!(code(SurfacePoints::mesh(id(1), &[[0.0; 3]], Some(-1.0))), "invalid_params");
    let body = block([0.0; 3], [1.0; 3]);
    let c = SurfacePoints::project(id(1), &[[0.0; 3]], 1e-8, None).unwrap();
    let missing = Nominal::Face { body: body.clone(), face: tid("nowhere") };
    assert_eq!(
        eval(&c, c.params(), &missing).unwrap_err(),
        ConstructError::Undefined { reason: UndefinedReason::UnknownFace }
    );
    // An edge ID is no face, a mesh is no face, and a body has no one pair of parameters.
    let edge = Nominal::Face { body: body.clone(), face: tid("e01") };
    assert_eq!(eval(&c, c.params(), &edge).unwrap_err().code(), "undefined");
    assert_eq!(eval(&c, c.params(), &Nominal::Mesh(cube())).unwrap_err().code(), "invalid_params");
    let uv = SurfacePoints::uv(id(1), &[[0.0; 2]], 1e-8).unwrap();
    assert_eq!(eval(&uv, uv.params(), &Nominal::Body(body.clone())).unwrap_err().code(), "invalid_params");
    // Parameters of another call are refused, not ignored.
    let other = SurfacePoints::project(id(1), &[[1.0, 0.0, 0.0]], 1e-8, None).unwrap();
    assert_eq!(eval(&c, other.params(), &Nominal::Body(body)).unwrap_err().code(), "invalid_params");
}

/// REQ-004: the declaration holds the nominal and the parameters; another nominal gives another result,
/// and the same call the same bits.
#[test]
fn the_declaration_is_what_the_result_depends_on() {
    let at = [[1.0, 1.0, 1.25], [2.0, 3.125, 0.25]];
    let make = || SurfacePoints::project(id(5), &at, TOPO_TOL_M, None).unwrap();
    let c = make();
    let inputs = [Nominal::Body(block([0.0; 3], [4.0, 3.0, 1.0])).input()];
    let moved = [Nominal::Body(block([0.0; 3], [4.0, 3.0, 1.125])).input()];
    let first = harness::check(make, c.params(), &inputs, &moved).unwrap().unwrap();
    let ids: Vec<_> = first.decl().inputs().iter().map(|i| i.id()).collect();
    assert_eq!(ids, [id(5)]);
    let after = fid_construct::contract::run(&c, &moved, c.params()).unwrap();
    assert_eq!(first.decl().canonical_bytes(), after.decl().canonical_bytes());
    assert_ne!(first.output().digest(), after.output().digest());
    // Every number of the queries and both options are in the parameter digest.
    let digest = |c: SurfacePoints| c.params().digest();
    let own = digest(make());
    let mut near = at;
    near[1][2] = f64::from_bits(near[1][2].to_bits() + 1);
    assert_ne!(own, digest(SurfacePoints::project(id(5), &near, TOPO_TOL_M, None).unwrap()));
    assert_ne!(own, digest(SurfacePoints::project(id(5), &at, 1e-7, None).unwrap()));
    assert_ne!(own, digest(SurfacePoints::project(id(5), &at, TOPO_TOL_M, Some(1.0)).unwrap()));
    // The digest of the result, the same on every target (D0).
    assert_eq!(
        first.output().digest().to_string(),
        "sha256:6982bfdbff970ce91b6e99ed1ed6208a7708e5814a2efee6c4b5435e3a80afd6"
    );
}

/// A call can be given up between two queries, and then there is no result, not a part of one.
#[test]
fn a_call_can_be_given_up() {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::Arc;
    let nominal = Nominal::Body(block([0.0; 3], [4.0, 3.0, 1.0]));
    let c = SurfacePoints::project(id(1), &[[1.0, 1.0, 1.25]; 10], TOPO_TOL_M, None).unwrap();
    let whole = eval(&c, c.params(), &nominal).unwrap().output().digest();
    for (limit, done) in [(4, false), (100, true)] {
        let asked = Arc::new(AtomicU32::new(0));
        let count = Arc::clone(&asked);
        let c = c.clone().until(Arc::new(move || count.fetch_add(1, Ordering::Relaxed) >= limit));
        match eval(&c, c.params(), &nominal) {
            Ok(e) => assert!(done && e.output().digest() == whole),
            Err(e) => assert!(!done && e == ConstructError::Cancelled),
        }
        assert_eq!(asked.load(Ordering::Relaxed), if done { 10 } else { 5 });
    }
}

/// A cone face that closes at its apex: one circle, radius 1 at `z = 0`, and the material down to the apex
/// at `z = -1` or, `up`, on a cone turned over.
fn tip(up: bool, sense: Sense) -> Nominal {
    use fid_geo_cad::{BodyBuilder, CurveDef, CurveParams, SurfaceDef};
    let axis = [0.0, 0.0, if up { -1.0 } else { 1.0 }];
    let frame = Frame { axis, ..Z };
    let mut b = BodyBuilder::new([2; 16]);
    let v = b.add_vertex([1.0, 0.0, 0.0], None);
    let circle = CurveDef::analytic(CurveParams::Circle { frame, radius: 1.0 }).unwrap();
    let e = b.add_edge(Some(circle), v, v, [0.0, std::f64::consts::TAU], Some("base"));
    // Seen from outside the material is below the circle, so on the left when it runs backwards.
    let c = b.add_coedge(e, if sense == Sense::Same { Sense::Reversed } else { Sense::Same }, None, None);
    let l = b.add_loop(vec![c], true, None);
    let cone = SurfaceParams::Cone { frame, radius: 1.0, half_angle: std::f64::consts::FRAC_PI_4 };
    let f = b.add_face(SurfaceDef::analytic(cone).unwrap(), sense, vec![l], Some("f"));
    b.add_shell(vec![f], false);
    face(std::sync::Arc::new(b.build().unwrap()), "f")
}

/// REQ-002: beyond the apex of a cone is outside of the face, and at the apex there is no normal.
#[test]
fn a_cone_ends_at_its_apex() {
    let uv = [[0.5, -0.5], [0.5, -0.9], [0.5, -1.5], [0.5, -3.0], [0.5, 0.5], [0.5, -1.0], [2.0, -1.0 - 1e-6]];
    for up in [false, true] {
        for (sense, sign) in [(Sense::Same, 1.0), (Sense::Reversed, -1.0)] {
            let nominal = tip(up, sense);
            let got = outcomes(&SurfacePoints::uv(id(1), &uv, TOPO_TOL_M).unwrap(), &nominal);
            let z = if up { -1.0 } else { 1.0 };
            for (o, [u, v]) in got.iter().zip(&uv).take(2) {
                let p = point(o);
                let y = z * u.sin();
                let want = [(1.0 + v) * u.cos(), (1.0 + v) * y, z * v];
                assert!(len(sub(p.c, want)) <= 1e-15, "{p:?}");
                let h = std::f64::consts::FRAC_1_SQRT_2;
                assert!(len(sub(p.n, [sign * h * u.cos(), sign * h * y, -sign * h * z])) <= 1e-15, "{p:?}");
                // The same point by projection.
                let q = project(&nominal, &[add(p.c, p.n, 0.01)]);
                assert!(len(sub(point(&q[0]).c, p.c)) <= 1e-15 && angle(point(&q[0]).n, p.n) <= 1e-12);
            }
            for (k, o) in got.iter().enumerate().skip(2) {
                let why = if k == 5 { PointReason::NoNormal } else { PointReason::OutsideTrim };
                assert_eq!(reason(o), (why, k), "{up} {sense:?}");
            }
        }
    }
}

/// Halfway between two faces, and on an axis, there is no closest point to prefer, also where the
/// coordinates are large, so that rounding makes one of them the nearer one.
#[test]
fn ties_are_found_far_from_the_origin_too() {
    let mut rng = Rng(4);
    for o in [0.0, 0.1, 1.0, 10.0, 1000.0, 10_000.0] {
        for k in 0..100 {
            let lo = [o, o * 1.1, o * 0.7 + rng.range(0.0, 0.01)];
            let hi = [lo[0] + 0.04, lo[1] + 0.08, lo[2] + rng.range(0.002, 0.03)];
            let slab = Nominal::Body(block(lo, hi));
            let at = [lo[0] + 0.02, lo[1] + 0.04, (lo[2] + hi[2]) * 0.5];
            // A little nearer to the top: by much more than the rounding.
            let above = [at[0], at[1], at[2] + 1e-9];
            let got = project(&slab, &[at, above]);
            assert_eq!(reason(&got[0]), (PointReason::NotUnique, 0), "{o} {k}");
            assert_eq!(point(&got[1]).n, [0.0, 0.0, 1.0], "{o} {k}");

            // The same slab turned, about a corner that stays where it is.
            let z = unit([rng.range(-1.0, 1.0), rng.range(-1.0, 1.0), rng.range(-1.0, 1.0)]);
            let x = unit(cross(z, [0.3, 0.7, 0.2]));
            let y = cross(z, x);
            let turn = |d: V3| add(add(add([0.0; 3], x, d[0]), y, d[1]), z, d[2]);
            let place = |p: V3| add(lo, turn(sub(p, lo)), 1.0);
            let slab = Nominal::Body(placed_block(lo, hi, &place, &turn));
            let got = project(&slab, &[place(at), add(place(at), z, 1e-9)]);
            assert_eq!(reason(&got[0]), (PointReason::NotUnique, 0), "{o} {k} turned");
            assert!(angle(point(&got[1]).n, z) <= 1e-12, "{o} {k} turned");

            let axis = unit([rng.range(-1.0, 1.0), rng.range(-1.0, 1.0), 1.0]);
            let ref_dir = unit(cross(axis, [1.0, 0.0, 0.0]));
            let frame = Frame { origin: lo, axis, ref_dir };
            let on = add(lo, axis, rng.range(-0.02, 0.02));
            let (radius, major_radius) = (0.01, 0.03);
            let ring = add(lo, unit(add(ref_dir, cross(axis, ref_dir), rng.range(-2.0, 2.0))), major_radius);
            for (surface, at) in [
                (SurfaceParams::Cylinder { frame, radius }, on),
                (SurfaceParams::Cone { frame, radius, half_angle: 0.3 }, on),
                (SurfaceParams::Torus { frame, major_radius, minor_radius: radius }, on),
                (SurfaceParams::Torus { frame, major_radius, minor_radius: radius }, ring),
                (SurfaceParams::Sphere { frame, radius }, lo),
            ] {
                let nominal = face(whole(surface, Sense::Same), "f");
                assert_eq!(reason(&project(&nominal, &[at])[0]).0, PointReason::NotUnique, "{o} {k} {surface:?}");
                let off = add(at, ref_dir, 1e-6);
                assert!(matches!(project(&nominal, &[off])[0], Outcome::Point(_)), "{o} {k} {surface:?}");
            }
        }
    }
}
