//! Which side of its loops a face lies on (GEO.CAD.TOPO.TRIM, amendment of 2026-12-23) and what a
//! body encloses (GEO.CAD.TOPO.VALID, REQ-004 and REQ-008): tori whose seam a window cuts, against closed
//! forms, and bodies cut by an independent program, against its areas and volumes.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "common/solids.rs"]
mod solids;
#[path = "common/torus.rs"]
mod torus;

use std::f64::consts::{FRAC_PI_2, TAU};

use common::J;
use fid_geo_cad::{
    classify_uv, derive_pcurves, validate, Body, BodyBuilder, CurveDef, CurveParams, Defect, DefectKind, EntityIx,
    Frame, Sense, SurfaceDef, SurfaceParams, TrimClass, TrimError, TrimIndex, Undecidable, DEFAULT_TOL_M,
    DEFAULT_VALID_TOL_M,
};
use fid_geo_nurbs::{AnalyticSurface, NurbsSurface, NurbsSurfaceParts, Surface};
use solids::{metres, turns, Place, Rng, IDENTITY, P3, SKEW};
use torus::{torus_face, Rect};

/// A torus with both its seams (`u = 0` and `v = 0`) as edges and a window `[-a, b] x [-c, d]` over the
/// point where they cross, or `[-a, b] x [c, d]` over the one, or `[a, b] x [-c, d]` over the other.
#[derive(Debug, Clone, Copy)]
enum Over {
    Both,
    U,
    V,
}

fn cut_seams(at: Place, sense: Sense, over: Over, [a, b, c, d]: [f64; 4]) -> Body {
    let (big, small) = (30.0, 10.0);
    let mut s = BodyBuilder::new(*b"torus-cut-seams0");
    let point = |u: f64, v: f64| {
        let rho = big + small * v.cos();
        metres(at.point([rho * u.cos(), rho * u.sin(), small * v.sin()]))
    };
    let frame = |o: P3, z: P3, x: P3| Frame { origin: metres(at.point(o)), axis: at.dir(z), ref_dir: at.dir(x) };
    let mut spots: Vec<([f64; 2], usize)> = Vec::new();
    let mut edges: Vec<([[f64; 2]; 2], usize)> = Vec::new();
    // The loop as corners of the chart, material on the left; an edge is used again where the same two
    // points of the torus come again.
    let t = TAU;
    let walk: Vec<[f64; 2]> = match over {
        Over::Both => vec![
            [b, 0.0],
            [t - a, 0.0],
            [t - a, d],
            [t, d],
            [t, t - c],
            [t - a, t - c],
            [t - a, t],
            [b, t],
            [b, t - c],
            [0.0, t - c],
            [0.0, d],
            [b, d],
        ],
        Over::U => vec![
            [0.0, 0.0],
            [t, 0.0],
            [t, c],
            [t - a, c],
            [t - a, d],
            [t, d],
            [t, t],
            [0.0, t],
            [0.0, d],
            [b, d],
            [b, c],
            [0.0, c],
        ],
        Over::V => vec![
            [0.0, 0.0],
            [a, 0.0],
            [a, d],
            [b, d],
            [b, 0.0],
            [t, 0.0],
            [t, t],
            [b, t],
            [b, t - c],
            [a, t - c],
            [a, t],
            [0.0, t],
        ],
    };
    let same = |p: f64, q: f64| ((p - q) / TAU - ((p - q) / TAU).round()).abs() < 1e-9;
    let mut uses = Vec::new();
    for (i, &p) in walk.iter().enumerate() {
        let q = walk[(i + 1) % walk.len()];
        let mut vertex = |x: [f64; 2]| {
            if let Some((_, v)) = spots.iter().find(|(y, _)| same(x[0], y[0]) && same(x[1], y[1])) {
                return *v;
            }
            let v = s.add_vertex(point(x[0], x[1]), None);
            spots.push((x, v));
            v
        };
        let along = usize::from(p[0] == q[0]);
        let forward = q[along] > p[along];
        let (lo, hi) = if forward { (p, q) } else { (q, p) };
        let (v0, v1) = (vertex(lo), vertex(hi));
        let known = edges.iter().find(|(e, _)| {
            let near = |x: [f64; 2], y: [f64; 2]| same(x[0], y[0]) && same(x[1], y[1]);
            near(e[0], lo) && near(e[1], hi) && (e[0][along] - e[1][along]).abs() > 1e-9
        });
        let edge = match known {
            Some((_, e)) => *e,
            None => {
                let (u, v) = (lo[0], lo[1]);
                let (f, r) = if along == 0 {
                    (frame([0.0, 0.0, small * v.sin()], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]), big + small * v.cos())
                } else {
                    let e = [u.cos(), u.sin(), 0.0];
                    (frame([big * e[0], big * e[1], 0.0], [e[1], -e[0], 0.0], e), small)
                };
                let c = CurveDef::analytic(CurveParams::Circle { frame: f, radius: r / 1000.0 }).unwrap();
                let e = s.add_edge(Some(c), v0, v1, [lo[along], hi[along]], None);
                edges.push(([lo, hi], e));
                e
            }
        };
        uses.push((edge, forward));
    }
    if sense == Sense::Reversed {
        uses.reverse();
    }
    let cs = uses
        .into_iter()
        .map(|(e, f)| {
            let way = if f == (sense == Sense::Same) { Sense::Same } else { Sense::Reversed };
            s.add_coedge(e, way, None, None)
        })
        .collect();
    let l = s.add_loop(cs, true, None);
    let surface = SurfaceParams::Torus {
        frame: frame([0.0; 3], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
        major_radius: big / 1000.0,
        minor_radius: small / 1000.0,
    };
    let f = s.add_face(SurfaceDef::analytic(surface).unwrap(), sense, vec![l], None);
    s.add_shell(vec![f], false);
    s.build().unwrap()
}

/// A torus whose seams a window cuts: the counted boundary lies in pieces in several chart copies.
#[test]
fn a_window_over_the_seams_of_a_torus() {
    let mut rng = Rng::new("torus-cut-seams");
    let (mut done, mut bad) = (0, Vec::new());
    for at in [IDENTITY, SKEW].into_iter().chain(turns(6)) {
        for over in [Over::Both, Over::U, Over::V] {
            for small in [false, true] {
                let far = if small { 0.4 } else { 2.9 };
                let mut r = || rng.within(0.05, far);
                let [x, y, z, w] = [r(), r(), r(), r()];
                let (size, window) = match over {
                    Over::Both => ([x, y, z, w], Rect::new([-x, y], [-z, w], true)),
                    Over::U => ([x, y, z, z + w], Rect::new([-x, y], [z, z + w], true)),
                    Over::V => ([x, x + y, z, w], Rect::new([x, x + y], [-z, w], true)),
                };
                for sense in [Sense::Same, Sense::Reversed] {
                    let body = cut_seams(at, sense, over, size);
                    let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
                    let ix = TrimIndex::build(&body, &pc, body.loops()[0].face()).unwrap();
                    let name = format!("{at:?} {over:?} {size:?} {sense:?}");
                    assert_eq!(ix.undecidable(), None, "{name}");
                    let v = validate(&body, DEFAULT_VALID_TOL_M, None).unwrap();
                    assert!(v.is_valid(), "{name}: {v:?}");
                    for i in 0..60 {
                        let mut uv = [rng.within(-TAU, 2.0 * TAU), rng.within(-TAU, 2.0 * TAU)];
                        if i % 3 == 0 {
                            // In or near the window.
                            uv = [rng.within(-3.0, 3.0), rng.within(-3.0, 3.0)];
                        }
                        let depth = window.depth(uv);
                        if depth.abs() < 1e-5 {
                            continue;
                        }
                        done += 1;
                        let want = if depth < 0.0 { TrimClass::Inside } else { TrimClass::Outside };
                        let got = classify_uv(&ix, uv[0], uv[1], 1e-8).unwrap();
                        if got != want {
                            bad.push(format!("{name} at {uv:?}: {got:?}"));
                        }
                    }
                }
            }
        }
    }
    assert!(done > 5_500, "{done}");
    assert!(bad.is_empty(), "{} of {done} wrong, first {}", bad.len(), bad[0]);
}

/// Nothing but the direction of the loops says which side of them is the face of a torus. Two loops that
/// contradict each other are refused, whichever is the smaller.
#[test]
fn loops_that_contradict_each_other_are_refused() {
    let (a, b) = ([[0.5, 0.9], [-0.4, 0.4]], [[2.0, 3.6], [1.0, 2.8]]);
    for (one, two) in [(a, b), (b, a)] {
        let rects = [Rect::new(one[0], one[1], true), Rect::new(two[0], two[1], false)];
        for sense in [Sense::Same, Sense::Reversed] {
            let body = torus_face(SKEW, 30.0, 10.0, sense, &rects, false).unwrap();
            let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
            let ix = TrimIndex::build(&body, &pc, body.loops()[0].face()).unwrap();
            assert!(matches!(ix.undecidable(), Some(Undecidable::LoopsDisagree { .. })), "{:?}", ix.undecidable());
            for uv in [[0.7, 0.0], [2.5, 2.0], [5.0, 5.0]] {
                let got = classify_uv(&ix, uv[0], uv[1], 1e-8);
                assert!(matches!(got, Err(TrimError::Undecidable(Undecidable::LoopsDisagree { .. }))), "{got:?}");
            }
            let v = validate(&body, DEFAULT_VALID_TOL_M, None).unwrap();
            assert!(!v.is_valid() && v.unchecked.iter().any(|u| u.reason == "LoopsDisagree"), "{v:?}");
        }
    }
}

/// The ball of radius 20 mm as a rational surface that is closed in `u` and ends in the poles.
fn spline_ball() -> SurfaceDef {
    let (r, w) = (0.02, std::f64::consts::FRAC_1_SQRT_2);
    let round = [
        [1.0, 0.0],
        [1.0, 1.0],
        [0.0, 1.0],
        [-1.0, 1.0],
        [-1.0, 0.0],
        [-1.0, -1.0],
        [0.0, -1.0],
        [1.0, -1.0],
        [1.0, 0.0],
    ];
    let half = [[0.0, -1.0], [1.0, -1.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let (mut ctrl, mut weights) = (Vec::new(), Vec::new());
    for (i, [x, y]) in round.into_iter().enumerate() {
        for (j, [d, z]) in half.into_iter().enumerate() {
            ctrl.push([r * d * x, r * d * y, r * z]);
            weights.push([1.0, w][i % 2] * [1.0, w][j % 2]);
        }
    }
    let knots = |n: usize| {
        let inner = (1..n).flat_map(|k| [k as f64 / n as f64; 2]);
        [0.0; 3].into_iter().chain(inner).chain([1.0; 3]).collect::<Vec<f64>>()
    };
    let parts = NurbsSurfaceParts {
        degree_u: 2,
        degree_v: 2,
        knots_u: knots(4),
        knots_v: knots(2),
        n_u: 9,
        n_v: 5,
        ctrl,
        weights: Some(weights),
        periodic_u: true,
        periodic_v: false,
    };
    SurfaceDef::nurbs(NurbsSurface::new(parts).unwrap()).unwrap()
}

/// A spline surface without edges is the whole surface: nothing has to be decided.
#[test]
fn a_spline_ball_without_edges() {
    for sense in [Sense::Same, Sense::Reversed] {
        let mut b = BodyBuilder::new(*b"spline-ball-test");
        let f = b.add_face(spline_ball(), sense, vec![], None);
        b.add_shell(vec![f], true);
        let body = b.build().unwrap();
        let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
        let Some(EntityIx::Face(f)) = body.lookup(body.faces()[0].id()) else { panic!() };
        let ix = TrimIndex::build(&body, &pc, f).unwrap();
        for uv in [[0.3, 0.4], [-2.7, 1.0], [0.0, 0.0], [1.0, 0.99]] {
            assert_eq!(classify_uv(&ix, uv[0], uv[1], 1e-8), Ok(TrimClass::Inside));
        }
        let v = validate(&body, DEFAULT_VALID_TOL_M, None).unwrap();
        if sense == Sense::Same {
            assert!(v.defects.is_empty(), "{v:?}");
        } else {
            let [Defect::InsideOut { volume_m3, .. }] = v.defects.as_slice() else { panic!("{v:?}") };
            let ball = 4.0 / 3.0 * std::f64::consts::PI * 0.02f64.powi(3);
            assert!((volume_m3 + ball).abs() < 1e-3 * ball, "{volume_m3}");
        }
    }
}

/// A sieve: 900 windows in a ring. The time of the check goes with the number of windows, not with its square,
/// and one window that is turned round is found among them.
#[test]
fn a_ring_with_many_windows() {
    let mut rects = Vec::new();
    for i in 0..30 {
        for j in 0..30 {
            let (u, v) = (TAU * f64::from(i) / 30.0, TAU * f64::from(j) / 30.0);
            rects.push(Rect::new([u, u + 0.1], [v, v + 0.12], true));
        }
    }
    for turned in [None, Some(437)] {
        if let Some(r) = turned.and_then(|i: usize| rects.get_mut(i)) {
            r.hole = false;
        }
        let body = torus_face(SKEW, 30.0, 10.0, Sense::Same, &rects, false).unwrap();
        let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
        let ix = TrimIndex::build(&body, &pc, body.loops()[0].face()).unwrap();
        let refused = matches!(ix.undecidable(), Some(Undecidable::LoopsDisagree { .. }));
        assert_eq!(refused, turned.is_some(), "{:?}", ix.undecidable());
        if turned.is_none() {
            assert_eq!(classify_uv(&ix, 0.05, 0.06, 1e-8), Ok(TrimClass::Outside));
            assert_eq!(classify_uv(&ix, 0.15, 0.06, 1e-8), Ok(TrimClass::Inside));
        }
    }
}

/// `x` with `f` done to every vector of its geometry (`true`: a point).
fn place(x: &J, at: Place) -> J {
    let turned = |v: &J, point: bool| {
        let v = v.v3();
        let r = if point { at.point(v.map(|c| c * 1000.0)).map(|c| c / 1000.0) } else { at.dir(v) };
        J::Arr(r.iter().map(|c| J::Num(*c)).collect())
    };
    match x {
        J::Obj(m) => J::Obj(
            m.iter()
                .map(|(k, v)| {
                    let new = match k.as_str() {
                        "point" | "origin" => turned(v, true),
                        "axis" | "ref_dir" => turned(v, false),
                        "ctrl" => J::Arr(v.arr().iter().map(|p| turned(p, true)).collect()),
                        _ => place(v, at),
                    };
                    (k.clone(), new)
                })
                .collect(),
        ),
        J::Arr(a) => J::Arr(a.iter().map(|v| place(v, at)).collect()),
        J::Str(s) => J::Str(s.clone()),
        J::Num(n) => J::Num(*n),
        J::Bool(b) => J::Bool(*b),
        J::Null => J::Null,
    }
}

/// The same body with its faces looking the other way.
fn inside_out(x: &J) -> J {
    let turn = |s: &J| J::Str(if s.str() == "same" { "reversed" } else { "same" }.into());
    let J::Obj(m) = x else { panic!() };
    let mut m = m.clone();
    for list in ["coedges", "faces"] {
        let items = m[list].arr().iter().map(|c| {
            let J::Obj(c) = c else { panic!() };
            let mut c = c.clone();
            c.insert("sense".into(), turn(&c["sense"]));
            J::Obj(c)
        });
        let items = J::Arr(items.collect());
        m.insert(list.into(), items);
    }
    let loops = m["loops"].arr().iter().map(|l| {
        let J::Obj(l) = l else { panic!() };
        let mut l = l.clone();
        let back = J::Arr(l["coedges"].arr().iter().rev().map(|c| J::Num(c.f())).collect());
        l.insert("coedges".into(), back);
        J::Obj(l)
    });
    let loops = J::Arr(loops.collect());
    m.insert("loops".into(), loops);
    J::Obj(m)
}

/// Area and volume of a body, summed over a grid of its charts from what TRIM says of each point.
fn sampled(body: &Body, n: usize) -> (f64, f64) {
    let pc = derive_pcurves(body, DEFAULT_TOL_M).unwrap();
    let o = body.vertices()[0].point();
    let (mut area, mut volume) = (0.0, 0.0);
    for face in body.faces() {
        let Some(EntityIx::Face(f)) = body.lookup(face.id()) else { panic!() };
        let ix = TrimIndex::build(body, &pc, f).unwrap();
        assert_eq!(ix.undecidable(), None);
        let s = face.surface().as_analytic().unwrap();
        let mut range = [[f64::INFINITY, f64::NEG_INFINITY]; 2];
        for g in ix.segments() {
            for (k, r) in range.iter_mut().enumerate() {
                *r = [r[0].min(g.bbox[0][k]), r[1].max(g.bbox[1][k])];
            }
        }
        for (r, p) in range.iter_mut().zip([ix.chart().period_u, ix.chart().period_v]) {
            if let Some(p) = p {
                *r = [0.0, p];
            }
        }
        match s {
            AnalyticSurface::Sphere(_) => range[1] = [-FRAC_PI_2, FRAC_PI_2],
            AnalyticSurface::Cone(c) => {
                let apex = -c.radius() / c.half_angle().tan();
                if apex > range[1][1] {
                    range[1][1] = apex;
                } else if apex < range[1][0] {
                    range[1][0] = apex;
                }
            }
            _ => {}
        }
        let step = range.map(|r| (r[1] - r[0]) / n as f64);
        for k in 0..n * n {
            let uv = [0, 1].map(|d| range[d][0] + step[d] * ([k % n, k / n][d] as f64 + 0.5));
            if classify_uv(&ix, uv[0], uv[1], 1e-8).unwrap() == TrimClass::Outside {
                continue;
            }
            let d = s.eval(uv[0], uv[1], 1).unwrap();
            let c = solids::cross(d.su.unwrap(), d.sv.unwrap());
            let way = if face.sense() == Sense::Same { 1.0 } else { -1.0 };
            area += solids::len(c) * step[0] * step[1];
            volume += way * solids::dot(solids::diff(d.p, o), c) / 3.0 * step[0] * step[1];
        }
    }
    (area, volume)
}

/// Balls, tori, cylinders and cones cut by planes, boxes and cylinders (`make_side_fixtures.py`).
#[test]
fn bodies_of_an_independent_program() {
    let cases = common::load("sides.json");
    let cases = cases.get("bodies").arr();
    assert!(cases.len() >= 40, "{}", cases.len());
    for (i, case) in cases.iter().enumerate() {
        let name = case.get("name").str();
        let (area, volume) = (case.get("area_m2").f(), case.get("volume_m3").f());
        let script = case.get("script");
        let places = [IDENTITY, turns(6)[i % 6]];
        for (k, at) in places.into_iter().enumerate() {
            let script = place(script, at);
            let body = common::builder(&script).build().unwrap();
            let v = validate(&body, DEFAULT_VALID_TOL_M, None).unwrap();
            assert!(!v.defects.iter().any(|d| of_side(d.kind())), "{name} {k}: {:?}", v.defects);
            assert!(!v.unchecked.iter().any(|u| of_side(u.check)), "{name} {k}: {:?}", v.unchecked);
            let (a, w) = sampled(&body, 28);
            assert!((a - area).abs() < 0.1 * area, "{name} {k}: area {a}, not {area}");
            // A point of a surface is at most 0.08 m from the first vertex.
            assert!((w - volume).abs() < 0.1 * area * 0.08 / 3.0, "{name} {k}: volume {w}, not {volume}");
            let turned = common::builder(&inside_out(&script)).build().unwrap();
            let v = validate(&turned, DEFAULT_VALID_TOL_M, None).unwrap();
            let sides: Vec<&Defect> = v.defects.iter().filter(|d| of_side(d.kind())).collect();
            let [Defect::InsideOut { volume_m3, .. }] = sides.as_slice() else { panic!("{name} {k}: {v:?}") };
            assert!((volume_m3 + volume).abs() < 1e-5 * volume, "{name} {k}: {volume_m3}, not -{volume}");
        }
    }
}

fn of_side(k: DefectKind) -> bool {
    matches!(k, DefectKind::InconsistentOrientation | DefectKind::InsideOut)
}

/// The body with the sense of face `f` turned round and nothing else.
fn wrong_sense(x: &J, f: usize) -> J {
    let J::Obj(m) = x else { panic!() };
    let mut m = m.clone();
    let mut faces = m["faces"].arr().to_vec();
    let J::Obj(face) = &mut faces[f] else { panic!() };
    let other = if face["sense"].str() == "same" { "reversed" } else { "same" };
    face.insert("sense".into(), J::Str(other.into()));
    m.insert("faces".into(), J::Arr(faces));
    J::Obj(m)
}

/// AC-7. A few chords of each edge do not even give the sign of what these enclose.
#[test]
fn slim_rings_and_slices() {
    let cases = common::load("slim.json");
    let cases = cases.get("bodies").arr();
    assert_eq!(cases.len(), 8);
    for case in cases {
        let (name, volume) = (case.get("name").str(), case.get("volume_m3").f());
        let script = case.get("script");
        let v = validate(&common::builder(script).build().unwrap(), DEFAULT_VALID_TOL_M, None).unwrap();
        if name == "foil" {
            // 10 nm thick, no more than the curves are known to: no sign.
            assert!(v.unchecked.iter().any(|u| u.reason == "VolumeUndecided"), "{name}: {v:?}");
            continue;
        }
        assert!(v.is_valid(), "{name}: {v:?}");
        let v = validate(&common::builder(&inside_out(script)).build().unwrap(), DEFAULT_VALID_TOL_M, None).unwrap();
        let [Defect::InsideOut { volume_m3, .. }] = v.defects.as_slice() else { panic!("{name}: {v:?}") };
        assert!((volume_m3 + volume).abs() < 0.02 * volume, "{name}: {volume_m3}, not -{volume}");
    }
}

/// AC-8: a patch of a ball or a torus with the wrong sense folds back on the tangent faces beside it.
#[test]
fn a_rounded_corner_with_the_wrong_sense() {
    let cases = common::load("rounds.json");
    let mut patches = 0;
    for case in cases.get("bodies").arr() {
        let name = case.get("name").str();
        let script = case.get("script");
        let v = validate(&common::builder(script).build().unwrap(), DEFAULT_VALID_TOL_M, None).unwrap();
        assert!(v.is_valid(), "{name}: {v:?}");
        for (f, face) in script.get("faces").arr().iter().enumerate() {
            let kind = face.get("surface").get("type").str();
            if ["knife", "bore_beside_seam"].contains(&name) || !["sphere", "torus"].contains(&kind) {
                continue;
            }
            patches += 1;
            let body = common::builder(&wrong_sense(script, f)).build().unwrap();
            let v = validate(&body, DEFAULT_VALID_TOL_M, None).unwrap();
            // Every edge to another face, and nothing else about sides.
            let uses = |g: usize| -> Vec<usize> {
                let loops = script.get("faces").arr()[g].get("loops").arr().iter().map(J::u);
                let coedges = loops.flat_map(|l| script.get("loops").arr()[l].get("coedges").arr().iter().map(J::u));
                coedges.map(|c| script.get("coedges").arr()[c].get("edge").u()).collect()
            };
            let own = uses(f);
            let edges = own.iter().filter(|e| own.iter().filter(|o| o == e).count() == 1).count();
            if name == "boss_cut" {
                // It has sharp edges as well: said to be undecided.
                let n = v.unchecked.iter().filter(|u| u.reason == "FoldedBack").count();
                assert!(n > 0 && !v.is_valid(), "{name} {f}: {v:?}");
                continue;
            }
            let hit = v.defects.iter().filter(|d| d.kind() == DefectKind::InconsistentOrientation).count();
            assert_eq!(hit, edges, "{name} {f} {kind}: {v:?}");
            assert_eq!(v.defects.iter().filter(|d| of_side(d.kind())).count(), hit, "{name} {f}: {v:?}");
        }
    }
    assert!(patches >= 11, "{patches}");
}
