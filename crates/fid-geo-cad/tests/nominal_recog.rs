//! GEO.CAD.NOMINAL.RECOG acceptance tests. Fixtures and expected (generating) values:
//! `fixtures/geo/cad/nominal/nurbs_primitives.json`, `cylinder_perturbed.json` and
//! `freeform.json`, written by `tools/fixtures/nurbs_primitives.py` (independent stdlib Python,
//! exact rational NURBS constructions). The surfaces built in this file are axis-aligned exact
//! constructions whose expected values are their own construction inputs.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::J;
use fid_geo_cad::{
    map_edge, map_face, recognise_edge, recognise_face, recognise_face_with, resolution_floor_m, Body, BodyBuilder,
    CandidateResult, Curve2, CurveDef, CurveParams, DirectError, DirectResult, EdgeIx, EntityIx, EntityKind, FaceIx,
    Frame, Label, Material, Method, NominalElement, NominalKind, NominalParams, NotBuilt, RecogError, RecogParams,
    Recognised, Recognition, Sense, SurfaceDef, SurfaceParams, TopologyId, UnsupportedKind, MAX_BOUNDARY_EDGES,
};
use fid_geo_nurbs::{NurbsSurface, NurbsSurfaceParts};

const W: f64 = core::f64::consts::FRAC_1_SQRT_2;

fn load(name: &str) -> J {
    common::load(&format!("../nominal/{name}"))
}

fn body_of(script: &J) -> Body {
    common::builder(script).build().unwrap()
}

fn id(label: &str) -> TopologyId {
    TopologyId::Imported(Label::new(label).unwrap())
}

fn face_ix(body: &Body, label: &str) -> FaceIx {
    match body.lookup(&id(label)) {
        Some(EntityIx::Face(ix)) => ix,
        other => panic!("{label}: {other:?}"),
    }
}

fn edge_ix(body: &Body, label: &str) -> EdgeIx {
    match body.lookup(&id(label)) {
        Some(EntityIx::Edge(ix)) => ix,
        other => panic!("{label}: {other:?}"),
    }
}

fn params(tol_m: f64, grid: u32) -> RecogParams {
    RecogParams { tol_m, grid }
}

fn recognised(r: Recognition) -> Recognised {
    match r {
        Recognition::Element(e) => e,
        other => panic!("not recognised: {other:?}"),
    }
}

// ---------------------------------------------------------------- vector helpers (test side)

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn norm(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

/// Angle between two lines with directions `a`, `b` (sign ignored).
fn line_angle(a: [f64; 3], b: [f64; 3]) -> f64 {
    norm(cross(a, b)).atan2(dot(a, b).abs())
}

/// Angle between two directions (sign kept).
fn dir_angle(a: [f64; 3], b: [f64; 3]) -> f64 {
    norm(cross(a, b)).atan2(dot(a, b))
}

/// Distance from `q` to the line through `o` along unit `d`.
fn to_line(q: [f64; 3], o: [f64; 3], d: [f64; 3]) -> f64 {
    norm(cross(sub(q, o), d)) / norm(d)
}

const LEN: f64 = 1e-12;
const ANG: f64 = 1e-12;

fn close(what: &str, got: f64, want: f64, tol: f64) {
    assert!((got - want).abs() <= tol, "{what}: got {got:e}, want {want:e} (tol {tol:e})");
}

/// AC-1 parameter comparison of a recognised element against the fixture's generating values.
fn check_against(label: &str, el: &NominalElement, want: &J) {
    let o = want.get("origin").v3();
    let z = want.get("axis").v3();
    let x = want.get("ref_dir").v3();
    match *el.params() {
        NominalParams::Plane { frame } => {
            assert_eq!(want.get("kind").str(), "plane");
            close(&format!("{label} normal"), dir_angle(frame.axis, z), 0.0, ANG);
            close(&format!("{label} offset"), dot(sub(frame.origin, o), z), 0.0, LEN);
        }
        NominalParams::Sphere { frame, radius } => {
            assert_eq!(want.get("kind").str(), "sphere");
            close(&format!("{label} centre"), norm(sub(frame.origin, o)), 0.0, LEN);
            close(&format!("{label} radius"), radius, want.get("radius").f(), LEN);
        }
        NominalParams::Cylinder { frame, radius } => {
            assert_eq!(want.get("kind").str(), "cylinder");
            close(&format!("{label} axis"), line_angle(frame.axis, z), 0.0, ANG);
            close(&format!("{label} axis offset"), to_line(o, frame.origin, frame.axis), 0.0, LEN);
            close(&format!("{label} radius"), radius, want.get("radius").f(), LEN);
        }
        NominalParams::Cone { frame, radius, half_angle } => {
            assert_eq!(want.get("kind").str(), "cone");
            let a = want.get("half_angle").f();
            // Same orientation: the radius grows along +axis in both.
            close(&format!("{label} axis"), dir_angle(frame.axis, z), 0.0, ANG);
            close(&format!("{label} half-angle"), half_angle, a, ANG);
            close(&format!("{label} axis offset"), to_line(o, frame.origin, frame.axis), 0.0, LEN);
            // Radius at the recognised origin's height on the generating cone.
            let h = dot(sub(frame.origin, o), z);
            close(&format!("{label} radius"), radius, want.get("radius").f() + h * a.tan(), LEN);
        }
        NominalParams::Torus { frame, major_radius, minor_radius } => {
            assert_eq!(want.get("kind").str(), "torus");
            close(&format!("{label} centre"), norm(sub(frame.origin, o)), 0.0, LEN);
            close(&format!("{label} axis"), line_angle(frame.axis, z), 0.0, ANG);
            close(&format!("{label} major"), major_radius, want.get("major_radius").f(), LEN);
            close(&format!("{label} minor"), minor_radius, want.get("minor_radius").f(), LEN);
        }
        NominalParams::Line { frame } => {
            assert_eq!(want.get("kind").str(), "line");
            // The line runs along ref_dir.
            close(&format!("{label} direction"), line_angle(frame.ref_dir, x), 0.0, ANG);
            close(&format!("{label} offset"), to_line(o, frame.origin, frame.ref_dir), 0.0, LEN);
        }
        NominalParams::Circle { frame, radius } => {
            assert_eq!(want.get("kind").str(), "circle");
            close(&format!("{label} centre"), norm(sub(frame.origin, o)), 0.0, LEN);
            close(&format!("{label} axis"), line_angle(frame.axis, z), 0.0, ANG);
            close(&format!("{label} radius"), radius, want.get("radius").f(), LEN);
        }
        NominalParams::Point { .. } => panic!("{label}: point"),
    }
}

fn kind_of(s: &str) -> NominalKind {
    match s {
        "plane" => NominalKind::Plane,
        "sphere" => NominalKind::Sphere,
        "cylinder" => NominalKind::Cylinder,
        "cone" => NominalKind::Cone,
        "torus" => NominalKind::Torus,
        "line" => NominalKind::Line,
        "circle" => NominalKind::Circle,
        k => panic!("kind {k}"),
    }
}

const FACES: [&str; 5] = ["f_plane", "f_cylinder", "f_cone", "f_sphere", "f_torus"];
const EDGES: [&str; 2] = ["e_line", "e_circle"];

// ---------------------------------------------------------------- AC-1

#[test]
fn ac1_five_surfaces_and_two_edges_recognised() {
    let script = load("nurbs_primitives.json");
    let body = body_of(&script);
    let exp = script.get("expected");
    for label in FACES {
        let r = recognised(recognise_face(&body, face_ix(&body, label), RecogParams::default()).unwrap());
        let want = exp.get(label);
        let el = r.element();
        assert_eq!(el.kind(), kind_of(want.get("kind").str()), "{label}");
        assert_eq!(el.method(), Method::Recognised, "{label}");
        assert!(el.max_deviation_m() < 1e-12, "{label}: deviation {:e}", el.max_deviation_m());
        assert_eq!(el.sources(), &[id(label)][..]);
        assert_eq!(el.extent(), &fid_geo_cad::Extent::NotDefined);
        let material = if want.get("material").str() == "outside" { Material::Outside } else { Material::Inside };
        assert_eq!(el.material(), Some(material), "{label}");
        check_against(label, el, want);
        // The stated sample set: a face without loops keeps the whole 17 x 17 grid.
        let s = r.samples();
        assert_eq!((s.grid, s.grid_points, s.grid_kept, s.edges, s.edge_points), (Some(17), 289, 289, 0, 0));
        assert_eq!(s.checked(), 289);
        assert_eq!(r.outcomes().len(), 8, "{label}: every candidate is reported");
        assert_eq!(r.tol_m(), 1e-7);
        assert!(r.floor_m() > 0.0 && r.floor_m() < 1e-12, "{label}: floor {:e}", r.floor_m());
        assert!(!r.near_tolerance());
    }
    for label in EDGES {
        let r = recognised(recognise_edge(&body, edge_ix(&body, label), RecogParams::default()).unwrap());
        let want = exp.get(label);
        let el = r.element();
        assert_eq!(el.kind(), kind_of(want.get("kind").str()), "{label}");
        assert_eq!(el.method(), Method::Recognised);
        assert!(el.max_deviation_m() < 1e-12, "{label}: deviation {:e}", el.max_deviation_m());
        assert_eq!(el.material(), None);
        check_against(label, el, want);
        let s = r.samples();
        assert_eq!((s.grid, s.grid_points, s.grid_kept, s.edges, s.edge_points), (None, 0, 0, 1, 33));
        assert_eq!(r.outcomes().len(), 2);
    }
}

/// The plane face also passes the sphere test only at a huge radius; a plane is reported as a
/// plane, a cylinder as a cylinder: the first passing kind in the fixed order wins and the later
/// kinds' outcomes are still reported (REQ-004).
#[test]
fn req004_first_kind_in_the_fixed_order_wins_and_later_ones_are_reported() {
    let script = load("nurbs_primitives.json");
    let body = body_of(&script);
    // At 5 cm every candidate built on the sphere face is within tolerance of its samples or
    // not; the plane comes first and wins.
    let r = recognised(recognise_face(&body, face_ix(&body, "f_sphere"), params(0.05, 17)).unwrap());
    assert_eq!(r.element().kind(), NominalKind::Plane);
    let sphere = r.outcomes().iter().find(|o| o.kind == NominalKind::Sphere).unwrap();
    match sphere.result {
        CandidateResult::Built { max_deviation_m, .. } => assert!(max_deviation_m < 1e-12),
        other => panic!("{other:?}"),
    }
    // At the default tolerance the sphere is the first passing kind.
    let r = recognised(recognise_face(&body, face_ix(&body, "f_sphere"), RecogParams::default()).unwrap());
    assert_eq!(r.element().kind(), NominalKind::Sphere);
    // The sphere is umbilic: no cylinder, cone or torus is built, each with its reason.
    for o in r.outcomes() {
        if matches!(o.kind, NominalKind::Cylinder | NominalKind::Cone | NominalKind::Torus) {
            assert_eq!(o.result, CandidateResult::NotBuilt(NotBuilt::Umbilic), "{o:?}");
        }
    }
}

// ---------------------------------------------------------------- AC-2

#[test]
fn ac2_freeform_bump_is_not_recognised() {
    let script = load("freeform.json");
    let body = body_of(&script);
    let f = face_ix(&body, "f_bump");
    match recognise_face(&body, f, RecogParams::default()).unwrap() {
        Recognition::NotRecognised(n) => {
            assert_eq!(n.entity(), &id("f_bump"));
            let best = n.best_deviation_m().unwrap();
            assert!(best > 1e-4, "best deviation {best:e}");
            assert!(n.best_kind().is_some());
            assert_eq!(n.outcomes().len(), 8);
            assert_eq!(n.samples().checked(), 289);
            assert!(!n.near_tolerance());
            // No outcome reaches the tolerance.
            for o in n.outcomes() {
                if let CandidateResult::Built { max_deviation_m, .. } = o.result {
                    assert!(max_deviation_m > 1e-7, "{o:?}");
                }
            }
        }
        other => panic!("{other:?}"),
    }
}

// ---------------------------------------------------------------- AC-3

#[test]
fn ac3_perturbed_cylinder_tolerance_boundary() {
    let script = load("cylinder_perturbed.json");
    let body = body_of(&script);
    let f = face_ix(&body, "f_cylinder");
    let want = script.get("expected").get("f_cylinder");
    let dev = want.get("max_grid_deviation_m").f();
    match recognise_face(&body, f, params(1e-7, 17)).unwrap() {
        Recognition::NotRecognised(n) => {
            assert_eq!(n.best_kind(), Some(NominalKind::Cylinder));
            close("best deviation", n.best_deviation_m().unwrap(), dev, 1e-12);
        }
        other => panic!("{other:?}"),
    }
    let r = recognised(recognise_face(&body, f, params(1e-5, 17)).unwrap());
    let el = r.element();
    assert_eq!(el.kind(), NominalKind::Cylinder);
    close("deviation", el.max_deviation_m(), dev, 1e-12);
    check_against("perturbed", el, want);
    // The worst sample is grid point (0, 0), sample 0, as the oracle says.
    let chosen = r.outcomes().iter().find(|o| o.kind == NominalKind::Cylinder && o.variant == r.variant()).unwrap();
    match chosen.result {
        CandidateResult::Built { worst_sample, .. } => assert_eq!(worst_sample, 0),
        other => panic!("{other:?}"),
    }
    assert!(!r.near_tolerance());
}

#[test]
fn near_tolerance_is_reported_at_the_exact_boundary() {
    let script = load("cylinder_perturbed.json");
    let body = body_of(&script);
    let f = face_ix(&body, "f_cylinder");
    let r = recognised(recognise_face(&body, f, params(1e-5, 17)).unwrap());
    let d = r.element().max_deviation_m();
    // tol == deviation: accepted (at most tol), and flagged as resting on rounding.
    let at = recognised(recognise_face(&body, f, params(d, 17)).unwrap());
    assert_eq!(at.element().max_deviation_m(), d);
    assert!(at.near_tolerance());
    // One ulp below: refused, and flagged too.
    let below = f64::from_bits(d.to_bits() - 1);
    match recognise_face(&body, f, params(below, 17)).unwrap() {
        Recognition::NotRecognised(n) => {
            assert_eq!(n.best_deviation_m(), Some(d));
            assert!(n.near_tolerance());
        }
        other => panic!("{other:?}"),
    }
}

// ---------------------------------------------------------------- AC-4

#[test]
fn ac4_analytic_block_returns_direct_results() {
    let body = body_of(&load("analytic_block.json"));
    let faces = face_list(&body);
    assert_eq!(faces.len(), body.faces().len());
    let pc = fid_geo_cad::derive_pcurves(&body, 1e-8).unwrap();
    for f in faces {
        let want = Recognition::Direct(map_face(&body, f).unwrap());
        assert_eq!(recognise_face(&body, f, RecogParams::default()).unwrap(), want, "face {}", f.index());
        assert_eq!(recognise_face_with(&body, &pc, f, RecogParams::default()).unwrap(), want);
    }
    assert_eq!(edge_list(&body).len(), body.edges().len());
    for e in edge_list(&body) {
        let want = Recognition::Direct(map_edge(&body, e).unwrap());
        assert_eq!(recognise_edge(&body, e, RecogParams::default()).unwrap(), want);
    }
}

fn face_list(body: &Body) -> Vec<FaceIx> {
    body.ids().values().filter_map(|e| if let EntityIx::Face(f) = e { Some(*f) } else { None }).collect()
}

fn edge_list(body: &Body) -> Vec<EdgeIx> {
    body.ids().values().filter_map(|e| if let EntityIx::Edge(x) = e { Some(*x) } else { None }).collect()
}

// ---------------------------------------------------------------- AC-5 and REQ-006

#[test]
fn ac5_grid_two_is_bad_parameter() {
    let script = load("nurbs_primitives.json");
    let body = body_of(&script);
    let f = face_ix(&body, "f_cylinder");
    let e = edge_ix(&body, "e_circle");
    let bad_grid = |g: u32| RecogError::BadParameter { name: "grid", value: f64::from(g) };
    assert_eq!(recognise_face(&body, f, params(1e-7, 2)), Err(bad_grid(2)));
    assert_eq!(recognise_edge(&body, e, params(1e-7, 2)), Err(bad_grid(2)));
    // Exact range boundaries: 3 and 129 run, 130 (and 0) is refused.
    assert!(recognise_face(&body, f, params(1e-7, 3)).is_ok());
    assert!(recognise_face(&body, f, params(1e-7, 129)).is_ok());
    assert_eq!(recognise_face(&body, f, params(1e-7, 130)), Err(bad_grid(130)));
    assert_eq!(recognise_face(&body, f, params(1e-7, 0)), Err(bad_grid(0)));
}

#[test]
fn req006_tolerance_must_be_finite_and_positive_and_is_checked_first() {
    let script = load("nurbs_primitives.json");
    let body = body_of(&script);
    let f = face_ix(&body, "f_cylinder");
    let host = face_ix(&body, "f_host");
    let e = edge_ix(&body, "e_line");
    for tol in [0.0, -0.0, -1e-7, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for r in [
            recognise_face(&body, f, params(tol, 17)),
            recognise_face(&body, host, params(tol, 17)),
            recognise_edge(&body, e, params(tol, 17)),
            recognise_face(&body, f, params(tol, 2)),
        ] {
            match r {
                Err(RecogError::BadParameter { name: "tol_m", value }) => {
                    assert!(value.to_bits() == tol.to_bits(), "{value} vs {tol}")
                }
                other => panic!("tol {tol}: {other:?}"),
            }
        }
    }
    // Analytic geometry is checked too: grid 2 on the analytic host face.
    assert_eq!(
        recognise_face(&body, host, params(1e-7, 2)),
        Err(RecogError::BadParameter { name: "grid", value: 2.0 })
    );
    // The smallest positive tolerance is a valid parameter, refused only by the resolution floor.
    assert!(matches!(
        recognise_face(&body, f, params(f64::from_bits(1), 17)),
        Err(RecogError::ToleranceBelowResolution { .. })
    ));
}

#[test]
fn tolerance_below_resolution_is_refused_at_the_exact_floor() {
    let script = load("nurbs_primitives.json");
    let body = body_of(&script);
    let f = face_ix(&body, "f_torus");
    let s = body.face(f).unwrap().surface().as_nurbs().unwrap();
    let floor = resolution_floor_m(s).unwrap();
    assert!(floor > 1e-15 && floor < 1e-12, "floor {floor:e}");
    // At the floor the call runs (and the torus is within it); one ulp below it is refused.
    let at = recognised(recognise_face(&body, f, params(floor, 17)).unwrap());
    assert_eq!(at.floor_m(), floor);
    let below = f64::from_bits(floor.to_bits() - 1);
    assert_eq!(
        recognise_face(&body, f, params(below, 17)),
        Err(RecogError::ToleranceBelowResolution { tol_m: below, floor_m: floor })
    );
    let e = edge_ix(&body, "e_circle");
    let c = body.edge(e).unwrap().curve().unwrap().as_nurbs().unwrap();
    let cf = fid_geo_cad::curve_resolution_floor_m(c).unwrap();
    assert_eq!(
        recognise_edge(&body, e, params(f64::from_bits(cf.to_bits() - 1), 17)),
        Err(RecogError::ToleranceBelowResolution { tol_m: f64::from_bits(cf.to_bits() - 1), floor_m: cf })
    );
}

// ---------------------------------------------------------------- AC-6

/// Bit-exact serialisation of every AC-1 result: element kind, parameters, deviation, material,
/// variant, sample counts and every candidate outcome.
fn ac1_bytes() -> Vec<u8> {
    let script = load("nurbs_primitives.json");
    let body = body_of(&script);
    let mut out = Vec::new();
    let mut put = |x: f64| out.extend_from_slice(&x.to_bits().to_be_bytes());
    let mut all = Vec::new();
    for label in FACES {
        all.push(recognised(recognise_face(&body, face_ix(&body, label), RecogParams::default()).unwrap()));
    }
    for label in EDGES {
        all.push(recognised(recognise_edge(&body, edge_ix(&body, label), RecogParams::default()).unwrap()));
    }
    let mut tags = Vec::new();
    for r in &all {
        let el = r.element();
        tags.push(el.kind() as u8);
        tags.push(r.variant());
        tags.push(match el.material() {
            None => 0,
            Some(Material::Outside) => 1,
            Some(Material::Inside) => 2,
        });
        let fr = |f: &Frame, put: &mut dyn FnMut(f64)| {
            for v in [f.origin, f.axis, f.ref_dir] {
                for x in v {
                    put(x);
                }
            }
        };
        match *el.params() {
            NominalParams::Plane { frame } | NominalParams::Line { frame } => fr(&frame, &mut put),
            NominalParams::Sphere { frame, radius }
            | NominalParams::Cylinder { frame, radius }
            | NominalParams::Circle { frame, radius } => {
                fr(&frame, &mut put);
                put(radius);
            }
            NominalParams::Cone { frame, radius, half_angle } => {
                fr(&frame, &mut put);
                put(radius);
                put(half_angle);
            }
            NominalParams::Torus { frame, major_radius, minor_radius } => {
                fr(&frame, &mut put);
                put(major_radius);
                put(minor_radius);
            }
            NominalParams::Point { point } => point.into_iter().for_each(&mut put),
        }
        put(el.max_deviation_m());
        put(r.floor_m());
        put(r.samples().checked() as f64);
        for o in r.outcomes() {
            tags.push(o.kind as u8);
            tags.push(o.variant);
            match o.result {
                CandidateResult::Built { max_deviation_m, worst_sample, floor_m } => {
                    tags.push(1);
                    put(max_deviation_m);
                    put(worst_sample as f64);
                    put(floor_m);
                }
                CandidateResult::BelowResolution { floor_m } => {
                    tags.push(4);
                    put(floor_m);
                }
                CandidateResult::NotBuilt(why) => {
                    tags.push(2);
                    tags.extend_from_slice(why.code().as_bytes());
                }
                CandidateResult::Unverifiable { sample, .. } => {
                    tags.push(3);
                    put(sample as f64);
                }
            }
        }
    }
    out.extend_from_slice(&tags);
    out
}

/// AC-6: the AC-1 results are bit-identical on every CI platform (Linux, macOS ARM64, Windows):
/// their SHA-256 is pinned here (recorded on x86-64; KNP-1 makes every operation deterministic).
#[test]
fn ac6_results_are_bit_identical_across_platforms() {
    let a = ac1_bytes();
    assert_eq!(a, ac1_bytes(), "repeat run differs");
    let digest = common::hex(&fid_kci::kci::sha256(&a));
    assert_eq!(digest, AC6_DIGEST);
}

const AC6_DIGEST: &str = "a0da4a144531a14c016b65ffb8eb92673a445cd62713a74173927892a10b9039";

// ---------------------------------------------------------------- errors and edge cases

#[test]
fn analytic_edge_kinds_and_curveless_edges_return_direct() {
    // An ellipse edge: DIRECT's UnsupportedKind; an edge without a curve: DIRECT's error.
    let mut bb = BodyBuilder::new([3; 16]);
    let fr = Frame { origin: [0.0; 3], axis: [0.0, 0.0, 1.0], ref_dir: [1.0, 0.0, 0.0] };
    let v0 = bb.add_vertex([0.02, 0.0, 0.0], None);
    let ell = CurveDef::analytic(CurveParams::Ellipse { frame: fr, semi_axis_1: 0.02, semi_axis_2: 0.01 }).unwrap();
    let e0 = bb.add_edge(Some(ell), v0, v0, [0.0, core::f64::consts::TAU], Some("ell"));
    let v1 = bb.add_vertex([0.0, 0.0, 0.0], None);
    let v2 = bb.add_vertex([0.001, 0.0, 0.0], None);
    let e1 = bb.add_edge(None, v1, v2, [0.0, 0.001], Some("bare"));
    let c0 = bb.add_coedge(e0, Sense::Same, None, None);
    let c1 = bb.add_coedge(e1, Sense::Same, None, None);
    let c2 = bb.add_coedge(e1, Sense::Reversed, None, None);
    let l0 = bb.add_loop(vec![c0], true, None);
    let l1 = bb.add_loop(vec![c1, c2], false, None);
    let f =
        bb.add_face(SurfaceDef::analytic(SurfaceParams::Plane { frame: fr }).unwrap(), Sense::Same, vec![l0, l1], None);
    bb.add_shell(vec![f], false);
    let body = bb.build().unwrap();
    assert_eq!(
        recognise_edge(&body, edge_ix(&body, "ell"), RecogParams::default()),
        Ok(Recognition::Direct(DirectResult::UnsupportedKind { kind: UnsupportedKind::Ellipse }))
    );
    let bare = edge_ix(&body, "bare");
    assert_eq!(
        recognise_edge(&body, bare, RecogParams::default()),
        Err(RecogError::Direct(DirectError::EdgeWithoutCurve { edge: bare }))
    );
}

#[test]
fn unknown_entities_are_refused() {
    let big = body_of(&load("nurbs_primitives.json"));
    let small = body_of(&load("freeform.json"));
    let f = face_ix(&big, "f_host");
    assert_eq!(
        recognise_face(&small, f, RecogParams::default()),
        Err(RecogError::UnknownEntity { kind: EntityKind::Face, index: f.index() })
    );
    let e = edge_ix(&big, "e_circle");
    assert_eq!(
        recognise_edge(&small, e, RecogParams::default()),
        Err(RecogError::UnknownEntity { kind: EntityKind::Edge, index: e.index() })
    );
}

// ---------------------------------------------------------------- trimmed NURBS faces

/// A plate bent along `u = 1/2`: planar on `u <= 1/2` (z = 0), rising to z = 1 cm at `u = 1`.
fn bent_plate() -> NurbsSurface {
    NurbsSurface::new(NurbsSurfaceParts {
        degree_u: 1,
        degree_v: 1,
        knots_u: vec![0.0, 0.0, 0.5, 1.0, 1.0],
        knots_v: vec![0.0, 0.0, 1.0, 1.0],
        n_u: 3,
        n_v: 2,
        ctrl: vec![
            [0.0, 0.0, 0.0],
            [0.0, 0.04, 0.0],
            [0.02, 0.0, 0.0],
            [0.02, 0.04, 0.0],
            [0.04, 0.0, 0.01],
            [0.04, 0.04, 0.01],
        ],
        weights: None,
        periodic_u: false,
        periodic_v: false,
    })
    .unwrap()
}

/// The bent plate as one face, trimmed to the uv box `[a, b] x [c, d]` by line edges (with
/// line pcurves), or without loops.
fn plate_body(trim: Option<[f64; 4]>, curves: bool) -> (Body, FaceIx) {
    let mut bb = BodyBuilder::new([5; 16]);
    let mut loops = Vec::new();
    if let Some([a, b, c, d]) = trim {
        // On u <= 1/2 the surface is (0.04 u, 0.04 v, 0).
        let uv = [[a, c], [b, c], [b, d], [a, d]];
        let p = |q: [f64; 2]| [0.04 * q[0], 0.04 * q[1], 0.0];
        let vs: Vec<usize> = uv.iter().map(|q| bb.add_vertex(p(*q), None)).collect();
        let mut cs = Vec::new();
        for k in 0..4 {
            let (s, t) = (uv[k], uv[(k + 1) % 4]);
            let (ps, pt) = (p(s), p(t));
            let len = norm(sub(pt, ps));
            let dir = [(pt[0] - ps[0]) / len, (pt[1] - ps[1]) / len, 0.0];
            let curve = if curves {
                let perp = [0.0, 0.0, 1.0];
                Some(
                    CurveDef::analytic(CurveParams::Line { frame: Frame { origin: ps, axis: perp, ref_dir: dir } })
                        .unwrap(),
                )
            } else {
                None
            };
            let e = bb.add_edge(curve, vs[k], vs[(k + 1) % 4], [0.0, len], None);
            let pc = Curve2::line(s, [(t[0] - s[0]) / len, (t[1] - s[1]) / len]).unwrap();
            cs.push(bb.add_coedge(e, Sense::Same, Some(pc), None));
        }
        loops.push(bb.add_loop(cs, true, None));
    }
    let f = bb.add_face(SurfaceDef::nurbs(bent_plate()).unwrap(), Sense::Same, loops, Some("plate"));
    bb.add_shell(vec![f], false);
    let body = bb.build().unwrap();
    let fx = face_ix(&body, "plate");
    (body, fx)
}

#[test]
fn trim_keeps_only_samples_inside_the_face() {
    // Untrimmed: the bend makes it no primitive.
    let (body, f) = plate_body(None, true);
    assert!(matches!(recognise_face(&body, f, RecogParams::default()), Ok(Recognition::NotRecognised(_))));
    // Trimmed to the planar half (u in [1/16, 7/16]): a plane, from the kept grid points and the
    // 33 points of each of the 4 boundary edges.
    let (body, f) = plate_body(Some([0.0625, 0.4375, 0.0625, 0.9375]), true);
    let r = recognised(recognise_face(&body, f, RecogParams::default()).unwrap());
    assert_eq!(r.element().kind(), NominalKind::Plane);
    assert!(r.element().max_deviation_m() < 1e-15);
    let s = r.samples();
    // Grid u = i/16: i = 1..=7 inside or on the boundary; v = j/16: j = 1..=15.
    assert_eq!((s.grid_points, s.grid_kept, s.edges, s.edge_points), (289, 7 * 15, 4, 132));
    // The same with the pcurves given.
    let pc = fid_geo_cad::derive_pcurves(&body, 1e-8).unwrap();
    assert_eq!(recognise_face_with(&body, &pc, f, RecogParams::default()).unwrap(), Recognition::Element(r));
}

#[test]
fn trimmed_face_errors() {
    // A boundary edge without a curve cannot be sampled.
    let (body, f) = plate_body(Some([0.0625, 0.4375, 0.0625, 0.9375]), false);
    assert!(matches!(recognise_face(&body, f, RecogParams::default()), Err(RecogError::EdgeWithoutCurve { .. })));
    // A trim loop between the grid points of a 3 x 3 grid (u, v in {0, 1/2, 1}) keeps none.
    let (body, f) = plate_body(Some([0.125, 0.25, 0.125, 0.25]), true);
    assert_eq!(recognise_face(&body, f, params(1e-7, 3)), Err(RecogError::NoSamples));
    // Pcurves of another body are refused by the trim.
    let (other, _) = plate_body(None, true);
    let pc = fid_geo_cad::derive_pcurves(&other, 1e-8).unwrap();
    let (body, f) = plate_body(Some([0.0625, 0.4375, 0.0625, 0.9375]), true);
    assert!(matches!(recognise_face_with(&body, &pc, f, RecogParams::default()), Err(RecogError::Trim(_))));
    assert!(MAX_BOUNDARY_EDGES >= 4);
}

// ---------------------------------------------------------------- near-singular configurations

/// Axis-aligned surface of revolution about +Z through the origin: the 9-point circle in `u`,
/// the meridian `(rho, z)` points with weights in `v`.
fn revolve(meridian: &[(f64, f64)], mw: &[f64], knots_v: Vec<f64>, degree_v: usize) -> NurbsSurface {
    let sq = [
        (1.0, 0.0),
        (1.0, 1.0),
        (0.0, 1.0),
        (-1.0, 1.0),
        (-1.0, 0.0),
        (-1.0, -1.0),
        (0.0, -1.0),
        (1.0, -1.0),
        (1.0, 0.0),
    ];
    let sw = [1.0, W, 1.0, W, 1.0, W, 1.0, W, 1.0];
    let mut ctrl = Vec::new();
    let mut w = Vec::new();
    for (i, (cx, cy)) in sq.iter().enumerate() {
        for (j, (rho, z)) in meridian.iter().enumerate() {
            ctrl.push([rho * cx, rho * cy, *z]);
            w.push(sw[i] * mw[j]);
        }
    }
    NurbsSurface::new(NurbsSurfaceParts {
        degree_u: 2,
        degree_v,
        knots_u: vec![0.0, 0.0, 0.0, 0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 1.0, 1.0, 1.0],
        knots_v,
        n_u: 9,
        n_v: meridian.len(),
        ctrl,
        weights: Some(w),
        periodic_u: false,
        periodic_v: false,
    })
    .unwrap()
}

fn single_face(s: NurbsSurface) -> (Body, FaceIx) {
    let mut bb = BodyBuilder::new([6; 16]);
    let f = bb.add_face(SurfaceDef::nurbs(s).unwrap(), Sense::Same, vec![], Some("f"));
    bb.add_shell(vec![f], false);
    let body = bb.build().unwrap();
    let fx = face_ix(&body, "f");
    (body, fx)
}

#[test]
fn fat_torus_centre_sample_on_the_inner_equator() {
    // R = 1.25 r: at the domain centre (v = 1/2, the inner equator) the parallel curvature
    // 1/(R - r) exceeds the tube curvature 1/r, so the tube is the k2 variant there.
    let (big, small) = (0.01, 0.008);
    let sq = [
        (1.0, 0.0),
        (1.0, 1.0),
        (0.0, 1.0),
        (-1.0, 1.0),
        (-1.0, 0.0),
        (-1.0, -1.0),
        (0.0, -1.0),
        (1.0, -1.0),
        (1.0, 0.0),
    ];
    let mer: Vec<(f64, f64)> = sq.iter().map(|(a, b)| (big + small * a, small * b)).collect();
    let mw = [1.0, W, 1.0, W, 1.0, W, 1.0, W, 1.0];
    let s = revolve(&mer, &mw, vec![0.0, 0.0, 0.0, 0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 1.0, 1.0, 1.0], 2);
    let (body, f) = single_face(s);
    let r = recognised(recognise_face(&body, f, RecogParams::default()).unwrap());
    match *r.element().params() {
        NominalParams::Torus { frame, major_radius, minor_radius } => {
            close("centre", norm(frame.origin), 0.0, LEN);
            close("axis", line_angle(frame.axis, [0.0, 0.0, 1.0]), 0.0, ANG);
            close("major", major_radius, big, LEN);
            close("minor", minor_radius, small, LEN);
        }
        ref other => panic!("{other:?}"),
    }
    assert!(r.element().max_deviation_m() < 1e-12);
}

#[test]
fn slender_cone_is_not_a_cylinder() {
    // tan(a) = 1/64: over 16 mm the radius grows by 0.25 mm, far beyond the tolerance, so the
    // cylinder fails and the cone is recognised; the apex is 64 r0 = 0.64 m away.
    let (r0, h, t) = (0.01, 0.016, 1.0 / 64.0);
    let sq = [
        (1.0, 0.0),
        (1.0, 1.0),
        (0.0, 1.0),
        (-1.0, 1.0),
        (-1.0, 0.0),
        (-1.0, -1.0),
        (0.0, -1.0),
        (1.0, -1.0),
        (1.0, 0.0),
    ];
    let sw = [1.0, W, 1.0, W, 1.0, W, 1.0, W, 1.0];
    let mut ctrl = Vec::new();
    let mut w = Vec::new();
    for (i, (cx, cy)) in sq.iter().enumerate() {
        for (rho, z) in [(r0, 0.0), (r0 + h * t, h)] {
            ctrl.push([rho * cx, rho * cy, z]);
            w.push(sw[i]);
        }
    }
    let s = NurbsSurface::new(NurbsSurfaceParts {
        degree_u: 2,
        degree_v: 1,
        knots_u: vec![0.0, 0.0, 0.0, 0.25, 0.25, 0.5, 0.5, 0.75, 0.75, 1.0, 1.0, 1.0],
        knots_v: vec![0.0, 0.0, 1.0, 1.0],
        n_u: 9,
        n_v: 2,
        ctrl,
        weights: Some(w),
        periodic_u: false,
        periodic_v: false,
    })
    .unwrap();
    let (body, f) = single_face(s);
    let r = recognised(recognise_face(&body, f, RecogParams::default()).unwrap());
    for o in r.outcomes() {
        if o.kind == NominalKind::Cylinder {
            if let CandidateResult::Built { max_deviation_m, .. } = o.result {
                assert!(max_deviation_m > 1e-5, "{o:?}");
            }
        }
    }
    match *r.element().params() {
        NominalParams::Cone { frame, radius, half_angle } => {
            close("axis", dir_angle(frame.axis, [0.0, 0.0, 1.0]), 0.0, ANG);
            close("half-angle", half_angle.tan(), t, 1e-12);
            close("axis offset", to_line([0.0; 3], frame.origin, frame.axis), 0.0, LEN);
            close("radius", radius, r0 + frame.origin[2] * t, LEN);
        }
        ref other => panic!("{other:?}"),
    }
}

// ---------------------------------------------------------------- candidate outcomes

fn outcome(r: &Recognised, kind: NominalKind, variant: u8) -> CandidateResult {
    r.outcomes().iter().find(|o| o.kind == kind && o.variant == variant).unwrap().result
}

/// The reasons the AC-1 faces give for the candidates they do not build or verify, pinned per
/// kind and variant (`k1 >= k2`: on the outward cylinder `k1 = 0`, `k2 = -1/r`).
#[test]
fn candidate_reasons_are_reported() {
    let script = load("nurbs_primitives.json");
    let body = body_of(&script);
    let run = |label| recognised(recognise_face(&body, face_ix(&body, label), RecogParams::default()).unwrap());
    let nb = CandidateResult::NotBuilt;
    // The plane: rounding-noise curvatures place huge spheres and cylinders whose own
    // resolution exceeds the tolerance; the normals do not spread.
    let r = run("f_plane");
    assert!(
        matches!(outcome(&r, NominalKind::Sphere, 0), CandidateResult::BelowResolution { floor_m } if floor_m > 1e-7)
    );
    assert!(matches!(outcome(&r, NominalKind::Cylinder, 0), CandidateResult::BelowResolution { .. }));
    assert!(matches!(outcome(&r, NominalKind::Cylinder, 1), CandidateResult::BelowResolution { .. }));
    for (k, v) in [(NominalKind::Cone, 0), (NominalKind::Cone, 1), (NominalKind::Torus, 0), (NominalKind::Torus, 1)] {
        assert_eq!(outcome(&r, k, v), nb(NotBuilt::Degenerate), "{k:?} {v}");
    }
    // The cylinder: k1 = 0 places nothing; the k2 cone has its axis point level with the centre
    // sample (half-angle 0) and the k2 tube centres lie on one line.
    let r = run("f_cylinder");
    assert_eq!(r.variant(), 1);
    for k in [NominalKind::Cylinder, NominalKind::Cone, NominalKind::Torus] {
        assert_eq!(outcome(&r, k, 0), nb(NotBuilt::ZeroCurvature), "{k:?}");
    }
    assert_eq!(outcome(&r, NominalKind::Cone, 1), nb(NotBuilt::Degenerate));
    assert_eq!(outcome(&r, NominalKind::Torus, 1), nb(NotBuilt::Degenerate));
    // The cone: a k2 torus would need minor >= major, which GEO.NURBS.ANALYTIC refuses.
    let r = run("f_cone");
    assert!(matches!(
        outcome(&r, NominalKind::Torus, 1),
        CandidateResult::NotBuilt(NotBuilt::Analytic(fid_geo_nurbs::AnalyticError::BadRadius {
            name: "minor_radius",
            ..
        }))
    ));
    // Every built outcome's floor is at least the geometry floor.
    let s = body.face(face_ix(&body, "f_cone")).unwrap().surface().as_nurbs().unwrap();
    let floor = resolution_floor_m(s).unwrap();
    for o in r.outcomes() {
        if let CandidateResult::Built { floor_m, .. } = o.result {
            assert!(floor_m >= floor);
        }
    }
}

/// Every control point at one place: no grid point has a normal, so nothing is built and the
/// result names no best candidate.
#[test]
fn collapsed_surface_builds_no_candidate() {
    let s = NurbsSurface::new(NurbsSurfaceParts {
        degree_u: 1,
        degree_v: 1,
        knots_u: vec![0.0, 0.0, 1.0, 1.0],
        knots_v: vec![0.0, 0.0, 1.0, 1.0],
        n_u: 2,
        n_v: 2,
        ctrl: vec![[0.01, 0.02, 0.03]; 4],
        weights: None,
        periodic_u: false,
        periodic_v: false,
    })
    .unwrap();
    let (body, f) = single_face(s);
    match recognise_face(&body, f, RecogParams::default()).unwrap() {
        Recognition::NotRecognised(n) => {
            assert_eq!(n.best_kind(), None);
            assert_eq!(n.best_deviation_m(), None);
            assert_eq!(n.outcomes().len(), 8);
            assert!(n.outcomes().iter().all(|o| o.result == CandidateResult::NotBuilt(NotBuilt::NoRegularSample)));
            assert!(!n.near_tolerance());
        }
        other => panic!("{other:?}"),
    }
}

// ---------------------------------------------------------------- edges: errors and degeneracy

fn nurbs_edge_body(ctrl: Vec<[f64; 3]>, range: [f64; 2]) -> (Body, EdgeIx) {
    let c = fid_geo_nurbs::NurbsCurve::new(fid_geo_nurbs::NurbsCurveParts {
        degree: 1,
        knots: vec![0.0, 0.0, 1.0, 1.0],
        ctrl,
        weights: None,
        periodic: false,
    })
    .unwrap();
    let mut bb = BodyBuilder::new([8; 16]);
    let v0 = bb.add_vertex([0.0; 3], None);
    let v1 = bb.add_vertex([0.0; 3], None);
    let e = bb.add_edge(Some(CurveDef::nurbs(c).unwrap()), v0, v1, range, Some("e"));
    let c0 = bb.add_coedge(e, Sense::Same, None, None);
    let c1 = bb.add_coedge(e, Sense::Reversed, None, None);
    let l = bb.add_loop(vec![c0, c1], true, None);
    let fr = Frame { origin: [0.0; 3], axis: [0.0, 0.0, 1.0], ref_dir: [1.0, 0.0, 0.0] };
    let f = bb.add_face(SurfaceDef::analytic(SurfaceParams::Plane { frame: fr }).unwrap(), Sense::Same, vec![l], None);
    bb.add_shell(vec![f], false);
    let body = bb.build().unwrap();
    let ex = edge_ix(&body, "e");
    (body, ex)
}

#[test]
fn edge_errors_and_degenerate_edges() {
    // A collapsed edge curve: no sample has C' != 0, so nothing is built.
    let (body, e) = nurbs_edge_body(vec![[0.01, 0.0, 0.0]; 2], [0.0, 1.0]);
    match recognise_edge(&body, e, RecogParams::default()).unwrap() {
        Recognition::NotRecognised(n) => {
            assert_eq!(n.entity(), &id("e"));
            assert_eq!(n.best_kind(), None);
            for o in n.outcomes() {
                assert_eq!(o.result, CandidateResult::NotBuilt(NotBuilt::NoRegularSample));
            }
        }
        other => panic!("{other:?}"),
    }
    // A straight edge: the circle has no curvature to place it, the line is recognised.
    let (body, e) = nurbs_edge_body(vec![[0.0, 0.0, 0.0], [0.01, 0.02, 0.0]], [0.0, 1.0]);
    let r = recognised(recognise_edge(&body, e, RecogParams::default()).unwrap());
    assert_eq!(r.element().kind(), NominalKind::Line);
    assert_eq!(outcome(&r, NominalKind::Circle, 0), CandidateResult::NotBuilt(NotBuilt::ZeroCurvature));
    // An edge range beyond the curve's domain [0, 1]: sample k = 17 (t = 17/16) is outside.
    let (body, e) = nurbs_edge_body(vec![[0.0, 0.0, 0.0], [0.01, 0.02, 0.0]], [0.0, 2.0]);
    match recognise_edge(&body, e, RecogParams::default()) {
        Err(RecogError::CurveEval { edge, t, error }) => {
            assert_eq!((edge, t), (e, 1.0625));
            assert_eq!(error.code(), "OutsideDomain");
        }
        other => panic!("{other:?}"),
    }
    // A range whose width overflows.
    let (body, e) = nurbs_edge_body(vec![[0.0, 0.0, 0.0], [0.01, 0.02, 0.0]], [-1e308, 1e308]);
    assert_eq!(recognise_edge(&body, e, RecogParams::default()), Err(RecogError::NonFinite));
}

#[test]
fn overflowing_evaluation_is_an_error() {
    // Coordinates near f64::MAX: the floor admits tol = 1e300, then evaluation overflows.
    let big = 1.5e308;
    let s = NurbsSurface::new(NurbsSurfaceParts {
        degree_u: 1,
        degree_v: 1,
        knots_u: vec![0.0, 0.0, 1.0, 1.0],
        knots_v: vec![0.0, 0.0, 1.0, 1.0],
        n_u: 2,
        n_v: 2,
        ctrl: vec![[-big, -big, 0.0], [-big, big, 0.0], [big, -big, 0.0], [big, big, 0.0]],
        weights: None,
        periodic_u: false,
        periodic_v: false,
    })
    .unwrap();
    let (body, f) = single_face(s);
    match recognise_face(&body, f, params(1e300, 17)) {
        Err(RecogError::SurfaceEval { error, .. }) => assert_eq!(error.code(), "NonFinite"),
        other => panic!("{other:?}"),
    }
}

// ---------------------------------------------------------------- work bound

/// The planar half of the bent plate trimmed by a polygon of `k` line edges around the uv
/// centre (0.25, 0.5).
fn polygon_body(k: usize) -> (Body, FaceIx) {
    let mut bb = BodyBuilder::new([4; 16]);
    let p = |q: [f64; 2]| [0.04 * q[0], 0.04 * q[1], 0.0];
    let uv: Vec<[f64; 2]> = (0..k)
        .map(|i| {
            let a = core::f64::consts::TAU * (i as f64) / (k as f64);
            [0.25 + 0.2 * a.cos(), 0.5 + 0.4 * a.sin()]
        })
        .collect();
    let vs: Vec<usize> = uv.iter().map(|q| bb.add_vertex(p(*q), None)).collect();
    let mut cs = Vec::new();
    for i in 0..k {
        let (s, t) = (uv[i], uv[(i + 1) % k]);
        let (ps, pt) = (p(s), p(t));
        let len = norm(sub(pt, ps));
        let dir = [(pt[0] - ps[0]) / len, (pt[1] - ps[1]) / len, 0.0];
        let line = CurveParams::Line { frame: Frame { origin: ps, axis: [0.0, 0.0, 1.0], ref_dir: dir } };
        let e = bb.add_edge(Some(CurveDef::analytic(line).unwrap()), vs[i], vs[(i + 1) % k], [0.0, len], None);
        let pc = Curve2::line(s, [(t[0] - s[0]) / len, (t[1] - s[1]) / len]).unwrap();
        cs.push(bb.add_coedge(e, Sense::Same, Some(pc), None));
    }
    let l = bb.add_loop(cs, true, None);
    let f = bb.add_face(SurfaceDef::nurbs(bent_plate()).unwrap(), Sense::Same, vec![l], Some("plate"));
    bb.add_shell(vec![f], false);
    let body = bb.build().unwrap();
    let fx = face_ix(&body, "plate");
    (body, fx)
}

#[test]
fn boundary_edge_cap_is_checked_before_any_work() {
    let (body, f) = polygon_body(MAX_BOUNDARY_EDGES + 1);
    assert_eq!(
        recognise_face(&body, f, RecogParams::default()),
        Err(RecogError::TooManyBoundaryEdges { edges: MAX_BOUNDARY_EDGES + 1, max: MAX_BOUNDARY_EDGES })
    );
    // A small polygon runs: 33 points per edge.
    let (body, f) = polygon_body(8);
    let r = recognised(recognise_face(&body, f, RecogParams::default()).unwrap());
    assert_eq!(r.element().kind(), NominalKind::Plane);
    assert_eq!((r.samples().edges, r.samples().edge_points), (8, 8 * 33));
}
