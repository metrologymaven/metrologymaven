//! GEO.CAD.TESS.FACE acceptance tests. Fixtures: `fixtures/geo/cad/tess/analytic_set/` (from
//! `make_tess_fixtures.py`), `stretched_patch.json`, `bowtie_loop.json` and the hand-labelled
//! `face_expected.json` (from `make_face_fixtures.py`). Every geometric check here is written
//! independently of the crate: closed-form distances and normals from the fixture scripts'
//! surface parameters, polygon areas by the shoelace formula, angles from dot and cross
//! products.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::BTreeMap;

use common::J;
use fid_geo_cad::{
    classify_uv, derive_pcurves, mesh_face, tessellate_edges, Body, BodyBuilder, EdgeTess, EdgeTessParams, EntityIx,
    FaceFailReason, FaceIx, FaceMesh, FaceMeshParams, FaceNote, Frame, Label, Pcurves, Sense, SurfaceDef,
    SurfaceParams, TopologyId, TrimClass, TrimError, TrimIndex, Undecidable, UvError, VertexRef, DEFAULT_TOL_M,
};
use fid_geo_nurbs::Surface;

const SET: &str = "../tess/analytic_set/";
const TESS: &str = "../tess/";

fn expected() -> J {
    common::load(&format!("{TESS}face_expected.json"))
}

struct Run {
    script: J,
    body: Body,
    pc: Pcurves,
    et: EdgeTess,
}

fn run_script(script: J) -> Run {
    let body = common::builder(&script).build().unwrap();
    let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
    let e = expected();
    let p = EdgeTessParams::new(e.get("chordal_m").f(), e.get("angular_rad").f()).unwrap();
    let et = tessellate_edges(&body, &pc, &p).unwrap();
    Run { script, body, pc, et }
}

fn analytic(name: &str) -> Run {
    run_script(common::load(&format!("{SET}{name}.json")))
}

fn tess_fixture(name: &str) -> Run {
    run_script(common::load(&format!("{TESS}{name}.json")))
}

fn params() -> FaceMeshParams {
    FaceMeshParams::new(expected().get("chordal_m").f()).unwrap()
}

fn face_ix(b: &Body, label: &str) -> FaceIx {
    match b.lookup(&TopologyId::Imported(Label::new(label).unwrap())) {
        Some(EntityIx::Face(f)) => f,
        other => panic!("{label}: {other:?}"),
    }
}

fn mesh(r: &Run, label: &str, p: &FaceMeshParams) -> Result<FaceMesh, fid_geo_cad::FaceFailed> {
    mesh_face(&r.body, &r.pc, &r.et, face_ix(&r.body, label), p)
}

/// The fixture script's face entry with this label.
fn face_script<'a>(r: &'a Run, label: &str) -> &'a J {
    r.script.get("faces").arr().iter().find(|f| f.label() == Some(label)).unwrap()
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

fn norm(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

fn unit(a: [f64; 3]) -> [f64; 3] {
    let n = norm(a);
    [a[0] / n, a[1] / n, a[2] / n]
}

/// Closed-form distance from `p` to the fixture's analytic surface, and its outward unit
/// normal at the foot (by the face sense).
fn analytic_check(surface: &J, sense: &str, p: [f64; 3]) -> (f64, [f64; 3]) {
    let o = surface.get("origin").v3();
    let z = unit(surface.get("axis").v3());
    let s = if sense == "same" { 1.0 } else { -1.0 };
    let d = sub(p, o);
    match surface.get("type").str() {
        "plane" => (dot(d, z).abs(), [s * z[0], s * z[1], s * z[2]]),
        "cylinder" => {
            let h = dot(d, z);
            let radial = sub(d, [h * z[0], h * z[1], h * z[2]]);
            let rr = norm(radial);
            let n = unit(radial);
            ((rr - surface.get("radius").f()).abs(), [s * n[0], s * n[1], s * n[2]])
        }
        "sphere" => {
            let n = unit(d);
            ((norm(d) - surface.get("radius").f()).abs(), [s * n[0], s * n[1], s * n[2]])
        }
        "torus" => {
            // From the nearest point of the centre circle.
            let h = dot(d, z);
            let radial = unit(sub(d, [h * z[0], h * z[1], h * z[2]]));
            let big = surface.get("major_radius").f();
            let t = sub(d, [big * radial[0], big * radial[1], big * radial[2]]);
            let n = unit(t);
            ((norm(t) - surface.get("minor_radius").f()).abs(), [s * n[0], s * n[1], s * n[2]])
        }
        t => panic!("no closed form for {t}"),
    }
}

fn xyz(r: &Run, m: &FaceMesh, v: u64) -> [f64; 3] {
    match m.verts()[v as usize] {
        VertexRef::Boundary { index, .. } => r.et.points[index as usize],
        VertexRef::Interior { xyz, .. } => xyz,
    }
}

/// The TESS.EDGE segments of one face as shared-index pairs, with how many coedges of the
/// face carry each (a seam edge's segments appear once per chart side).
fn face_segments(r: &Run, f: FaceIx) -> BTreeMap<(u64, u64), usize> {
    let mut out = BTreeMap::new();
    for &lx in r.body.face(f).unwrap().loops() {
        for &cx in r.body.r#loop(lx).unwrap().coedges() {
            let ix = &r.et.coedges[cx.index()].vertex_ix;
            for w in ix.windows(2) {
                let k = if w[0] < w[1] { (w[0], w[1]) } else { (w[1], w[0]) };
                *out.entry(k).or_insert(0) += 1;
            }
        }
    }
    out
}

/// Triangle edges between two boundary vertices, as shared-index pairs, counted.
fn boundary_edges(m: &FaceMesh) -> BTreeMap<(u64, u64), usize> {
    let mut out = BTreeMap::new();
    for t in m.tris() {
        for k in 0..3 {
            let (a, b) = (m.verts()[t[k] as usize], m.verts()[t[(k + 1) % 3] as usize]);
            if let (VertexRef::Boundary { index: ia, .. }, VertexRef::Boundary { index: ib, .. }) = (a, b) {
                let key = if ia < ib { (ia, ib) } else { (ib, ia) };
                *out.entry(key).or_insert(0) += 1;
            }
        }
    }
    out
}

// ---------------------------------------------------------------- AC-1

/// AC-1: every face the spec rules let be meshed is meshed at t = 1e-5 m: interior vertices
/// within 1e-9 m of the closed-form surface, every TESS.EDGE segment an edge of exactly one
/// triangle (per chart side), every centroid Inside, every normal outward.
#[test]
fn ac1_analytic_set() {
    let e = expected();
    let on_surface = e.get("vertex_on_surface_m").f();
    for (name, want) in e.get("analytic_set").obj() {
        let r = analytic(name);
        // Coverage: the labelled outcomes name every face of the body, once.
        let mut labelled: Vec<String> = want.get("meshed").arr().iter().map(|j| j.str().to_string()).collect();
        labelled.extend(want.get("failed").obj().keys().cloned());
        labelled.sort();
        let mut faces: Vec<String> =
            r.script.get("faces").arr().iter().map(|f| f.label().unwrap().to_string()).collect();
        faces.sort();
        assert_eq!(labelled, faces, "{name}: meshed and failed faces must cover the body");
        for lab in want.get("meshed").arr() {
            let lab = lab.str();
            let f = face_ix(&r.body, lab);
            let m = mesh(&r, lab, &params()).unwrap_or_else(|err| panic!("{name} {lab}: {err}"));
            assert_eq!(m.face(), r.body.face(f).unwrap().id(), "REQ-004");
            let fs = face_script(&r, lab);
            let (surface, sense) = (fs.get("surface"), fs.get("sense").str());
            // REQ-001: interior vertices on the exact surface.
            let mut interior = 0;
            for v in m.verts() {
                if let VertexRef::Interior { xyz, .. } = v {
                    let (d, _) = analytic_check(surface, sense, *xyz);
                    assert!(d <= on_surface, "{name} {lab}: interior vertex {d:e} m off the surface");
                    interior += 1;
                }
            }
            assert_eq!(interior, m.checks().interior_vertices, "{name} {lab}");
            // REQ-002: every segment exactly once per chart side.
            let want_segs = face_segments(&r, f);
            let got = boundary_edges(&m);
            for (k, n) in &want_segs {
                assert_eq!(got.get(k), Some(n), "{name} {lab}: segment {k:?}");
            }
            let n_segs: usize = want_segs.values().sum();
            assert_eq!(m.checks().boundary_segments, n_segs, "{name} {lab}");
            // REQ-003: centroids Inside and normals outward (checked from outside).
            let idx = TrimIndex::build(&r.body, &r.pc, f).unwrap();
            for t in m.tris() {
                let uv: Vec<[f64; 2]> = t.iter().map(|&v| m.verts()[v as usize].uv()).collect();
                let c = [(uv[0][0] + uv[1][0] + uv[2][0]) / 3.0, (uv[0][1] + uv[1][1] + uv[2][1]) / 3.0];
                assert_eq!(classify_uv(&idx, c[0], c[1], DEFAULT_TOL_M).unwrap(), TrimClass::Inside, "{name} {lab}");
                let p = [xyz(&r, &m, t[0]), xyz(&r, &m, t[1]), xyz(&r, &m, t[2])];
                let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
                let g = [
                    (p[0][0] + p[1][0] + p[2][0]) / 3.0,
                    (p[0][1] + p[1][1] + p[2][1]) / 3.0,
                    (p[0][2] + p[1][2] + p[2][2]) / 3.0,
                ];
                let (_, outward) = analytic_check(surface, sense, g);
                assert!(dot(n, outward) > 0.0, "{name} {lab}: triangle {t:?} faces inward");
            }
            assert_eq!(m.checks().centroids_inside, m.tris().len());
            assert_eq!(m.checks().orientations, m.tris().len());
        }
        for (lab, why) in want.get("failed").obj() {
            let err = mesh(&r, lab, &params()).unwrap_err();
            assert_eq!(err.reason.code(), why.get("reason").str(), "{name} {lab}");
            match err.reason {
                FaceFailReason::Trim(TrimError::Undecidable(u)) => {
                    assert_eq!(u.code(), why.get("undecidable").str(), "{name} {lab}")
                }
                other => panic!("{name} {lab}: {other:?}"),
            }
            assert_eq!(err.id.as_ref(), Some(r.body.face(face_ix(&r.body, lab)).unwrap().id()));
        }
    }
}

/// The sphere: seeds where it is curved, poles handled (two chart points of one vertex).
#[test]
fn sphere_notes_and_seeds() {
    let r = analytic("sphere");
    let m = mesh(&r, "f-sphere", &params()).unwrap();
    let s = m.seeds();
    // kappa = 1 / r for r = 15 mm (the grid's regular samples).
    assert!((s.kappa - 1.0 / 0.015).abs() <= 1e-9 * s.kappa, "{}", s.kappa);
    assert!(s.used > 1000 && s.used <= s.planned - s.dropped_near_boundary, "{s:?}");
    assert!(m.notes().iter().any(|n| matches!(n, FaceNote::PoleTrianglesDropped { count } if *count >= 2)));
    // A metric power of two within sqrt(2) of |S_u| = |S_v| = r at the equator.
    for f in m.metric() {
        assert!(f / 0.015 < 2f64.sqrt() && 0.015 / f <= 2f64.sqrt(), "{f}");
    }
}

// ---------------------------------------------------------------- AC-2

/// AC-2: the washer's planar annuli have no triangle in the hole, and their triangles cover
/// exactly the outer polygon minus the hole polygon (shoelace areas of the edge samples).
#[test]
fn ac2_holes_are_empty() {
    let e = expected();
    let ac2 = e.get("ac2");
    let r = analytic(ac2.get("body").str());
    let r_in = ac2.get("hole_radius_m").f();
    for lab in ac2.get("faces").arr() {
        let lab = lab.str();
        let f = face_ix(&r.body, lab);
        let m = mesh(&r, lab, &params()).unwrap();
        // The loops' sample polygons in the xy plane.
        let mut polys: Vec<Vec<[f64; 2]>> = Vec::new();
        for &lx in r.body.face(f).unwrap().loops() {
            let mut poly = Vec::new();
            for &cx in r.body.r#loop(lx).unwrap().coedges() {
                for &ix in &r.et.coedges[cx.index()].vertex_ix {
                    let p = r.et.points[ix as usize];
                    if poly.last() != Some(&[p[0], p[1]]) {
                        poly.push([p[0], p[1]]);
                    }
                }
            }
            if poly.first() == poly.last() {
                poly.pop();
            }
            polys.push(poly);
        }
        let shoelace = |p: &[[f64; 2]]| -> f64 {
            let mut a = 0.0;
            for k in 0..p.len() {
                let (q, w) = (p[k], p[(k + 1) % p.len()]);
                a += q[0] * w[1] - w[0] * q[1];
            }
            (a / 2.0).abs()
        };
        let radius = |p: &[[f64; 2]]| {
            let mut r = 0.0;
            for q in p {
                let d = (q[0] * q[0] + q[1] * q[1]).sqrt();
                if d > r {
                    r = d;
                }
            }
            r
        };
        let (outer, hole): (Vec<_>, Vec<_>) = polys.iter().partition(|p| radius(p) > 1.5 * r_in);
        assert_eq!((outer.len(), hole.len()), (1, 1), "{lab}");
        let hole = hole[0];
        let want = shoelace(outer[0]) - shoelace(hole);
        let mut got = 0.0;
        for t in m.tris() {
            let p = [xyz(&r, &m, t[0]), xyz(&r, &m, t[1]), xyz(&r, &m, t[2])];
            got += norm(cross(sub(p[1], p[0]), sub(p[2], p[0]))) / 2.0;
            // No centroid inside the hole polygon (convex, either orientation).
            let g = [(p[0][0] + p[1][0] + p[2][0]) / 3.0, (p[0][1] + p[1][1] + p[2][1]) / 3.0];
            let mut signs = (0, 0);
            for k in 0..hole.len() {
                let (a, b) = (hole[k], hole[(k + 1) % hole.len()]);
                let o = (b[0] - a[0]) * (g[1] - a[1]) - (b[1] - a[1]) * (g[0] - a[0]);
                if o > 0.0 {
                    signs.0 += 1;
                } else {
                    signs.1 += 1;
                }
            }
            assert!(signs.0 > 0 && signs.1 > 0, "{lab}: triangle {t:?} lies in the hole");
        }
        assert!((got - want).abs() <= 1e-12 * want, "{lab}: area {got:e} vs {want:e}");
    }
}

// ---------------------------------------------------------------- AC-3

/// AC-3: the 1:1000 stretched NURBS patch gives no 3-D angle below 5 degrees; the metric
/// chart's powers of two undo the aspect.
#[test]
fn ac3_stretched_patch_has_no_slivers() {
    let e = expected();
    let min_deg = e.get("ac3").get("min_angle_deg").f();
    let r = tess_fixture("stretched_patch");
    let m = mesh(&r, "f-patch", &params()).unwrap();
    assert!(m.tris().len() > 50, "{}", m.tris().len());
    assert!(m.seeds().used > 10, "{:?}", m.seeds());
    let [su, sv] = m.metric();
    assert!(sv / su > 500.0 && sv / su < 2000.0, "{su} {sv}");
    let mut worst = f64::INFINITY;
    for t in m.tris() {
        let p = [xyz(&r, &m, t[0]), xyz(&r, &m, t[1]), xyz(&r, &m, t[2])];
        for k in 0..3 {
            let (a, b) = (sub(p[(k + 1) % 3], p[k]), sub(p[(k + 2) % 3], p[k]));
            let ang = norm(cross(a, b)).atan2(dot(a, b)).to_degrees();
            if ang < worst {
                worst = ang;
            }
        }
    }
    assert!(worst >= min_deg, "smallest angle {worst} degrees");
    // Interior vertices are S(u, v) of the patch (REQ-001), evaluated independently of the
    // mesher through the fixture's own control net by de Boor's recurrence on the clamped
    // Bezier patch (degree 3, one span): Bernstein weights in u / 1000 and v.
    let s = face_script(&r, "f-patch").get("surface");
    let ctrl: Vec<[f64; 3]> = s.get("ctrl").arr().iter().map(J::v3).collect();
    let bern = |t: f64| [(1.0 - t).powi(3), 3.0 * t * (1.0 - t).powi(2), 3.0 * t * t * (1.0 - t), t.powi(3)];
    for v in m.verts() {
        if let VertexRef::Interior { uv, xyz } = v {
            let (bu, bv) = (bern(uv[0] / 1000.0), bern(uv[1]));
            let mut q = [0.0; 3];
            for i in 0..4 {
                for j in 0..4 {
                    let w = bu[i] * bv[j];
                    for (qc, pc) in q.iter_mut().zip(&ctrl[i * 4 + j]) {
                        *qc += w * pc;
                    }
                }
            }
            assert!(norm(sub(q, *xyz)) <= 1e-9, "{uv:?}");
        }
    }
}

// ---------------------------------------------------------------- AC-4

/// AC-4: a bow-tie loop fails with SelfIntersectingBoundary and no triangles.
#[test]
fn ac4_bowtie_fails() {
    let e = expected();
    let r = tess_fixture("bowtie_loop");
    let err = mesh(&r, "f-bowtie", &params()).unwrap_err();
    assert_eq!(err.reason.code(), e.get("ac4").get("reason").str());
    assert_eq!(err.reason, FaceFailReason::SelfIntersectingBoundary);
    assert_eq!(err.face, face_ix(&r.body, "f-bowtie"));
}

// ---------------------------------------------------------------- AC-5 (in-process part)

fn mesh_text(m: &FaceMesh) -> String {
    let mut s = format!("{}\n", m.face());
    for v in m.verts() {
        match v {
            VertexRef::Boundary { index, uv } => {
                s += &format!("B {index} {:016x} {:016x}\n", uv[0].to_bits(), uv[1].to_bits())
            }
            VertexRef::Interior { uv, xyz } => {
                s += &format!("I {:016x} {:016x}", uv[0].to_bits(), uv[1].to_bits());
                for c in xyz {
                    s += &format!(" {:016x}", c.to_bits());
                }
                s += "\n";
            }
        }
    }
    for t in m.tris() {
        s += &format!("T {} {} {}\n", t[0], t[1], t[2]);
    }
    s
}

/// AC-5: meshing is a pure function of its inputs (two runs, and a second body built from the
/// same script, give byte-identical canonical texts), the triangle list is canonical (each
/// triangle starts at its smallest vertex, the list sorted), and the FNV-1a 64 digest of the
/// canonical text equals the committed value in `face_expected.json` on every CI target
/// (Linux x86-64, macOS ARM64, Windows x86-64, wasm32). The committed digests are a
/// regression pin recorded from this code's output, not an independent oracle: they show the
/// bytes agree across targets, not that they are right (AC-1 to AC-4 check that). A mismatch
/// prints the actual digest.
#[test]
fn ac5_deterministic_and_canonical() {
    let e = expected();
    let pins = e.get("ac5").get("fnv1a64");
    for (name, lab) in [("sphere", "f-sphere"), ("washer", "f-top"), ("washer", "f-outer-cyl"), ("cube", "f-zlo")] {
        let a = analytic(name);
        let b = analytic(name);
        let ma = mesh(&a, lab, &params()).unwrap();
        let mb = mesh(&b, lab, &params()).unwrap();
        let mc = mesh(&a, lab, &params()).unwrap();
        let (ta, tb, tc) = (mesh_text(&ma), mesh_text(&mb), mesh_text(&mc));
        assert_eq!(ta, tb, "{name} {lab}");
        assert_eq!(ta, tc, "{name} {lab}");
        for t in ma.tris() {
            assert!(t[0] < t[1] && t[0] < t[2], "{t:?}");
        }
        assert!(ma.tris().windows(2).all(|w| w[0] < w[1]), "{name} {lab}: sorted, no duplicates");
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in ta.bytes() {
            h = (h ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
        let got = format!("{h:016x}");
        let want = pins.get(&format!("{name} {lab}")).str();
        assert_eq!(got, want, "AC-5 {name} {lab}: {} triangles, actual FNV-1a 64 {got}", ma.tris().len());
    }
}

// ---------------------------------------------------------------- error paths and notes

#[test]
fn bad_params_are_refused() {
    for t in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert_eq!(FaceMeshParams::new(t), Err(FaceFailReason::BadParams { what: "chordal_m" }));
    }
    let r = analytic("cube");
    let mut p = params();
    p.trim_tol_m = 0.0;
    let err = mesh(&r, "f-zlo", &p).unwrap_err();
    assert_eq!(err.reason, FaceFailReason::BadParams { what: "trim_tol_m" });
    let mut p = params();
    p.max_seeds = fid_geo_cad::tess::MAX_SEEDS_LIMIT + 1;
    assert_eq!(mesh(&r, "f-zlo", &p).unwrap_err().reason, FaceFailReason::BadParams { what: "max_seeds" });
    let mut p = params();
    p.max_work = 0;
    assert_eq!(mesh(&r, "f-zlo", &p).unwrap_err().reason, FaceFailReason::BadParams { what: "max_work" });
    p.max_work = fid_geo_cad::tess::MAX_WORK_LIMIT + 1;
    assert_eq!(mesh(&r, "f-zlo", &p).unwrap_err().reason, FaceFailReason::BadParams { what: "max_work" });
}

#[test]
fn unknown_face_and_mismatch() {
    let cube = analytic("cube");
    let sphere = analytic("sphere");
    let f5 = face_ix(&cube.body, "f-xhi");
    let f5 = if f5.index() == 0 { face_ix(&cube.body, "f-zlo") } else { f5 };
    let err = mesh_face(&sphere.body, &sphere.pc, &sphere.et, f5, &params()).unwrap_err();
    assert_eq!(err.reason, FaceFailReason::UnknownFace);
    assert_eq!(err.id, None);
    let f = face_ix(&sphere.body, "f-sphere");
    let err = mesh_face(&sphere.body, &sphere.pc, &cube.et, f, &params()).unwrap_err();
    assert_eq!(err.reason, FaceFailReason::Mismatch);
    // A coedge list that names another coedge.
    let mut et = sphere.et.clone();
    et.coedges.swap(0, 1);
    let err = mesh_face(&sphere.body, &sphere.pc, &et, f, &params()).unwrap_err();
    assert_eq!(err.reason, FaceFailReason::Mismatch);
}

#[test]
fn a_coedge_without_uv_fails() {
    let r = analytic("cube");
    let f = face_ix(&r.body, "f-zlo");
    let lx = r.body.face(f).unwrap().loops()[0];
    let cx = r.body.r#loop(lx).unwrap().coedges()[1];
    let mut et = r.et.clone();
    et.coedges[cx.index()].uv = Err(UvError::OutsideTrim { t: 0.5 });
    let err = mesh_face(&r.body, &r.pc, &et, f, &params()).unwrap_err();
    assert_eq!(err.reason, FaceFailReason::Uv { coedge: cx, error: UvError::OutsideTrim { t: 0.5 } });
}

#[test]
fn a_face_without_loops_fails() {
    let mut b = BodyBuilder::new([7; 16]);
    let plane = SurfaceDef::analytic(SurfaceParams::Plane {
        frame: Frame { origin: [0.0; 3], axis: [0.0, 0.0, 1.0], ref_dir: [1.0, 0.0, 0.0] },
    })
    .unwrap();
    let f = b.add_face(plane, Sense::Same, vec![], Some("f-open"));
    b.add_shell(vec![f], false);
    let body = b.build().unwrap();
    let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
    let et = tessellate_edges(&body, &pc, &EdgeTessParams::new(1e-5, 0.2).unwrap()).unwrap();
    let err = mesh_face(&body, &pc, &et, face_ix(&body, "f-open"), &params()).unwrap_err();
    assert_eq!(err.reason, FaceFailReason::NoLoops);
}

/// A loop whose samples visit only two distinct chart points (A -> B -> A, then two
/// zero-length coedges at A) is degenerate. Built by editing the cube face's edge samples, so
/// TRIM (which reads the unedited pcurves) still decides the face and DegenerateLoop itself is
/// reached.
#[test]
fn a_two_point_loop_is_degenerate() {
    let r = analytic("cube");
    let f = face_ix(&r.body, "f-zlo");
    let lx = r.body.face(f).unwrap().loops()[0];
    let cs = r.body.r#loop(lx).unwrap().coedges().to_vec();
    assert_eq!(cs.len(), 4);
    let mut et = r.et.clone();
    let c0 = et.coedges[cs[0].index()].clone();
    let (ia, ib) = (c0.vertex_ix[0], c0.vertex_ix[1]);
    let uv0 = c0.uv.clone().unwrap();
    let (ua, ub) = (uv0[0], uv0[1]);
    for (k, (ix, uv)) in [((ib, ia), (ub, ua)), ((ia, ia), (ua, ua)), ((ia, ia), (ua, ua))].into_iter().enumerate() {
        let c = &mut et.coedges[cs[k + 1].index()];
        c.vertex_ix = vec![ix.0, ix.1];
        c.uv = Ok(vec![uv.0, uv.1]);
    }
    let err = mesh_face(&r.body, &r.pc, &et, f, &params()).unwrap_err();
    assert_eq!(err.reason, FaceFailReason::DegenerateLoop { r#loop: lx });
}

/// A comb boundary (a seam coedge of the washer's outer cylinder replaced by a zigzag across
/// the whole chart width) registers each long tooth in every bucket cell it spans; the bucket
/// list hits its memory bound and fails with Budget instead of growing.
#[test]
fn a_comb_boundary_hits_the_bucket_bound() {
    let r = analytic("washer");
    let f = face_ix(&r.body, "f-outer-cyl");
    let lx = r.body.face(f).unwrap().loops()[0];
    let mut et = r.et.clone();
    // The seam coedge whose samples run up the chart side with the larger u.
    let cx = *r
        .body
        .r#loop(lx)
        .unwrap()
        .coedges()
        .iter()
        .find(|c| {
            let uv = et.coedges[c.index()].uv.clone().unwrap();
            uv.len() == 2 && uv[0][0] == uv[1][0] && uv[0][0] > 1.0 && uv[1][1] > uv[0][1]
        })
        .unwrap();
    let c = et.coedges[cx.index()].clone();
    let uv = c.uv.clone().unwrap();
    let (u_hi, v0, v1) = (uv[0][0], uv[0][1], uv[1][1]);
    // More than the least number of registrations that is always accepted.
    let teeth = 40_000;
    let mut ix = vec![c.vertex_ix[0]];
    let mut pts = vec![uv[0]];
    for k in 1..teeth {
        let v = v0 + (v1 - v0) * k as f64 / teeth as f64;
        let u = if k % 2 == 1 { 0.1 } else { u_hi };
        ix.push(et.points.len() as u64);
        et.points.push([0.0, 0.0, v]);
        pts.push([u, v]);
    }
    ix.push(c.vertex_ix[1]);
    pts.push(uv[1]);
    let slot = &mut et.coedges[cx.index()];
    slot.vertex_ix = ix;
    slot.uv = Ok(pts);
    let err = mesh_face(&r.body, &r.pc, &et, f, &params()).unwrap_err();
    assert_eq!(err.reason, FaceFailReason::Budget { what: "buckets" });
}

/// A cylinder band bounded by two circles and no seam edge winds a period: it is cut once.
#[test]
fn a_winding_loop_is_cut_open() {
    let script = common::load("cylinder_band.json");
    let r = run_script(script);
    let m = mesh(&r, "f-band", &params()).unwrap();
    assert!(m.notes().contains(&FaceNote::CutOpen { cuts: 1 }), "{:?}", m.notes());
    assert!(!m.twins().is_empty());
    let f = face_ix(&r.body, "f-band");
    assert_eq!(m.checks().boundary_segments, face_segments(&r, f).values().sum::<usize>());
}

#[test]
fn work_bound_fails_closed() {
    let r = analytic("sphere");
    let mut p = params();
    p.max_work = 1000;
    assert_eq!(mesh(&r, "f-sphere", &p).unwrap_err().reason, FaceFailReason::Budget { what: "max_work" });
}

#[test]
fn seed_bound_widens_the_spacing() {
    let r = analytic("sphere");
    let mut p = params();
    p.max_seeds = 200;
    let m = mesh(&r, "f-sphere", &p).unwrap();
    assert!(m.seeds().planned <= 200, "{:?}", m.seeds());
    let widened = m.notes().iter().find_map(|n| match n {
        FaceNote::SeedSpacingWidened { wanted_m, used_m } => Some((*wanted_m, *used_m)),
        _ => None,
    });
    let (wanted, used) = widened.unwrap();
    assert!(used > wanted, "{wanted} {used}");
    assert_eq!(m.seeds().spacing_m, Some(used));
}

/// A band of 1 m makes every centroid OnBoundary: REQ-003 fails closed.
#[test]
fn a_centroid_in_the_band_fails() {
    let r = analytic("cube");
    let mut p = params();
    p.trim_tol_m = 1.0;
    let err = mesh(&r, "f-zlo", &p).unwrap_err();
    assert_eq!(err.reason, FaceFailReason::CentroidNotInside { class: TrimClass::OnBoundary });
}

/// Two samples of a rim on one shared point: the triangle at their segment has no area and is
/// dropped, and the segment without a triangle is refused by REQ-002's check.
#[test]
fn a_lost_boundary_segment_fails() {
    let r = analytic("washer");
    let f = face_ix(&r.body, "f-top");
    let lx = r.body.face(f).unwrap().loops()[0];
    let cx = r.body.r#loop(lx).unwrap().coedges()[0];
    let mut et = r.et.clone();
    let c = &mut et.coedges[cx.index()];
    c.vertex_ix[4] = c.vertex_ix[3];
    let err = mesh_face(&r.body, &r.pc, &et, f, &params()).unwrap_err();
    assert_eq!(err.reason, FaceFailReason::BoundaryNotConforming);
}

/// Without interior seeds the sphere's pole triangles take seam samples; dropping them (they
/// have zero area) leaves a seam segment without a triangle, which REQ-002's check refuses. The
/// sphere is then meshed about another axis, whose poles are no seam samples.
#[test]
fn a_sphere_is_tried_about_another_axis() {
    let r = analytic("sphere");
    let mut p = params();
    p.max_seeds = 0;
    let m = mesh(&r, "f-sphere", &p).unwrap();
    assert!(m.notes().contains(&FaceNote::ChartTurned), "{:?}", m.notes());
    let f = face_ix(&r.body, "f-sphere");
    assert_eq!(m.checks().boundary_segments, face_segments(&r, f).values().sum::<usize>());
    // Every vertex is given in the face's own chart.
    let s = r.body.face(f).unwrap().surface().as_analytic().unwrap();
    for v in m.verts() {
        let (uv, at) = (
            v.uv(),
            match *v {
                VertexRef::Boundary { index, .. } => r.et.points[index as usize],
                VertexRef::Interior { xyz, .. } => xyz,
            },
        );
        let q = s.eval(uv[0], uv[1], 0).unwrap().p;
        let d = (0..3).map(|i| (q[i] - at[i]) * (q[i] - at[i])).sum::<f64>().sqrt();
        assert!(d < 1e-12, "{uv:?}: {d:e}");
    }
}

/// A repeated sample inside one coedge is merged and reported, never a zero-length triangle
/// edge.
#[test]
fn zero_length_segments_are_reported() {
    let r = analytic("washer");
    let f = face_ix(&r.body, "f-top");
    let lx = r.body.face(f).unwrap().loops()[0];
    let cx = r.body.r#loop(lx).unwrap().coedges()[0];
    let mut et = r.et.clone();
    let c = &mut et.coedges[cx.index()];
    let ix = c.vertex_ix[1];
    c.vertex_ix.insert(1, ix);
    let mut uv = c.uv.clone().unwrap();
    uv.insert(1, uv[1]);
    c.uv = Ok(uv);
    let m = mesh_face(&r.body, &r.pc, &et, f, &params()).unwrap();
    assert!(m.notes().contains(&FaceNote::ZeroLengthSegments { count: 1 }), "{:?}", m.notes());
}

/// A pinch (one chart point twice in a loop) is a self-touching boundary.
#[test]
fn a_repeated_point_fails() {
    let r = analytic("cube");
    let f = face_ix(&r.body, "f-zlo");
    let lx = r.body.face(f).unwrap().loops()[0];
    let cs = r.body.r#loop(lx).unwrap().coedges().to_vec();
    let mut et = r.et.clone();
    // Make the second coedge's end the first coedge's start (same index and uv).
    let first = et.coedges[cs[0].index()].clone();
    let c = &mut et.coedges[cs[1].index()];
    let last = c.vertex_ix.len() - 1;
    let mut uv = c.uv.clone().unwrap();
    uv.insert(last, first.uv.clone().unwrap()[0]);
    c.vertex_ix.insert(last, first.vertex_ix[0]);
    c.uv = Ok(uv);
    let err = mesh_face(&r.body, &r.pc, &et, f, &params()).unwrap_err();
    assert_eq!(err.reason, FaceFailReason::SelfIntersectingBoundary);
}

#[test]
fn reason_codes_and_display() {
    let reasons = [
        (FaceFailReason::BadParams { what: "x" }, "BadParams"),
        (FaceFailReason::UnknownFace, "UnknownFace"),
        (FaceFailReason::Mismatch, "Mismatch"),
        (FaceFailReason::NoLoops, "NoLoops"),
        (FaceFailReason::Trim(TrimError::Undecidable(Undecidable::FarEnd)), "Trim"),
        (FaceFailReason::SelfIntersectingBoundary, "SelfIntersectingBoundary"),
        (FaceFailReason::SurfaceEval, "SurfaceEval"),
        (FaceFailReason::MetricDegenerate, "MetricDegenerate"),
        (FaceFailReason::Budget { what: "max_work" }, "Budget"),
        (FaceFailReason::BoundaryNotConforming, "BoundaryNotConforming"),
        (FaceFailReason::CentroidNotInside { class: TrimClass::Outside }, "CentroidNotInside"),
        (FaceFailReason::OrientationMismatch, "OrientationMismatch"),
        (FaceFailReason::Cut, "Cut"),
        (FaceFailReason::Triangulation, "Triangulation"),
    ];
    for (r, code) in reasons {
        assert_eq!(r.code(), code);
        assert!(!r.to_string().is_empty());
    }
    let r = analytic("plate_offset");
    let err = mesh(&r, "f-plate", &params()).unwrap_err();
    assert!(err.to_string().contains("f-plate"), "{err}");
}

/// The GEO.CAD.TOPO fixtures beyond the analytic set: a seam-crossing window on a cylinder
/// and a plate whose hole is one closed circle edge are meshed (the circle's two ends differ
/// by rounding and are joined, not dropped); a band without a seam edge is cut open; a face
/// whose loop runs clockwise in TRIM's chart (the meridian hemisphere) goes on along the line of
/// its poles towards the material and is meshed on that side; the cone sector is the rest of
/// an endless cone, which no polygon bounds, and is refused.
#[test]
fn topo_fixtures() {
    let topo = |n: &str| run_script(common::load(&format!("{n}.json")));
    let r = topo("cylinder_window");
    let m = mesh(&r, "f-window", &params()).unwrap();
    assert!(m.tris().len() > 100 && m.seeds().used > 50, "{} {:?}", m.tris().len(), m.seeds());
    let r = topo("plate_with_hole");
    let m = mesh(&r, "f-plate", &params()).unwrap();
    assert!(m.notes().is_empty(), "{:?}", m.notes());
    let f = face_ix(&r.body, "f-plate");
    assert_eq!(m.checks().boundary_segments, face_segments(&r, f).values().sum::<usize>());
    for lab in ["f-cap-bottom", "f-cap-top"] {
        let r = topo("capped_band");
        assert!(mesh(&r, lab, &params()).is_ok(), "{lab}");
    }
    let r = topo("capped_band");
    assert!(mesh(&r, "f-band", &params()).unwrap().notes().contains(&FaceNote::CutOpen { cuts: 1 }));
    let r = topo("sphere_meridian");
    let m = mesh(&r, "f-hemisphere", &params()).unwrap();
    let f = face_ix(&r.body, "f-hemisphere");
    assert_eq!(m.checks().boundary_segments, face_segments(&r, f).values().sum::<usize>());
    assert_eq!(m.checks().centroids_inside, m.tris().len());
    let r = topo("cone_apex_sector");
    assert_eq!(mesh(&r, "f-cone", &params()).unwrap_err().reason, FaceFailReason::Cut);
}

/// With the cone sector's face reversed, its material is the quarter sector inside the loop.
/// Every u at the apex is one point, so two seeds on one ruling and the apex would be a
/// triangle without area: a cone up to its apex has no seeds, and its triangles are the rulings'
/// fan.
#[test]
fn a_cone_is_a_fan_from_its_apex() {
    let mut script = common::load("cone_apex_sector.json");
    if let J::Obj(top) = &mut script {
        if let Some(J::Arr(faces)) = top.get_mut("faces") {
            if let Some(J::Obj(f)) = faces.first_mut() {
                f.insert("sense".into(), J::Str("reversed".into()));
            }
        }
    }
    let r = run_script(script);
    let m = mesh(&r, "f-cone", &params()).unwrap();
    assert_eq!((m.seeds().used, m.checks().orientations), (0, m.tris().len()));
    let f = face_ix(&r.body, "f-cone");
    assert_eq!(m.checks().boundary_segments, face_segments(&r, f).values().sum::<usize>());
}
