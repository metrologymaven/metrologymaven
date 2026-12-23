//! GEO.CAD.TESS.BODY acceptance tests on `fixtures/geo/cad/tess/`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use fid_geo_cad::{tessellate, Body, FaceFailReason, FaceProblem, TessError, TessTolerance, Tessellation, TopologyId};
use fid_geo_types::FrameRef;
use std::sync::atomic::AtomicBool;

const T: f64 = 1e-5;
const A: f64 = 0.2;
/// The bodies of the analytic set that GEO.CAD.TESS.FACE can mesh whole.
const SET: [&str; 5] = ["cube", "cube_reversed", "sphere", "washer", "washer_reversed"];

fn body(name: &str) -> Body {
    common::builder(&common::load(&format!("../tess/{name}.json"))).build().unwrap()
}
fn mesh(body: &Body, threads: usize) -> Tessellation {
    let frame = FrameRef::from_bytes([7; 16]);
    tessellate(body, frame, TessTolerance::new(T, A), threads, &AtomicBool::new(false)).unwrap()
}
fn label(id: &TopologyId) -> &str {
    match id {
        TopologyId::Imported(label) => label.as_str(),
        TopologyId::Derived(_) => panic!("{id:?}"),
    }
}
/// The volume inside a mesh, from its triangles.
fn volume(t: &Tessellation) -> f64 {
    let at = |v: u64| t.mesh.vertex(v).unwrap();
    let six = |[a, b, c]: [[f64; 3]; 3]| {
        a[0] * (b[1] * c[2] - b[2] * c[1]) + a[1] * (b[2] * c[0] - b[0] * c[2]) + a[2] * (b[0] * c[1] - b[1] * c[0])
    };
    t.mesh.triangles().map(|x| six(x.map(at))).sum::<f64>() / 6.
}

#[test]
fn ac1_a_sound_body_gives_a_closed_mesh_with_the_face_of_each_triangle() {
    let pi = std::f64::consts::PI;
    let washer = pi * (0.02_f64.powi(2) - 0.008_f64.powi(2)) * 0.01;
    for (name, inside) in [("cube", 0.02_f64.powi(3)), ("washer", washer)] {
        let t = mesh(&body(&format!("analytic_set/{name}")), 2);
        assert!((volume(&t) - inside).abs() < 2e-3 * inside, "{name}: {} {inside}", volume(&t));
    }
    for name in SET {
        let b = body(&format!("analytic_set/{name}"));
        let t = mesh(&b, 3);
        let facts = t.mesh.facts();
        assert!(facts.closed && facts.oriented, "{name}: {facts:?}");
        assert_eq!((facts.boundary_edges, facts.degenerate, facts.components), (0, 0, 1), "{name}");
        assert!(t.failed_faces.is_empty() && t.coarse_faces.is_empty(), "{name}: {:?}", t.coarse_faces);
        assert!(t.achieved_chordal_m <= T && t.achieved_angular_rad <= A);
        assert_eq!(t.face_of_triangle.len() as u64, t.mesh.triangle_count());
        let count = t.mesh.triangle_count();
        assert!((0..count).all(|i| t.face(i).is_some()) && t.face(count).is_none());
        // Every face of the body has triangles, in the order of the IDs.
        let mut seen = t.face_of_triangle.clone();
        assert!(seen.is_sorted() && t.faces.is_sorted());
        seen.dedup();
        assert_eq!(seen.len(), b.faces().len(), "{name}");
    }
}

/// The digests are pinned, so every system that runs this has the same bytes.
#[test]
fn ac2_the_threads_change_nothing() {
    let mut all = String::new();
    for name in SET {
        let b = body(&format!("analytic_set/{name}"));
        let one = mesh(&b, 1);
        for threads in [0, 2, 8, 64] {
            assert_eq!(mesh(&b, threads), one, "{name} {threads}");
        }
        let digest: fid_types::Digest = fid_geo_types::digest_mesh(&one.mesh).into();
        all.push_str(&format!("{name} {digest}\n"));
    }
    let pinned = "\
cube sha256:a78e1505842f217d41de1161161a03bfdadf8cb8d2c4b6a48c15de8d19aadc73
cube_reversed sha256:a78e1505842f217d41de1161161a03bfdadf8cb8d2c4b6a48c15de8d19aadc73
sphere sha256:a84eb450d9881ce94aa53f02df8ddb62e702a9f5751395a97343204793420225
washer sha256:d0995c9df1818c9a86b0963466288c381f23ae49a4fcd95a97987aada15aff59
washer_reversed sha256:d0995c9df1818c9a86b0963466288c381f23ae49a4fcd95a97987aada15aff59
";
    assert_eq!(all, pinned);
}

#[test]
fn ac3_a_bad_face_is_left_out_and_named() {
    let t = mesh(&body("one_bad_face"), 2);
    let [bad] = &t.failed_faces[..] else { panic!("{:?}", t.failed_faces) };
    assert_eq!(label(&bad.face), "f-zlo");
    assert_eq!(bad.problem, FaceProblem::Failed(FaceFailReason::SelfIntersectingBoundary));
    let facts = t.mesh.facts();
    assert!(!facts.closed && facts.oriented && facts.boundary_edges == 4, "{facts:?}");
    let mut faces: Vec<_> = (0..t.mesh.triangle_count()).map(|i| label(t.face(i).unwrap()).to_string()).collect();
    faces.dedup();
    assert_eq!(faces, ["f-xhi", "f-xlo", "f-yhi", "f-ylo", "f-zhi"]);
    // No point is left of the face that is missing.
    let used: std::collections::BTreeSet<u64> = t.mesh.triangles().flatten().collect();
    assert_eq!(used.len() as u64, t.mesh.vertex_count());
}

#[test]
fn ac4_tolerances_limits_and_a_stop_are_errors() {
    let b = body("analytic_set/sphere");
    let frame = FrameRef::from_bytes([0; 16]);
    let run = |t: TessTolerance, stop: bool| tessellate(&b, frame, t, 2, &AtomicBool::new(stop)).unwrap_err();
    for (chordal, angular) in [(0., A), (1e-8, A), (0.2, A), (f64::NAN, A), (T, 0.001), (T, 1.1), (T, f64::NAN)] {
        assert_eq!(run(TessTolerance::new(chordal, angular), false), TessError::BadTolerance, "{chordal} {angular}");
    }
    let few = TessTolerance { max_tris_body: 100, ..TessTolerance::new(T, A) };
    assert_eq!(run(few, false), TessError::TooManyTriangles { limit: 100 });
    assert_eq!(run(TessTolerance::new(T, A), true).code(), "Cancelled");
    // A bound for a face makes it coarse and does not take it away.
    let small = TessTolerance { max_tris_face: 1000, ..TessTolerance::new(1e-6, A) };
    let t = tessellate(&b, frame, small, 1, &AtomicBool::new(false)).unwrap();
    assert!(matches!(t.coarse_faces[..], [_]) && t.mesh.triangle_count() > 0, "{:?}", t.coarse_faces);
    assert!(t.mesh.facts().closed);
}

/// A ring with a wall that is thinner than the chordal tolerance: at the chords of the tolerance its two circles
/// would cross. Its edges are sampled more closely, and it keeps all of its faces.
#[test]
fn a_thin_ring_keeps_its_faces() {
    let text = std::fs::read_to_string("../../fixtures/geo/cad/tess/analytic_set/washer.json").unwrap();
    for wall in [1e-3, 1e-4, 2e-5, 2e-6] {
        let inner = format!("{}", 0.02 - wall);
        let ring = text.replace(" 0.008", &format!(" {inner}"));
        let b = common::builder(&common::parsed(ring.as_bytes())).build().unwrap();
        for chordal in [1e-3, 1e-4, 1e-5] {
            let tolerance = TessTolerance::new(chordal, 1.0);
            let t = tessellate(&b, FrameRef::from_bytes([7; 16]), tolerance, 2, &AtomicBool::new(false)).unwrap();
            assert!(t.is_closed() && t.failed_faces.is_empty(), "{wall} {chordal}: {:?}", t.failed_faces);
            assert!(
                t.achieved_chordal_m <= chordal && t.coarse_faces.is_empty(),
                "{wall} {chordal}: {:?}",
                t.coarse_faces
            );
            let want = std::f64::consts::PI * (0.02_f64.powi(2) - (0.02_f64 - wall).powi(2)) * 0.01;
            assert!((volume(&t) - want).abs() < 0.3 * want, "{wall} {chordal}: {} {want}", volume(&t));
        }
    }
}
