//! KRN.CONS.DERIV.EDGE. References: closed forms of the curves, evaluated here, and for the mesh
//! `fixtures/cons/edge-mesh-v1` from an oracle in integer geometry.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod nominal_common;
use std::f64::consts::{FRAC_PI_2, FRAC_PI_6, TAU};
use std::sync::Arc;

use fid_construct::compound::Geometry;
use fid_construct::contract::{harness, Agreement, ConstructError, Measure, UndefinedReason};
use fid_construct::deriv_edge::{CurveKind, Curves, EdgeCurves, MeshEdge, Source};
use fid_construct::nominal::Nominal;
use fid_geo_cad::{Body, BodyBuilder, CurveDef, CurveParams, EntityIx, Frame, Sense, SurfaceDef, SurfaceParams};
use fid_geo_nurbs::{Curve as _, NurbsCurve, NurbsCurveParts};
use nominal_common::*;

fn curves(c: &EdgeCurves, n: &Nominal) -> Curves {
    let e = eval(c, c.params(), n).unwrap();
    let Some(Geometry::EdgeCurves(c)) = e.output().as_compound() else { panic!() };
    c.clone()
}

/// A plate face: straight sides, a fillet (circle), a free-form side with an inflection (cubic NURBS), an
/// elliptic corner, and a round hole. `outward` is +z or -z. The loops are listed hole first, and the
/// outer loop is the one with the later ID, so that the order of the result is not the order given.
fn plate(outward: f64) -> Arc<Body> {
    let mut b = BodyBuilder::new([3; 16]);
    let p = [
        [0.0, 0.0, 0.0],
        [0.1, 0.0, 0.0],
        [0.1, 0.05, 0.0],
        // the fillet of 10 mm around (0.09, 0.05)
        [0.09, 0.06, 0.0],
        [0.02, 0.06, 0.0],
        // a quarter ellipse with the half axes 20 mm and 10 mm around (0.02, 0.05)
        [0.0, 0.05, 0.0],
    ];
    let v: Vec<usize> = p.iter().enumerate().map(|(i, p)| b.add_vertex(*p, Some(&format!("v{i}")))).collect();
    let at = |x, y| Frame { origin: [x, y, 0.0], ..Z };
    let circle = CurveParams::Circle { frame: at(0.09, 0.05), radius: 0.01 };
    let ellipse = CurveParams::Ellipse { frame: at(0.02, 0.05), semi_axis_1: 0.02, semi_axis_2: 0.01 };
    let free = NurbsCurve::new(NurbsCurveParts {
        degree: 3,
        knots: vec![0.0, 0.0, 0.0, 0.0, 0.4, 1.0, 1.0, 1.0, 1.0],
        ctrl: vec![p[3], [0.07, 0.07, 0.0], [0.055, 0.045, 0.0], [0.035, 0.065, 0.0], p[4]],
        weights: Some(vec![1.0, 0.8, 1.5, 1.0, 1.0]),
        periodic: false,
    })
    .unwrap();
    let list = [
        ("line", line(p[0], p[1]), 0, 1),
        ("side", line(p[1], p[2]), 1, 2),
        ("fillet", (CurveDef::analytic(circle).unwrap(), [0.0, FRAC_PI_2]), 2, 3),
        ("free", (CurveDef::nurbs(free).unwrap(), [0.0, 1.0]), 3, 4),
        ("ellipse", (CurveDef::analytic(ellipse).unwrap(), [FRAC_PI_2, 2.0 * FRAC_PI_2]), 4, 5),
        ("back", line(p[5], p[0]), 5, 0),
    ];
    let up = outward > 0.0;
    let mut co: Vec<usize> = list
        .into_iter()
        .map(|(name, (c, r), s, t)| {
            let e = b.add_edge(Some(c), v[s], v[t], r, Some(name));
            b.add_coedge(e, if up { Sense::Same } else { Sense::Reversed }, None, None)
        })
        .collect();
    if !up {
        co.reverse();
    }
    let hole = CurveParams::Circle { frame: at(0.05, 0.03), radius: 0.008 };
    let hv = b.add_vertex([0.058, 0.03, 0.0], Some("hv"));
    let he = b.add_edge(Some(CurveDef::analytic(hole).unwrap()), hv, hv, [0.0, TAU], Some("hole"));
    let hc = b.add_coedge(he, if up { Sense::Reversed } else { Sense::Same }, None, None);
    let hole = b.add_loop(vec![hc], false, Some("a_hole"));
    let outer = b.add_loop(co, true, Some("z_outer"));
    let s = SurfaceDef::analytic(SurfaceParams::Plane { frame: Z }).unwrap();
    let f = b.add_face(s, if up { Sense::Same } else { Sense::Reversed }, vec![hole, outer], Some("top"));
    b.add_shell(vec![f], false);
    Arc::new(b.build().unwrap())
}

fn chord_distance(p: V3, a: V3, b: V3) -> f64 {
    let (d, e) = (sub(b, a), sub(p, a));
    let s = (dot(e, d) / dot(d, d)).clamp(0.0, 1.0);
    len(sub(e, d.map(|x| x * s)))
}

/// AC-1, REQ-001: a dense check at 10 times the sampling, and the ends bit for bit.
#[test]
fn every_edge_is_within_the_chordal_tolerance() {
    let body = plate(1.0);
    for (name, least) in [("line", 2), ("side", 2), ("fillet", 20), ("free", 30), ("ellipse", 20), ("hole", 60)] {
        let Some(EntityIx::Edge(ix)) = body.lookup(&tid(name)) else { panic!() };
        let e = body.edge(ix).unwrap();
        let nominal = Nominal::Edge { body: body.clone(), edge: tid(name) };
        let mut before = 0;
        for tol in [1e-4, 1e-6, 1e-9] {
            let got = curves(&EdgeCurves::brep_edge(id(1), tol).unwrap(), &nominal);
            assert_eq!((got.curves.len(), got.undecided), (1, 0));
            let c = &got.curves[0];
            let Source::Edge { edge, range, params, curve } = &c.source else { panic!() };
            assert_eq!((edge, *range), (&tid(name), e.param_range()));
            let want = match name {
                "line" | "side" => CurveKind::Line,
                "free" => CurveKind::Nurbs,
                "ellipse" => CurveKind::Ellipse,
                _ => CurveKind::Circle,
            };
            assert_eq!(*curve, want);
            assert!(c.chord_error <= tol, "{name} {} {tol}", c.chord_error);
            let bits = |p: V3| p.map(f64::to_bits);
            assert_eq!(bits(c.points[0]), bits(body.vertex(e.start()).unwrap().point()));
            assert_eq!(bits(*c.points.last().unwrap()), bits(body.vertex(e.end()).unwrap().point()));
            assert_eq!((params[0], *params.last().unwrap()), (range[0], range[1]));
            assert_eq!(params.len(), c.points.len());
            let at = |t: f64| {
                let d = e.curve().unwrap();
                d.as_analytic().map_or_else(|| d.as_nurbs().unwrap().eval(t, 0), |c| c.eval(t, 0)).unwrap().p
            };
            let mut worst = 0.0f64;
            for (t, p) in params.windows(2).zip(c.points.windows(2)) {
                assert!(t[0] < t[1]);
                for k in 0..=10 {
                    let q = at(t[0] + (t[1] - t[0]) * f64::from(k) / 10.0);
                    worst = worst.max(chord_distance(q, p[0], p[1]));
                }
            }
            assert!(worst <= c.chord_error + 1e-16 && worst <= tol, "{name}: {worst} > {tol}");
            // Not finer than needed: the proven bound is within a factor of what is measured.
            if *curve != CurveKind::Line {
                assert!(params.len() > before, "{name}");
                assert!(worst >= tol / 40.0, "{name}: {worst} for {tol}");
            } else {
                assert_eq!(params.len(), 2);
            }
            if tol == 1e-6 {
                assert!(params.len() >= least, "{name} {}", params.len());
            }
            before = params.len();
        }
    }
    // The arc against its own formula, with nothing of the library in between.
    let c =
        curves(&EdgeCurves::brep_edge(id(1), 1e-6).unwrap(), &Nominal::Edge { body: body.clone(), edge: tid("hole") });
    for p in &c.curves[0].points {
        assert!(((p[0] - 0.05).hypot(p[1] - 0.03) - 0.008).abs() <= 1e-17 * 4.0);
    }
}

/// An S-shaped piece whose quarter points and middle lie on the chord: three samples would call it
/// straight. The bound of the control points does not.
#[test]
fn a_curve_that_crosses_its_chord_at_the_samples_is_still_divided() {
    // y(t) = t (t - 1/4) (t - 1/2) (t - 3/4) (t - 1) has its zeros at the quarter points.
    // Its Bernstein coefficients from the power basis: c_i = sum_k C(i, k) / C(5, k) a_k.
    let a = [0.0, 0.09375, -0.78125, 2.1875, -2.5, 1.0];
    let choose = |n: usize, k: usize| (0..k).fold(1.0, |c, j| c * (n - j) as f64 / (j + 1) as f64);
    let ctrl: Vec<V3> = (0..6)
        .map(|i| [i as f64 / 5.0, (0..=i).map(|k| choose(i, k) / choose(5, k) * a[k]).sum::<f64>(), 0.0])
        .collect();
    let mut knots = vec![0.0; 6];
    knots.extend([1.0; 6]);
    let n = NurbsCurve::new(NurbsCurveParts { degree: 5, knots, ctrl, weights: None, periodic: false }).unwrap();
    for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
        assert!(n.eval(t, 0).unwrap().p[1].abs() < 1e-16);
    }
    let body = open_edge(CurveDef::nurbs(n).unwrap(), [0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0]);
    let c = curves(&EdgeCurves::brep_edge(id(1), 1e-4).unwrap(), &Nominal::Edge { body, edge: tid("e") });
    assert!(c.curves[0].points.len() > 8);
    let worst = (0..=1000).map(|k| f64::from(k) / 1000.0).fold(0.0f64, |w, t| {
        let y = t * (t - 0.25) * (t - 0.5) * (t - 0.75) * (t - 1.0);
        let i = c.curves[0].points.windows(2).position(|p| t <= p[1][0]).unwrap();
        let p = &c.curves[0].points[i..=i + 1];
        w.max(chord_distance([t, y, 0.0], p[0], p[1]))
    });
    assert!(worst <= 1e-4, "{worst}");
}

/// A face with one edge of its own curve, `e`, and one straight edge back.
fn open_edge(curve: CurveDef, a: V3, b_: V3, range: [f64; 2]) -> Arc<Body> {
    let mut b = BodyBuilder::new([4; 16]);
    let (s, t) = (b.add_vertex(a, None), b.add_vertex(b_, None));
    let e = b.add_edge(Some(curve), s, t, range, Some("e"));
    let (l, r) = line(b_, a);
    let back = b.add_edge(Some(l), t, s, r, Some("back"));
    let co = vec![b.add_coedge(e, Sense::Same, None, None), b.add_coedge(back, Sense::Same, None, None)];
    let l = b.add_loop(co, true, None);
    let s = SurfaceDef::analytic(SurfaceParams::Plane { frame: Z }).unwrap();
    let f = b.add_face(s, Sense::Same, vec![l], Some("f"));
    b.add_shell(vec![f], false);
    Arc::new(b.build().unwrap())
}

/// Twice the signed area against the normal: positive for a loop with its inside on the left.
fn turning(points: &[V3], n: V3) -> f64 {
    let next = points.iter().cycle().skip(1);
    points.iter().zip(next).map(|(a, b)| dot(cross(*a, *b), n)).sum()
}

/// AC-2, REQ-002: outer loop first, the face on the left of both, from either side of the plate.
#[test]
fn loops_are_ordered_and_oriented() {
    for outward in [1.0, -1.0] {
        let nominal = Nominal::Face { body: plate(outward), face: tid("top") };
        let got = curves(&EdgeCurves::face_loops(id(1), 1e-6).unwrap(), &nominal);
        let names: Vec<_> = got
            .curves
            .iter()
            .map(|c| match &c.source {
                Source::Loop { id, outer, edges } => (id.clone(), *outer, edges.len()),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(names, [(tid("z_outer"), true, 6), (tid("a_hole"), false, 1)]);
        let n = [0.0, 0.0, outward];
        for (c, sign) in got.curves.iter().zip([1.0, -1.0]) {
            assert!(c.closed && c.left_checked && c.chord_error <= 1e-6);
            assert!(sign * turning(&c.points, n) > 0.0);
            let steps = c.points.iter().zip(c.points.iter().cycle().skip(1));
            assert!(steps.map(|(a, b)| len(sub(*b, *a))).all(|d| d > 0.0), "a repeated point");
        }
        // Areas: the hole is a polygon inside the circle, by at most the tolerance times its length.
        let hole = -0.5 * turning(&got.curves[1].points, n);
        let circle = std::f64::consts::PI * 0.008f64.powi(2);
        assert!(hole < circle && circle - hole < 1e-6 * TAU * 0.008, "{hole} {circle}");
    }
}

/// A body whose loops run against the convention: the side is measured, not assumed.
#[test]
fn a_loop_that_runs_the_wrong_way_is_turned() {
    let mut b = BodyBuilder::new([5; 16]);
    // Clockwise seen from +z, on a face whose normal is +z.
    let p = [[0.0; 3], [0.0, 1.0, 0.0], [1.0, 1.0, 0.0], [1.0, 0.0, 0.0]];
    let v: Vec<usize> = p.iter().map(|p| b.add_vertex(*p, None)).collect();
    let mut co = Vec::new();
    for k in 0..4 {
        let (c, r) = line(p[k], p[(k + 1) % 4]);
        let e = b.add_edge(Some(c), v[k], v[(k + 1) % 4], r, Some(&format!("e{k}")));
        co.push(b.add_coedge(e, Sense::Same, None, None));
    }
    let l = b.add_loop(co, true, None);
    let s = SurfaceDef::analytic(SurfaceParams::Plane { frame: Z }).unwrap();
    let f = b.add_face(s, Sense::Same, vec![l], Some("f"));
    b.add_shell(vec![f], false);
    let nominal = Nominal::Face { body: Arc::new(b.build().unwrap()), face: tid("f") };
    let got = curves(&EdgeCurves::face_loops(id(1), 1e-6).unwrap(), &nominal);
    assert_eq!(got.curves[0].points, [p[0], p[3], p[2], p[1]]);
    let Source::Loop { edges, .. } = &got.curves[0].source else { panic!() };
    assert_eq!(edges, &["e3", "e2", "e1", "e0"].map(tid));
}

/// Every face of a box: four corners, counter-clockwise from outside.
#[test]
fn the_faces_of_a_box() {
    let body = block([0.0; 3], [4.0, 3.0, 1.0]);
    for (name, n, area) in [
        ("x0", [-1.0, 0.0, 0.0], 3.0),
        ("x1", [1.0, 0.0, 0.0], 3.0),
        ("y0", [0.0, -1.0, 0.0], 4.0),
        ("z1", [0.0, 0.0, 1.0], 12.0),
    ] {
        let nominal = Nominal::Face { body: body.clone(), face: tid(name) };
        let got = curves(&EdgeCurves::face_loops(id(1), 1e-3).unwrap(), &nominal);
        assert_eq!((got.curves.len(), got.curves[0].points.len(), got.curves[0].left_checked), (1, 4, true));
        assert_eq!(turning(&got.curves[0].points, n), 2.0 * area, "{name}");
    }
}

const BLOCK: &str = include_str!("../../../fixtures/cons/edge-mesh-v1/stepped_block.txt");

/// The stepped block by the rule in `make_deriv_fixtures.py`.
fn stepped_block(open: bool) -> (Vec<V3>, Vec<[u64; 3]>) {
    let s: Vec<i64> =
        BLOCK.lines().next().unwrap().split(": ").nth(1).unwrap().split(' ').map(|t| t.parse().unwrap()).collect();
    let solid = |x: i64, y: i64, z: i64| {
        (0..s[0]).contains(&x) && (0..s[1]).contains(&y) && z >= 0 && z < if x < s[2] { s[3] } else { s[4] }
    };
    type C = [i64; 3];
    let dirs: [(C, [C; 4]); 6] = [
        ([1, 0, 0], [[1, 0, 0], [1, 1, 0], [1, 1, 1], [1, 0, 1]]),
        ([-1, 0, 0], [[0, 0, 0], [0, 0, 1], [0, 1, 1], [0, 1, 0]]),
        ([0, 1, 0], [[0, 1, 0], [0, 1, 1], [1, 1, 1], [1, 1, 0]]),
        ([0, -1, 0], [[0, 0, 0], [1, 0, 0], [1, 0, 1], [0, 0, 1]]),
        ([0, 0, 1], [[0, 0, 1], [1, 0, 1], [1, 1, 1], [0, 1, 1]]),
        ([0, 0, -1], [[0, 0, 0], [0, 1, 0], [1, 1, 0], [1, 0, 0]]),
    ];
    let mut squares = Vec::new();
    for z in 0..s[3] {
        for y in 0..s[1] {
            for x in (0..s[0]).filter(|x| solid(*x, y, z)) {
                for (d, q) in &dirs {
                    if !solid(x + d[0], y + d[1], z + d[2]) && !(open && z == 0 && d[2] < 0) {
                        squares.push(q.map(|c| [z + c[2], y + c[1], x + c[0]]));
                    }
                }
            }
        }
    }
    let mut points: Vec<C> = squares.iter().flatten().copied().collect();
    points.sort_unstable();
    points.dedup();
    let ix = |p: &C| points.binary_search(p).unwrap() as u64;
    let t = squares.iter().map(|q| q.each_ref().map(ix)).flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]);
    let t = t.collect();
    (points.iter().map(|p| [p[2] as f64, p[1] as f64, p[0] as f64]).collect(), t)
}

/// AC-3, REQ-003: 20 000 triangles, closed and with the bottom left out.
#[test]
fn mesh_edges_equal_the_expected_list() {
    let mut lines = BLOCK.lines().skip(1).peekable();
    for (name, open) in [("closed", false), ("open", true)] {
        let head: Vec<&str> = lines.next().unwrap().split(' ').collect();
        let (v, t) = stepped_block(open);
        let check = t.iter().flatten().fold(0u128, |c, v| (c * 1_000_003 + u128::from(*v) + 1) % (1 << 61));
        assert_eq!(
            head,
            [name, "vertices", &v.len().to_string(), "triangles", &t.len().to_string(), "check", &check.to_string()]
        );
        let c = EdgeCurves::mesh_edges(id(1), FRAC_PI_6).unwrap();
        let got = curves(&c, &Nominal::Mesh(mesh(&v, &t)));
        assert_eq!(got.undecided, 0);
        for c in &got.curves {
            let Source::Mesh { kind, vertices } = &c.source else { panic!() };
            let list: Vec<String> = vertices.iter().map(u64::to_string).collect();
            let how = if c.closed { "closed" } else { "open" };
            assert_eq!(format!("{} {how} {}", kind.as_str(), list.join(" ")), lines.next().unwrap());
            assert_eq!(c.points, vertices.iter().map(|i| v[*i as usize]).collect::<Vec<_>>());
        }
        assert!(lines.peek().is_none_or(|l| l.starts_with("open vertices")), "polylines missing");
    }
    assert!(lines.next().is_none());
}

fn found(v: &[V3], t: &[[u64; 3]], least: f64) -> (Vec<(MeshEdge, bool, Vec<u64>)>, u64) {
    let got = curves(&EdgeCurves::mesh_edges(id(1), least).unwrap(), &Nominal::Mesh(mesh(v, t)));
    let list = got.curves.into_iter().map(|c| match c.source {
        Source::Mesh { kind, vertices } => (kind, c.closed, vertices),
        other => panic!("{other:?}"),
    });
    (list.collect(), got.undecided)
}

/// The threshold is inclusive, triangles wound the other way do not hide or make an edge, more than two
/// triangles at an edge and triangles without area are reported.
#[test]
fn odd_meshes() {
    use MeshEdge::{Boundary, Feature, NonManifold};
    // Two triangles folded by 45 degrees along 0-1.
    let v = [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, -1.0, 1.0], [0.5, 0.0, 0.0]];
    let (up, down) = ([0, 1, 2], [1, 0, 3]);
    let rim = |c: Vec<u64>| (Boundary, true, c);
    let fold = (Feature, false, vec![0, 1]);
    let quarter = std::f64::consts::FRAC_PI_4;
    let mesh4 = &v[..4];
    let (got, _) = found(mesh4, &[up, down], quarter);
    // The rim has the mesh on its left: 0-2 is walked 2 to 0 by the first triangle.
    assert_eq!(got, [rim(vec![0, 3, 1, 2]), fold.clone()]);
    assert_eq!(found(mesh4, &[up, down], quarter + 1e-12).0, [rim(vec![0, 3, 1, 2])]);
    // The second triangle wound backwards: the same fold.
    assert_eq!(found(mesh4, &[up, [0, 1, 3]], quarter - 1e-12).0.last(), Some(&fold));
    assert!(found(mesh4, &[up, [0, 1, 3]], quarter + 1e-12).0.iter().all(|c| c.0 == Boundary));
    // Three triangles at one edge.
    let fan = [[0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.5], [-1.0, 1.0, 0.5], [-1.0, -1.0, 0.5]];
    let (got, _) = found(&fan, &[[0, 1, 2], [0, 1, 3], [0, 1, 4]], 0.5);
    assert_eq!(got.last(), Some(&(NonManifold, false, vec![0, 1])));
    // A triangle without area beside a good one, and one with a repeated vertex, which counts for nothing.
    let (got, undecided) = found(&v, &[up, [0, 1, 4]], 0.5);
    assert_eq!(undecided, 1);
    assert!(got.iter().all(|c| c.0 == Boundary));
    assert_eq!(found(&v, &[up, [0, 1, 1]], 0.5), found(&v, &[up], 0.5));
    // The size of the mesh does not matter.
    let small = mesh4.iter().map(|p| p.map(|x| x * 1e-9)).collect::<Vec<_>>();
    assert_eq!(found(&small, &[up, down], quarter - 1e-9).0.last(), Some(&fold));
}

/// AC-4 and the other faults: nothing is returned, and the reason is named.
#[test]
fn a_faulty_call_gives_nothing() {
    let body = plate(1.0);
    let err = |c: &EdgeCurves, n: Nominal| eval(c, c.params(), &n).unwrap_err();
    let undefined = |reason| ConstructError::Undefined { reason };
    let edge = |name: &str| Nominal::Edge { body: body.clone(), edge: tid(name) };
    let c = EdgeCurves::brep_edge(id(1), 1e-6).unwrap();
    assert_eq!(err(&c, edge("nowhere")), undefined(UndefinedReason::UnknownEdge));
    assert_eq!(err(&c, edge("top")), undefined(UndefinedReason::UnknownEdge));
    assert_eq!(err(&c, Nominal::Body(body.clone())).code(), "invalid_params");
    let l = EdgeCurves::face_loops(id(1), 1e-6).unwrap();
    assert_eq!(
        err(&l, Nominal::Face { body: body.clone(), face: tid("line") }),
        undefined(UndefinedReason::UnknownFace)
    );
    let sphere = whole(SurfaceParams::Sphere { frame: Z, radius: 1.0 }, Sense::Same);
    assert_eq!(err(&l, Nominal::Face { body: sphere, face: tid("f") }), undefined(UndefinedReason::NoCurve));
    assert_eq!(
        err(&l, Nominal::Face { body: bump_face(Sense::Same), face: tid("f") }),
        undefined(UndefinedReason::NoCurve)
    );
    // A tolerance below what rounding leaves cannot be proven.
    let fine = EdgeCurves::brep_edge(id(1), 1e-16).unwrap();
    match err(&fine, edge("fillet")) {
        ConstructError::IllConditioned(c) => assert_eq!((c.measure(), c.value()), (Measure::ChordDepth, 1e-16)),
        other => panic!("{other:?}"),
    }
    // An end vertex 1 mm beside its curve.
    let arc = CurveDef::analytic(CurveParams::Circle { frame: Z, radius: 1.0 }).unwrap();
    let off = open_edge(arc, [1.0, 0.0, 0.0], [0.0, 1.001, 0.0], [0.0, FRAC_PI_2]);
    match err(&c, Nominal::Edge { body: off, edge: tid("e") }) {
        ConstructError::Mismatch(m) => {
            assert_eq!(m.what(), Agreement::EndVertex);
            assert!((m.value() - 1e-3).abs() < 1e-12);
        }
        other => panic!("{other:?}"),
    }
    for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(EdgeCurves::brep_edge(id(1), bad).unwrap_err().code(), "invalid_params");
        assert_eq!(EdgeCurves::mesh_edges(id(1), bad).unwrap_err().code(), "invalid_params");
    }
    assert_eq!(EdgeCurves::mesh_edges(id(1), 3.2).unwrap_err().code(), "invalid_params");
    assert_eq!(eval(&c, l.params(), &edge("line")).map(|_| ()), Ok(()), "the same named value");
    assert_eq!(eval(&c, fine.params(), &edge("line")).unwrap_err().code(), "invalid_params");
}

/// REQ-004 and D0: the same bits again, another nominal another result.
#[test]
fn the_declaration_is_what_the_result_depends_on() {
    let make = || EdgeCurves::face_loops(id(5), 1e-6).unwrap();
    let c = make();
    let top = |z| [Nominal::Face { body: plate(z), face: tid("top") }.input()];
    let first = harness::check(make, c.params(), &top(1.0), &top(-1.0)).unwrap().unwrap();
    let ids: Vec<_> = first.decl().inputs().iter().map(|i| i.id()).collect();
    assert_eq!(ids, [id(5)]);
    assert_ne!(c.params().digest(), EdgeCurves::face_loops(id(5), 1e-7).unwrap().params().digest());
    assert_eq!(
        first.output().digest().to_string(),
        "sha256:ea95f1ba6eb1f62caa65645e49d5f282bf8b9c83deb6ab12d08f65f17212d8e0"
    );
}

/// A band of a cylinder between two circles, stored by the convention or against it. The direction of the
/// loops alone says on which side of them such a face lies, so nothing is claimed to be measured.
#[test]
fn the_side_is_not_measured_on_a_face_that_closes_on_itself() {
    for (sense, right) in [(Sense::Same, true), (Sense::Same, false), (Sense::Reversed, true), (Sense::Reversed, false)]
    {
        let mut b = BodyBuilder::new([1; 16]);
        let loops = [(0.0, "bottom"), (1.0, "top")].map(|(z, name)| {
            let frame = Frame { origin: [0.0, 0.0, z], ..Z };
            let v = b.add_vertex([1.0, 0.0, z], None);
            let circle = CurveDef::analytic(CurveParams::Circle { frame, radius: 1.0 }).unwrap();
            let e = b.add_edge(Some(circle), v, v, [0.0, TAU], Some(name));
            let same = ((z == 0.0) == (sense == Sense::Same)) == right;
            let c = b.add_coedge(e, if same { Sense::Same } else { Sense::Reversed }, None, None);
            b.add_loop(vec![c], z == 0.0, None)
        });
        let s = SurfaceDef::analytic(SurfaceParams::Cylinder { frame: Z, radius: 1.0 }).unwrap();
        let f = b.add_face(s, sense, loops.to_vec(), Some("f"));
        b.add_shell(vec![f], false);
        let nominal = Nominal::Face { body: Arc::new(b.build().unwrap()), face: tid("f") };
        let got = curves(&EdgeCurves::face_loops(id(1), 1e-3).unwrap(), &nominal);
        for (c, up) in got.curves.iter().zip([true, false]) {
            assert!(!c.left_checked);
            let as_stored = (up == (sense == Sense::Same)) == right;
            assert_eq!(turning(&c.points, [0.0, 0.0, 1.0]) > 0.0, as_stored, "{sense:?} {right}");
        }
    }
}

/// The work ends when the result has too many points, and when the caller says so.
#[test]
fn a_call_has_a_limit_and_can_be_given_up() {
    use std::sync::atomic::{AtomicU32, Ordering};
    let of = |c: &EdgeCurves, n: &Nominal| match eval(c, c.params(), n) {
        Ok(e) => match e.output().as_compound() {
            Some(Geometry::EdgeCurves(c)) => Ok(c.curves.iter().map(|c| c.points.len()).sum::<usize>()),
            other => panic!("{other:?}"),
        },
        Err(e) => Err(e),
    };
    let (v, t) = stepped_block(true);
    let mesh = Nominal::Mesh(mesh(&v, &t));
    let body = plate(1.0);
    let calls = [
        (EdgeCurves::brep_edge(id(1), 1e-6).unwrap(), Nominal::Edge { body: body.clone(), edge: tid("free") }),
        (EdgeCurves::face_loops(id(1), 1e-6).unwrap(), Nominal::Face { body, face: tid("top") }),
        (EdgeCurves::mesh_edges(id(1), 0.5).unwrap(), mesh),
    ];
    for (c, nominal) in calls {
        let n = of(&c, &nominal).unwrap();
        assert_eq!(of(&c.clone().at_most(n), &nominal), Ok(n));
        for limit in [n - 1, n / 2, 1, 0] {
            assert_eq!(of(&c.clone().at_most(limit), &nominal), Err(ConstructError::TooMany { limit }));
        }
        let asked = Arc::new(AtomicU32::new(0));
        let given_up_after = |k: u32| {
            let count = Arc::clone(&asked);
            count.store(0, Ordering::Relaxed);
            c.clone().until(Arc::new(move || count.fetch_add(1, Ordering::Relaxed) >= k))
        };
        assert_eq!(of(&given_up_after(u32::MAX), &nominal), Ok(n));
        let all = asked.load(Ordering::Relaxed);
        assert!(all >= 3, "{all}");
        for k in [0, all / 2, all - 1] {
            assert_eq!(of(&given_up_after(k), &nominal), Err(ConstructError::Cancelled));
        }
        assert_eq!(of(&given_up_after(all), &nominal), Ok(n));
    }
}
