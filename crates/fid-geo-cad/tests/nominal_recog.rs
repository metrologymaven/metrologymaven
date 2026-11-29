//! GEO.CAD.NOMINAL.RECOG acceptance tests. Fixtures and expected values:
//! `fixtures/geo/cad/nominal/{nurbs_primitives,freeform,recog_expected}.json`, written by
//! `tools/fixtures/nurbs_primitives.py` (independent stdlib Python; the expected parameters are
//! the generating analytic values, never Rust output).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::J;
use fid_geo_cad::{
    map_edge, map_face, recognise_edge, recognise_face, Body, EdgeIx, EntityIx, EntityKind, FaceIx, Label, Material,
    Method, NominalElement, NominalKind, NominalParams, RecogError, RecogParams, Recogniser, Recognition, SampleRef,
    Sense, Skip, TieNote, TopologyId, Trial, TrimError, TubeChoice,
};

const TOL: f64 = 1e-12;

fn load(name: &str) -> J {
    common::load(&format!("../nominal/{name}"))
}

fn expected() -> J {
    load("recog_expected.json")
}

fn body_script(name: &str) -> J {
    load("nurbs_primitives.json").get("bodies").get(name).clone()
}

fn body(name: &str) -> Body {
    common::builder(&body_script(name)).build().unwrap()
}

fn freeform() -> Body {
    common::builder(&load("freeform.json")).build().unwrap()
}

fn id(label: &str) -> TopologyId {
    TopologyId::Imported(Label::new(label).unwrap())
}

fn face_ix(b: &Body, label: &str) -> FaceIx {
    match b.lookup(&id(label)) {
        Some(EntityIx::Face(ix)) => ix,
        other => panic!("{label}: {other:?}"),
    }
}

fn edge_ix(b: &Body, label: &str) -> EdgeIx {
    match b.lookup(&id(label)) {
        Some(EntityIx::Edge(ix)) => ix,
        other => panic!("{label}: {other:?}"),
    }
}

fn params(tol_m: f64, grid: u32) -> RecogParams {
    RecogParams { tol_m, grid }
}

fn recognised(r: Recognition) -> (NominalElement, fid_geo_cad::RecogReport) {
    match r {
        Recognition::Recognised { element, report } => (element, report),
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

fn len(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

fn unit(a: [f64; 3]) -> [f64; 3] {
    let l = len(a);
    [a[0] / l, a[1] / l, a[2] / l]
}

/// Angle between two lines (directions up to sign).
fn line_angle(a: [f64; 3], b: [f64; 3]) -> f64 {
    let (a, b) = (unit(a), unit(b));
    len(cross(a, b)).atan2(dot(a, b).abs())
}

/// Distance from `q` to the line through `o` along `d`.
fn dist_to_line(q: [f64; 3], o: [f64; 3], d: [f64; 3]) -> f64 {
    len(cross(sub(q, o), unit(d)))
}

fn close(a: f64, b: f64, what: &str) {
    assert!((a - b).abs() <= TOL, "{what}: {a:e} vs {b:e} (diff {:e})", (a - b).abs());
}

fn close3(a: [f64; 3], b: [f64; 3], what: &str) {
    assert!(len(sub(a, b)) <= TOL, "{what}: {a:?} vs {b:?}");
}

/// The element's geometry equals the generating analytic values (AC-1: 1e-12 m, 1e-12 rad).
/// The placement origin and reference direction of an axis-symmetric shape are free, so axis
/// lines, centres, apexes and sizes are compared, not frames.
fn check_params(e: &NominalElement, g: &J) {
    let o = g.get("origin").v3();
    let z = g.get("axis").v3();
    match (*e.params(), g.get("kind").str()) {
        (NominalParams::Plane { frame }, "plane") => {
            assert!(line_angle(frame.axis, z) <= TOL, "plane normal");
            close(dot(sub(frame.origin, o), unit(z)), 0.0, "plane offset");
        }
        (NominalParams::Cylinder { frame, radius }, "cylinder") => {
            assert!(line_angle(frame.axis, z) <= TOL, "cylinder axis");
            close(dist_to_line(o, frame.origin, frame.axis), 0.0, "cylinder axis position");
            close(radius, g.get("radius").f(), "cylinder radius");
        }
        (NominalParams::Cone { frame, radius, half_angle }, "cone") => {
            let expected_half = fid_num::f::atan(g.get("tan_half_angle").f()).unwrap();
            close(half_angle, expected_half, "cone half-angle");
            let a = unit(frame.axis);
            // Apex: origin - (r0 / tan a) axis.
            let k = radius / fid_num::f::tan(half_angle).unwrap();
            let apex = [frame.origin[0] - k * a[0], frame.origin[1] - k * a[1], frame.origin[2] - k * a[2]];
            close3(apex, o, "cone apex");
            // The opening direction matters for a cone: same sign as the generating axis.
            assert!(dot(a, z) > 0.0, "cone axis direction");
            assert!(line_angle(a, z) <= TOL, "cone axis");
        }
        (NominalParams::Sphere { frame, radius }, "sphere") => {
            close3(frame.origin, o, "sphere centre");
            close(radius, g.get("radius").f(), "sphere radius");
        }
        (NominalParams::Torus { frame, major_radius, minor_radius }, "torus") => {
            close3(frame.origin, o, "torus centre");
            assert!(line_angle(frame.axis, z) <= TOL, "torus axis");
            close(major_radius, g.get("major_radius").f(), "torus major radius");
            close(minor_radius, g.get("minor_radius").f(), "torus minor radius");
        }
        (NominalParams::Line { frame }, "line") => {
            assert!(line_angle(frame.ref_dir, z) <= TOL, "line direction");
            close(dist_to_line(o, frame.origin, frame.ref_dir), 0.0, "line position");
        }
        (NominalParams::Circle { frame, radius }, "circle") => {
            close3(frame.origin, o, "circle centre");
            assert!(line_angle(frame.axis, z) <= TOL, "circle normal");
            close(radius, g.get("radius").f(), "circle radius");
        }
        (p, k) => panic!("kind mismatch: {p:?} vs {k}"),
    }
}

fn kind_of(s: &str) -> NominalKind {
    match s {
        "plane" => NominalKind::Plane,
        "cylinder" => NominalKind::Cylinder,
        "cone" => NominalKind::Cone,
        "sphere" => NominalKind::Sphere,
        "torus" => NominalKind::Torus,
        "line" => NominalKind::Line,
        "circle" => NominalKind::Circle,
        k => panic!("{k}"),
    }
}

/// The fixed candidate order: the torus twice, tube direction of larger then of smaller |k|.
const FACE_ORDER: [(NominalKind, Option<TubeChoice>); 6] = [
    (NominalKind::Plane, None),
    (NominalKind::Sphere, None),
    (NominalKind::Cylinder, None),
    (NominalKind::Cone, None),
    (NominalKind::Torus, Some(TubeChoice::Larger)),
    (NominalKind::Torus, Some(TubeChoice::Smaller)),
];

fn slots(r: &fid_geo_cad::RecogReport) -> Vec<(NominalKind, Option<TubeChoice>)> {
    r.candidates.iter().map(|c| (c.kind, c.tube)).collect()
}

// ---------------------------------------------------------------- AC-1

#[test]
fn ac1_every_nurbs_primitive_face_is_recognised_exactly() {
    let ex = expected();
    for (label, g) in ex.get("faces").obj() {
        let b = body(g.get("body").str());
        let f = face_ix(&b, label);
        let (e, report) = recognised(recognise_face(&b, f, RecogParams::default()).unwrap());
        assert_eq!(e.kind(), kind_of(g.get("kind").str()), "{label}");
        assert_eq!(e.method(), Method::Recognised);
        assert!(e.max_deviation_m() < 1e-12, "{label}: deviation {:e}", e.max_deviation_m());
        assert_eq!(e.sources(), &[id(label)][..]);
        assert_eq!(*e.extent(), fid_geo_cad::Extent::NotDefined);
        check_params(&e, g);
        // Material side against the generator's natural normal (sense same).
        let out = g.get("out_normal").v3();
        if g.get("kind").str() == "plane" {
            assert!(dot(e.plane_normal_out_of_material().unwrap(), out) > 0.99, "{label}");
        } else {
            let m = match g.get("material").str() {
                "outside" => Material::Outside,
                _ => Material::Inside,
            };
            assert_eq!(e.material(), Some(m), "{label}");
        }
        // The report: the stated grid, the fixed order, the first passing candidate wins and
        // everything after it is not tried.
        assert_eq!(report.grid, Some(17));
        assert_eq!(report.grid_samples + report.grid_outside, 17 * 17);
        assert_eq!(report.grid_samples, 17 * 17, "{label}: the whole square is the face");
        assert_eq!(report.edge_samples, 4 * 33);
        assert_eq!(report.centre, Some(SampleRef::Grid { i: 8, j: 8 }));
        assert_eq!(slots(&report), FACE_ORDER);
        // The torus's tube choice comes from the generator's exact curvature comparison.
        let tube = g.opt("tube").map(|t| match t.str() {
            "larger" => TubeChoice::Larger,
            _ => TubeChoice::Smaller,
        });
        let pos = FACE_ORDER.iter().position(|s| *s == (e.kind(), tube)).unwrap();
        for (ix, c) in report.candidates.iter().enumerate() {
            match (ix.cmp(&pos), c.trial) {
                (core::cmp::Ordering::Less, Trial::Verified { within_tol, .. }) => assert!(!within_tol),
                (core::cmp::Ordering::Less, Trial::Skipped(_)) => {}
                (core::cmp::Ordering::Equal, Trial::Verified { max_deviation_m, within_tol, guard_m, .. }) => {
                    assert!(within_tol);
                    assert_eq!(max_deviation_m.to_bits(), e.max_deviation_m().to_bits());
                    assert!(max_deviation_m + guard_m <= 1e-7);
                    assert!(guard_m > 0.0 && guard_m < 1e-11, "{label}: guard {guard_m:e}");
                }
                (core::cmp::Ordering::Greater, Trial::NotTried) => {}
                (o, t) => panic!("{label}: candidate {ix} ({o:?}): {t:?}"),
            }
        }
    }
}

#[test]
fn ac1_nurbs_line_and_circle_edges_are_recognised_exactly() {
    let ex = expected();
    for (label, g) in ex.get("edges").obj() {
        let b = body(g.get("body").str());
        let ei = edge_ix(&b, label);
        let (e, report) = recognised(recognise_edge(&b, ei, 1e-7).unwrap());
        assert_eq!(e.kind(), kind_of(g.get("kind").str()), "{label}");
        assert_eq!(e.method(), Method::Recognised);
        assert!(e.max_deviation_m() < 1e-12, "{label}: {:e}", e.max_deviation_m());
        assert_eq!(e.material(), None);
        check_params(&e, g);
        assert_eq!(report.grid, None);
        assert_eq!(report.edge_samples, 33);
        assert_eq!(report.centre, Some(SampleRef::Edge { edge: ei, k: 16 }));
    }
}

/// The face sense turns the material side (REQ-003 of DIRECT, applied to recognised faces).
#[test]
fn reversed_face_has_the_other_material_side() {
    let mut script = body_script("cylinder");
    if let J::Obj(m) = &mut script {
        let faces = m.get_mut("faces").unwrap();
        if let J::Arr(fs) = faces {
            if let J::Obj(f) = &mut fs[0] {
                f.insert("sense".into(), J::Str("reversed".into()));
            }
        }
    }
    let b = common::builder(&script).build().unwrap();
    let f = face_ix(&b, "f.cylinder");
    assert_eq!(b.face(f).unwrap().sense(), Sense::Reversed);
    let (e, _) = recognised(recognise_face(&b, f, RecogParams::default()).unwrap());
    assert_eq!(e.kind(), NominalKind::Cylinder);
    assert_eq!(e.material(), Some(Material::Inside));
}

// ---------------------------------------------------------------- AC-2

#[test]
fn ac2_freeform_bump_is_not_recognised() {
    let b = freeform();
    let f = face_ix(&b, "f.freeform");
    match recognise_face(&b, f, RecogParams::default()).unwrap() {
        Recognition::NotRecognised { entity, best_kind, best_deviation_m, report } => {
            assert_eq!(entity, id("f.freeform"));
            assert!(best_kind.is_some());
            let d = best_deviation_m.unwrap();
            assert!(d > 1e-4, "best deviation {d:e}");
            assert_eq!(slots(&report), FACE_ORDER);
            for c in &report.candidates {
                assert!(!matches!(c.trial, Trial::Verified { within_tol: true, .. } | Trial::NotTried), "{c:?}");
            }
            // best_deviation_m is the smallest verified deviation.
            for c in &report.candidates {
                if let Trial::Verified { max_deviation_m, .. } = c.trial {
                    assert!(max_deviation_m >= d);
                }
            }
        }
        other => panic!("{other:?}"),
    }
}

// ---------------------------------------------------------------- AC-3

#[test]
fn ac3_perturbed_cylinder_tolerance_boundary() {
    let ex = expected();
    let pert = ex.get("perturbed");
    let corner = pert.get("corner_deviation_m").f();
    let b = body("cylinder_perturbed");
    let f = face_ix(&b, "f.cylinder_perturbed");
    // Not recognised at 1e-7 m: the cylinder candidate deviates by the perturbation.
    match recognise_face(&b, f, params(1e-7, 17)).unwrap() {
        Recognition::NotRecognised { best_deviation_m, report, .. } => {
            let cyl = report.candidates.iter().find(|c| c.kind == NominalKind::Cylinder).unwrap();
            match cyl.trial {
                Trial::Verified { max_deviation_m, worst, within_tol, .. } => {
                    assert!(!within_tol);
                    assert!((max_deviation_m - corner).abs() <= 1e-12, "{max_deviation_m:e} vs {corner:e}");
                    assert_eq!(worst, SampleRef::Grid { i: 0, j: 0 });
                }
                t => panic!("{t:?}"),
            }
            assert!(best_deviation_m.unwrap() <= corner + 1e-12);
            assert!(best_deviation_m.unwrap() > 1e-7);
        }
        other => panic!("{other:?}"),
    }
    // Recognised at 1e-5 m with a deviation of about 1e-6 m (the corner's).
    let (e, report) = recognised(recognise_face(&b, f, params(1e-5, 17)).unwrap());
    assert_eq!(e.kind(), NominalKind::Cylinder);
    assert!((e.max_deviation_m() - corner).abs() <= 1e-12, "{:e}", e.max_deviation_m());
    check_params(&e, pert.get("generating"));
    // The exact boundary: tol = deviation + guard passes, the next smaller binary64 does not.
    let Trial::Verified { max_deviation_m, guard_m, .. } = report.candidates[2].trial else { panic!() };
    let at = max_deviation_m + guard_m;
    let (e2, _) = recognised(recognise_face(&b, f, params(at, 17)).unwrap());
    assert_eq!(e2.kind(), NominalKind::Cylinder);
    let below = f64::from_bits(at.to_bits() - 1);
    match recognise_face(&b, f, params(below, 17)).unwrap() {
        Recognition::NotRecognised { report, .. } => {
            assert!(matches!(report.candidates[2].trial, Trial::Verified { within_tol: false, .. }));
        }
        Recognition::Recognised { element, .. } => {
            // A later candidate may still pass at this tolerance, never the cylinder.
            assert_ne!(element.kind(), NominalKind::Cylinder);
        }
        other => panic!("{other:?}"),
    }
}

// ---------------------------------------------------------------- AC-4

#[test]
fn ac4_analytic_geometry_returns_directs_result() {
    for file in ["../nominal/analytic_block.json", "../nominal/cone_tip.json"] {
        let b = common::builder(&common::load(file)).build().unwrap();
        let rec = Recogniser::new(&b).unwrap();
        let (mut faces, mut edges) = (0usize, 0usize);
        for ix in b.ids().values() {
            match *ix {
                EntityIx::Face(f) => {
                    let (got, got2) =
                        (recognise_face(&b, f, RecogParams::default()), rec.recognise_face(f, RecogParams::default()));
                    let want = map_face(&b, f).map(Recognition::Direct).map_err(RecogError::Direct);
                    assert_eq!(got, want);
                    assert_eq!(got2, want);
                    faces += 1;
                }
                EntityIx::Edge(e) => {
                    let want = map_edge(&b, e).map(Recognition::Direct).map_err(RecogError::Direct);
                    assert_eq!(recognise_edge(&b, e, 1e-7), want);
                    edges += 1;
                }
                _ => {}
            }
        }
        assert_eq!(faces, b.faces().len(), "{file}");
        assert_eq!(edges, b.edges().len(), "{file}");
    }
}

// ---------------------------------------------------------------- AC-5 and parameter checks

#[test]
fn ac5_bad_parameters() {
    let b = body("plane");
    let f = face_ix(&b, "f.plane");
    let grid_err = |g: u32| RecogError::BadParameter { name: "grid", value: f64::from(g) };
    for g in [0u32, 1, 2, 130, u32::MAX] {
        assert_eq!(recognise_face(&b, f, params(1e-7, g)), Err(grid_err(g)), "grid {g}");
    }
    for g in [3u32, 129] {
        let (e, report) = recognised(recognise_face(&b, f, params(1e-7, g)).unwrap());
        assert_eq!(e.kind(), NominalKind::Plane);
        assert_eq!(report.grid, Some(g));
        assert_eq!(report.grid_samples, (g * g) as usize);
    }
    for t in [0.0, -0.0, -1e-7, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            recognise_face(&b, f, params(t, 17)),
            Err(RecogError::BadParameter { name: "tol_m", value: t }),
            "tol {t}"
        );
    }
    match recognise_face(&b, f, params(f64::NAN, 17)) {
        Err(RecogError::BadParameter { name: "tol_m", value }) => assert!(value.is_nan()),
        other => panic!("{other:?}"),
    }
    // The smallest positive tolerance is accepted (and nothing passes: the guard is larger).
    assert!(matches!(recognise_face(&b, f, params(f64::from_bits(1), 17)).unwrap(), Recognition::NotRecognised { .. }));
    // Parameters are checked before anything else: a bad tolerance on a bad index, a bad grid
    // on an analytic face.
    let block = common::builder(&common::load("../nominal/analytic_block.json")).build().unwrap();
    let block_faces: Vec<FaceIx> =
        block.ids().values().filter_map(|ix| if let EntityIx::Face(f) = *ix { Some(f) } else { None }).collect();
    let block_edges: Vec<EdgeIx> =
        block.ids().values().filter_map(|ix| if let EntityIx::Edge(e) = *ix { Some(e) } else { None }).collect();
    assert!(map_face(&block, block_faces[0]).is_ok());
    assert_eq!(recognise_face(&block, block_faces[0], params(1e-7, 2)), Err(grid_err(2)));
    let ei = edge_ix(&b, "e.plane.0");
    assert_eq!(recognise_edge(&b, ei, 0.0), Err(RecogError::BadParameter { name: "tol_m", value: 0.0 }));
    // Unknown indexes (from a larger body).
    let big_face = *block_faces.iter().find(|f| f.index() >= 1).unwrap();
    assert_eq!(
        recognise_face(&b, big_face, RecogParams::default()),
        Err(RecogError::UnknownEntity { kind: EntityKind::Face, index: big_face.index() })
    );
    let big_edge = *block_edges.iter().find(|e| e.index() >= 4).unwrap();
    assert_eq!(
        recognise_edge(&b, big_edge, 1e-7),
        Err(RecogError::UnknownEntity { kind: EntityKind::Edge, index: big_edge.index() })
    );
    let rec = Recogniser::new(&b).unwrap();
    assert_eq!(rec.recognise_face(f, params(1e-7, 2)), Err(grid_err(2)));
    assert_eq!(
        rec.recognise_face(big_face, RecogParams::default()),
        Err(RecogError::UnknownEntity { kind: EntityKind::Face, index: big_face.index() })
    );
}

/// REQ-006: a bad tolerance is `BadParameter { name: "tol_m" }` on every entry point.
#[test]
fn bad_tolerance_is_a_bad_parameter() {
    let b = body("cylinder");
    let f = face_ix(&b, "f.cylinder");
    let ei = edge_ix(&b, "e.cylinder.0");
    let rec = Recogniser::new(&b).unwrap();
    for t in [0.0, -1.0, f64::INFINITY, -f64::MIN_POSITIVE] {
        let want = Err(RecogError::BadParameter { name: "tol_m", value: t });
        assert_eq!(recognise_face(&b, f, params(t, 17)), want, "{t}");
        assert_eq!(rec.recognise_face(f, params(t, 17)), want, "{t}");
        assert_eq!(recognise_edge(&b, ei, t), want, "{t}");
    }
    for r in [recognise_face(&b, f, params(f64::NAN, 17)), recognise_edge(&b, ei, f64::NAN)] {
        match r {
            Err(RecogError::BadParameter { name: "tol_m", value }) => assert!(value.is_nan()),
            other => panic!("{other:?}"),
        }
    }
}

/// REQ-006 order: `tol_m` is checked before `grid`, so both bad reports the tolerance.
#[test]
fn bad_tolerance_and_bad_grid_report_the_tolerance_first() {
    let b = body("plane");
    let f = face_ix(&b, "f.plane");
    let rec = Recogniser::new(&b).unwrap();
    for (t, g) in [(0.0, 2u32), (-1e-7, 130), (f64::INFINITY, 0)] {
        let want = Err(RecogError::BadParameter { name: "tol_m", value: t });
        assert_eq!(recognise_face(&b, f, params(t, g)), want);
        assert_eq!(rec.recognise_face(f, params(t, g)), want);
    }
    match recognise_face(&b, f, params(f64::NAN, 1)) {
        Err(RecogError::BadParameter { name: "tol_m", value }) => assert!(value.is_nan()),
        other => panic!("{other:?}"),
    }
    // Each alone gives its own name.
    assert_eq!(recognise_face(&b, f, params(1e-7, 2)), Err(RecogError::BadParameter { name: "grid", value: 2.0 }));
}

/// The torus on its inner side (R < 2 r, centre at tube angle 180 degrees: the circumferential
/// curvature is the larger) and at the top of the tube (circumferential curvature zero) is
/// recognised, with the tube choice the generator's exact comparison gives.
#[test]
fn torus_inner_side_and_top_are_recognised() {
    let ex = expected();
    for name in ["torus_inner", "torus_top"] {
        let label = format!("f.{name}");
        let g = ex.get("faces").get(&label);
        let b = body(name);
        let (e, report) = recognised(recognise_face(&b, face_ix(&b, &label), RecogParams::default()).unwrap());
        assert_eq!(e.kind(), NominalKind::Torus, "{name}");
        assert!(e.max_deviation_m() < 1e-12, "{name}: {:e}", e.max_deviation_m());
        check_params(&e, g);
        let accepted =
            report.candidates.iter().find(|c| matches!(c.trial, Trial::Verified { within_tol: true, .. })).unwrap();
        let want = if g.get("tube").str() == "larger" { TubeChoice::Larger } else { TubeChoice::Smaller };
        assert_eq!(accepted.tube, Some(want), "{name}");
        assert!(matches!(accepted.second, Some(SampleRef::Grid { .. })));
    }
    // On the inner side the larger-|k| choice takes the wrong direction and does not pass.
    let b = body("torus_inner");
    let (_, report) = recognised(recognise_face(&b, face_ix(&b, "f.torus_inner"), RecogParams::default()).unwrap());
    assert_eq!(report.candidates[4].tube, Some(TubeChoice::Larger));
    assert!(
        !matches!(report.candidates[4].trial, Trial::Verified { within_tol: true, .. }),
        "{:?}",
        report.candidates[4]
    );
    assert!(matches!(report.candidates[5].trial, Trial::Verified { within_tol: true, .. }));
}

// ---------------------------------------------------------------- REQ-004 order

/// A sphere patch within a coarse tolerance of a plane is a plane: plane comes first.
#[test]
fn req4_first_candidate_in_the_fixed_order_wins() {
    let b = body("sphere");
    let f = face_ix(&b, "f.sphere");
    let (e, report) = recognised(recognise_face(&b, f, params(0.1, 17)).unwrap());
    assert_eq!(e.kind(), NominalKind::Plane);
    assert!(matches!(report.candidates[0].trial, Trial::Verified { within_tol: true, .. }));
    for c in &report.candidates[1..] {
        assert_eq!(c.trial, Trial::NotTried);
    }
}

// ---------------------------------------------------------------- skip reasons and the guard

/// Below the rounding guard nothing passes, even an exact sphere; the non-spherical candidates
/// on an umbilic centre are skipped with a reason.
#[test]
fn tolerance_below_the_guard_and_umbilic_centre() {
    let b = body("sphere");
    let f = face_ix(&b, "f.sphere");
    match recognise_face(&b, f, params(1e-20, 17)).unwrap() {
        Recognition::NotRecognised { best_kind, best_deviation_m, report, .. } => {
            assert_eq!(best_kind, Some(NominalKind::Sphere));
            assert!(best_deviation_m.unwrap() < 1e-12);
            assert!(matches!(report.candidates[1].trial, Trial::Verified { within_tol: false, .. }));
            for c in &report.candidates[2..] {
                assert_eq!(c.trial, Trial::Skipped(Skip::Umbilic), "{:?}", c.kind);
            }
        }
        other => panic!("{other:?}"),
    }
}

/// A NURBS line edge below the guard: the line fails, the circle has zero curvature.
#[test]
fn line_edge_below_the_guard_skips_the_circle() {
    let b = body("plane");
    let ei = edge_ix(&b, "e.plane.0");
    match recognise_edge(&b, ei, 1e-30).unwrap() {
        Recognition::NotRecognised { entity, best_kind, report, .. } => {
            assert_eq!(entity, id("e.plane.0"));
            assert_eq!(best_kind, Some(NominalKind::Line));
            assert_eq!(report.candidates[1].trial, Trial::Skipped(Skip::ZeroCurvature));
        }
        other => panic!("{other:?}"),
    }
}

/// A face collapsed to a point: no normal at the centre, every candidate skipped, no best kind.
#[test]
fn degenerate_centre_skips_every_candidate() {
    let mut script = body_script("plane");
    let p = [0.5, 0.25, 0.125];
    let pt = || J::Arr(p.iter().map(|x| J::Num(*x)).collect());
    if let J::Obj(m) = &mut script {
        if let Some(J::Arr(vs)) = m.get_mut("vertices") {
            for v in vs {
                if let J::Obj(v) = v {
                    v.insert("point".into(), pt());
                }
            }
        }
        if let Some(J::Arr(es)) = m.get_mut("edges") {
            for e in es {
                if let J::Obj(e) = e {
                    if let Some(J::Obj(c)) = e.get_mut("curve") {
                        c.insert("ctrl".into(), J::Arr(vec![pt(), pt()]));
                    }
                }
            }
        }
        if let Some(J::Arr(fs)) = m.get_mut("faces") {
            if let J::Obj(f) = &mut fs[0] {
                if let Some(J::Obj(s)) = f.get_mut("surface") {
                    s.insert("ctrl".into(), J::Arr(vec![pt(), pt(), pt(), pt()]));
                }
            }
        }
    }
    let b = common::builder(&script).build().unwrap();
    let f = face_ix(&b, "f.plane");
    match recognise_face(&b, f, RecogParams::default()).unwrap() {
        Recognition::NotRecognised { best_kind, best_deviation_m, report, .. } => {
            assert_eq!(best_kind, None);
            assert_eq!(best_deviation_m, None);
            assert_eq!(report.centre, Some(SampleRef::Grid { i: 8, j: 8 }));
            for c in &report.candidates {
                assert_eq!(c.trial, Trial::Skipped(Skip::CentreDegenerate), "{:?}", c.kind);
            }
        }
        other => panic!("{other:?}"),
    }
}

/// Even grid sizes have four samples equally near the centre: the first in row-major order is
/// used and the tie is reported.
#[test]
fn even_grid_reports_the_centre_tie() {
    let b = body("cylinder");
    let f = face_ix(&b, "f.cylinder");
    let (e, report) = recognised(recognise_face(&b, f, params(1e-7, 4)).unwrap());
    assert_eq!(e.kind(), NominalKind::Cylinder);
    assert_eq!(report.centre, Some(SampleRef::Grid { i: 1, j: 1 }));
    assert!(report.ties.contains(&TieNote::CentreSample { count: 4 }));
}

// ---------------------------------------------------------------- error paths

/// An edge whose range runs past its NURBS curve's domain cannot be sampled.
#[test]
fn edge_outside_its_curve_domain_is_refused() {
    let mut script = body_script("plane");
    if let J::Obj(m) = &mut script {
        if let Some(J::Arr(es)) = m.get_mut("edges") {
            if let J::Obj(e) = &mut es[0] {
                e.insert("range".into(), J::Arr(vec![J::Num(0.0), J::Num(2.0)]));
            }
        }
    }
    let b = common::builder(&script).build().unwrap();
    let ei = edge_ix(&b, "e.plane.0");
    match recognise_edge(&b, ei, 1e-7) {
        Err(RecogError::EdgeEval { edge, k, error }) => {
            assert_eq!(edge, ei);
            // t_k = 2 k / 32 first exceeds 1 (beyond the 1e-14 clamp) at k = 17.
            assert_eq!(k, 17);
            assert_eq!(error.code(), "OutsideDomain");
        }
        other => panic!("{other:?}"),
    }
}

/// A boundary edge without a curve: its samples cannot be taken, so the face is refused.
#[test]
fn boundary_edge_without_curve_is_refused() {
    let mut script = body_script("plane");
    if let J::Obj(m) = &mut script {
        if let Some(J::Arr(es)) = m.get_mut("edges") {
            if let J::Obj(e) = &mut es[1] {
                e.insert("curve".into(), J::Null);
            }
        }
    }
    let b = common::builder(&script).build().unwrap();
    let f = face_ix(&b, "f.plane");
    let ei = edge_ix(&b, "e.plane.1");
    assert_eq!(recognise_face(&b, f, RecogParams::default()), Err(RecogError::EdgeWithoutCurve { edge: ei }));
    // recognise_edge hands a curve-less edge to DIRECT, whose error comes back unchanged.
    assert_eq!(recognise_edge(&b, ei, 1e-7), Err(RecogError::Direct(map_edge(&b, ei).unwrap_err())));
}

/// A face whose trimming cannot be derived is refused with TRIM's reason.
#[test]
fn undecidable_trim_is_refused() {
    let mut script = body_script("plane");
    if let J::Obj(m) = &mut script {
        // Coedge 1 loses its imported pcurve and its edge is moved 1 mm off the surface, so
        // PCURVE cannot derive one.
        if let Some(J::Arr(cs)) = m.get_mut("coedges") {
            if let J::Obj(c) = &mut cs[1] {
                c.insert("pcurve".into(), J::Null);
            }
        }
        let z = expected().get("faces").get("f.plane").get("axis").v3();
        if let Some(J::Arr(es)) = m.get_mut("edges") {
            if let J::Obj(e) = &mut es[1] {
                if let Some(J::Obj(c)) = e.get_mut("curve") {
                    let moved: Vec<J> = c
                        .get("ctrl")
                        .unwrap()
                        .arr()
                        .iter()
                        .map(|p| {
                            let q = p.v3();
                            J::Arr((0..3).map(|k| J::Num(q[k] + 1e-3 * z[k])).collect())
                        })
                        .collect();
                    c.insert("ctrl".into(), J::Arr(moved));
                }
            }
        }
    }
    let b = common::builder(&script).build().unwrap();
    let f = face_ix(&b, "f.plane");
    match recognise_face(&b, f, RecogParams::default()) {
        Err(RecogError::Trim(TrimError::Undecidable(u))) => assert_eq!(u.code(), "PcurveFailed"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn error_codes_are_stable() {
    let cases = [
        (RecogError::BadParameter { name: "grid", value: 2.0 }, "BadParameter"),
        (RecogError::NoSamples, "NoSamples"),
        (RecogError::NonFinite, "NonFinite"),
    ];
    for (e, c) in cases {
        assert_eq!(e.code(), c);
        assert!(!e.to_string().is_empty());
    }
}

// ---------------------------------------------------------------- AC-6 and REQ-005

fn push_bits(out: &mut String, xs: &[f64]) {
    for x in xs {
        out.push_str(&format!("{:016x},", x.to_bits()));
    }
}

fn element_bits(out: &mut String, e: &NominalElement) {
    out.push_str(e.kind().as_str());
    if let Some(fr) = e.params().frame() {
        push_bits(out, &fr.origin);
        push_bits(out, &fr.axis);
        push_bits(out, &fr.ref_dir);
    }
    match *e.params() {
        NominalParams::Cylinder { radius, .. }
        | NominalParams::Sphere { radius, .. }
        | NominalParams::Circle { radius, .. } => push_bits(out, &[radius]),
        NominalParams::Cone { radius, half_angle, .. } => push_bits(out, &[radius, half_angle]),
        NominalParams::Torus { major_radius, minor_radius, .. } => push_bits(out, &[major_radius, minor_radius]),
        _ => {}
    }
    push_bits(out, &[e.max_deviation_m()]);
}

fn trials_bits(out: &mut String, r: &fid_geo_cad::RecogReport) {
    for c in &r.candidates {
        if let Trial::Verified { max_deviation_m, guard_m, .. } = c.trial {
            push_bits(out, &[max_deviation_m, guard_m]);
        }
    }
}

/// Every output of AC-1 to AC-3, bit for bit.
fn all_outputs() -> String {
    let mut out = String::new();
    let ex = expected();
    for (label, g) in ex.get("faces").obj() {
        let b = body(g.get("body").str());
        let (e, r) = recognised(recognise_face(&b, face_ix(&b, label), RecogParams::default()).unwrap());
        element_bits(&mut out, &e);
        trials_bits(&mut out, &r);
    }
    for (label, g) in ex.get("edges").obj() {
        let b = body(g.get("body").str());
        let (e, r) = recognised(recognise_edge(&b, edge_ix(&b, label), 1e-7).unwrap());
        element_bits(&mut out, &e);
        trials_bits(&mut out, &r);
    }
    let b = body("cylinder_perturbed");
    let f = face_ix(&b, "f.cylinder_perturbed");
    let (e, r) = recognised(recognise_face(&b, f, params(1e-5, 17)).unwrap());
    element_bits(&mut out, &e);
    trials_bits(&mut out, &r);
    let b = freeform();
    if let Recognition::NotRecognised { best_deviation_m, report, .. } =
        recognise_face(&b, face_ix(&b, "f.freeform"), RecogParams::default()).unwrap()
    {
        push_bits(&mut out, &[best_deviation_m.unwrap()]);
        trials_bits(&mut out, &report);
    }
    out
}

/// AC-6: the outputs are pinned by a committed SHA-256, asserted on every CI platform (x86-64
/// Linux and Windows, ARM64 macOS), so a passing run on all three means bit-identical outputs.
/// The pin is a determinism regression value taken from a Rust run, not an oracle: correctness
/// is checked against the Python generating values in the AC-1 to AC-3 tests above.
#[test]
fn ac6_outputs_are_pinned_bit_for_bit() {
    let out = all_outputs();
    assert_eq!(out, all_outputs(), "REQ-005: two runs differ");
    let digest = common::hex(&fid_kci::kci::sha256(out.as_bytes()));
    assert_eq!(digest, AC6_DIGEST, "outputs: {out}");
}

const AC6_DIGEST: &str = "7e802a3f1c81ad8ad7c8e92fd85d7c88b3c912d9eb6091a3a813c4308ff13a0b";

/// REQ-005: the sample set does not depend on the tolerance.
#[test]
fn req5_sample_set_is_fixed_for_a_face_and_grid() {
    let b = body("torus");
    let f = face_ix(&b, "f.torus");
    let (_, a) = recognised(recognise_face(&b, f, params(1e-7, 17)).unwrap());
    let (_, c) = recognised(recognise_face(&b, f, params(1e-3, 17)).unwrap());
    assert_eq!((a.grid_samples, a.grid_outside, a.edge_samples), (c.grid_samples, c.grid_outside, c.edge_samples));
    assert_eq!(a.centre, c.centre);
}

/// Constructions that fail on these fixtures are reported with their reason, never dropped:
/// GEO.NURBS.ANALYTIC's refusal, a zero curvature, and the ties broken on the way. These are
/// the observed (deterministic, D0) outcomes on the committed fixtures at a tolerance below the
/// guard, where every candidate is tried (regression pins of the reasons, not an oracle).
#[test]
fn skipped_constructions_and_ties_are_reported() {
    use fid_geo_nurbs::AnalyticError;
    let run = |name: &str| {
        let b = body(name);
        match recognise_face(&b, face_ix(&b, &format!("f.{name}")), params(1e-20, 17)).unwrap() {
            Recognition::NotRecognised { best_kind, report, .. } => (best_kind, report),
            other => panic!("{name}: {other:?}"),
        }
    };
    let not_within = |t: Trial| matches!(t, Trial::Verified { within_tol: false, .. });
    let exact =
        |t: Trial| matches!(t, Trial::Verified { max_deviation_m, within_tol: false, .. } if max_deviation_m < 1e-12);
    // Cylinder: the cone's rulings are parallel up to rounding, its apex lands far away and the
    // placement is refused; the torus with the tube along the larger |k| is built and fails; with
    // the tube along the smaller (the ruling, exactly zero curvature) it cannot be built.
    let (best, r) = run("cylinder");
    assert_eq!(best, Some(NominalKind::Cylinder));
    assert!(matches!(r.candidates[3].trial, Trial::Skipped(Skip::Shape(AnalyticError::BadPlacement { .. }))));
    assert!(not_within(r.candidates[4].trial), "{:?}", r.candidates[4]);
    assert!(r.candidates[4].second.is_some());
    assert_eq!(r.candidates[5].trial, Trial::Skipped(Skip::ZeroCurvature));
    // Plane: |k1| == |k2| (both rounding noise) is a reported tie; the cone and the first torus
    // built from that noise are refused by GEO.NURBS.ANALYTIC (half-angle, radius).
    let (best, r) = run("plane");
    assert_eq!(best, Some(NominalKind::Plane));
    assert!(r.ties.contains(&TieNote::PrincipalMagnitude));
    assert!(matches!(r.candidates[3].trial, Trial::Skipped(Skip::Shape(AnalyticError::BadAngle { .. }))));
    assert!(matches!(r.candidates[4].trial, Trial::Skipped(Skip::Shape(AnalyticError::BadRadius { .. }))));
    assert!(not_within(r.candidates[5].trial), "{:?}", r.candidates[5]);
    // Cone: twelve samples give the same largest angle for the second ruling (the first is
    // used, the tie reported); the exact cone is below 1e-12 but not within a tolerance below
    // the guard; neither torus can be built (a zero tube curvature at the second sample).
    let (best, r) = run("cone");
    assert_eq!(best, Some(NominalKind::Cone));
    assert!(r.ties.contains(&TieNote::SecondSample { kind: NominalKind::Cone, count: 12 }));
    assert!(matches!(r.candidates[3].second, Some(SampleRef::Grid { .. })));
    assert!(exact(r.candidates[3].trial));
    assert_eq!(r.candidates[4].trial, Trial::Skipped(Skip::ZeroCurvature));
    assert_eq!(r.candidates[5].trial, Trial::Skipped(Skip::ZeroCurvature));
    // Torus (outer side): the larger-|k| tube is exact; the smaller-|k| choice divides by the
    // curvature of a second sample nearest to it, zero, and is skipped.
    let (best, r) = run("torus");
    assert_eq!(best, Some(NominalKind::Torus));
    assert!(matches!(r.candidates[4].second, Some(SampleRef::Grid { .. })));
    assert!(exact(r.candidates[4].trial));
    assert_eq!(r.candidates[5].trial, Trial::Skipped(Skip::ZeroCurvature));
    // Equal largest deviations at several samples are reported as ties.
    assert!(r.ties.iter().any(|t| matches!(t, TieNote::WorstSample { .. })));
}
