//! GEO.CAD.TESS.REFINE acceptance tests on `fixtures/geo/cad/tess/analytic_set/`. The dense check is written
//! on its own: closed-form distances and normals from the surface parameters of the fixtures, at 100 points
//! of each triangle that the refinement does not look at.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::J;
use fid_geo_cad::{
    derive_pcurves, mesh_face, refine_face, tessellate_edges, Body, EdgeTess, EdgeTessParams, FaceMesh, FaceMeshParams,
    Pcurves, RefineParams, RefineReport, Sense, ToleranceCause, VertexRef, DEFAULT_TOL_M,
};
use std::collections::BTreeMap;

const T: f64 = 1e-5;
const A: f64 = 0.2;

struct Run {
    script: J,
    body: Body,
    pc: Pcurves,
    et: EdgeTess,
}
fn run(name: &str, chordal: f64, angular: f64) -> Run {
    let script = common::load(&format!("../tess/analytic_set/{name}.json"));
    let body = common::builder(&script).build().unwrap();
    let pc = derive_pcurves(&body, DEFAULT_TOL_M).unwrap();
    let et = tessellate_edges(&body, &pc, &EdgeTessParams::new(chordal, angular).unwrap()).unwrap();
    Run { script, body, pc, et }
}
fn faces(r: &Run, chordal: f64) -> Vec<FaceMesh> {
    let params = FaceMeshParams::new(chordal).unwrap();
    let ix = (0..r.body.faces().len()).map(|i| r.body.faces()[i].id().clone());
    ix.map(|id| match r.body.lookup(&id) {
        Some(fid_geo_cad::EntityIx::Face(f)) => mesh_face(&r.body, &r.pc, &r.et, f, &params).unwrap(),
        other => panic!("{other:?}"),
    })
    .collect()
}

type V = [f64; 3];
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn unit(a: V) -> V {
    let n = dot(a, a).sqrt();
    a.map(|x| x / n)
}
/// The distance of a point from a surface of a fixture, and the normal of the surface there.
fn closed_form(surface: &J, p: V) -> (f64, V) {
    let z = unit(surface.get("axis").v3());
    let d = sub(p, surface.get("origin").v3());
    let h = dot(d, z);
    let radial = sub(d, z.map(|x| h * x));
    match surface.get("type").str() {
        "plane" => (h.abs(), z),
        "cylinder" => ((dot(radial, radial).sqrt() - surface.get("radius").f()).abs(), unit(radial)),
        "sphere" => ((dot(d, d).sqrt() - surface.get("radius").f()).abs(), unit(d)),
        t => panic!("no closed form for {t}"),
    }
}

/// The largest distance from the surface, at 100 points of each of these triangles, and the largest angle at
/// a corner.
fn dense(r: &Run, m: &FaceMesh, tris: &[[u64; 3]]) -> (f64, f64) {
    let entry = &r.script.get("faces").arr()[m.face_ix().index()];
    let surface = entry.get("surface");
    let sign = if r.body.face(m.face_ix()).unwrap().sense() == Sense::Reversed { -1. } else { 1. };
    let (mut far, mut turned) = (0_f64, 0_f64);
    for t in tris {
        let [a, b, c] = t.map(|v| m.places()[v as usize]);
        let n = unit(cross(sub(b, a), sub(c, a)));
        for i in 0..10 {
            for j in 0..10 {
                let (mut u, mut v) = ((f64::from(i) + 0.37) / 10., (f64::from(j) + 0.61) / 10.);
                if u + v > 1. {
                    (u, v) = (1. - u, 1. - v);
                }
                let p = [0, 1, 2].map(|k| a[k] + u * (b[k] - a[k]) + v * (c[k] - a[k]));
                far = far.max(closed_form(surface, p).0);
            }
        }
        for p in [a, b, c] {
            let (off, normal) = closed_form(surface, p);
            assert!(off < 1e-9, "a vertex is {off} m off");
            turned = turned.max((sign * dot(n, normal)).clamp(-1., 1.).acos());
        }
    }
    (far, turned)
}

/// The edges between two boundary points that only one triangle has.
fn border(m: &FaceMesh) -> Vec<[u64; 2]> {
    let mut count = BTreeMap::new();
    for t in m.tris() {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            *count.entry([a.min(b), a.max(b)]).or_insert(0) += 1;
        }
    }
    count.into_iter().filter(|(_, n)| *n == 1).map(|(e, _)| e).collect()
}

/// GEO.CAD.TESS.FACE does not mesh the other two of the set: the torus has two seams, and the plate has an edge
/// off its face.
const SET: [&str; 5] = ["cube", "cube_reversed", "sphere", "washer", "washer_reversed"];

#[test]
fn ac1_every_triangle_is_within_the_tolerances() {
    let mut all = 0;
    for name in SET {
        let r = run(name, T, A);
        for mut m in faces(&r, T) {
            let before = m.clone();
            let report: RefineReport =
                refine_face(&mut m, &r.body, RefineParams::new(T, A)).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(report.achieved_chordal_m <= T && report.achieved_angular_rad <= A);
            let (far, turned) = dense(&r, &m, m.tris());
            assert!(far <= 1.05 * T && turned <= A + 1e-9, "{name}: {far} {turned}");
            // The boundary is that of the mesh before, and every new point lies inside.
            assert_eq!(border(&m), border(&before), "{name}");
            assert_eq!(m.verts()[..before.verts().len()], before.verts()[..]);
            assert_eq!(m.verts().len() - before.verts().len(), report.inserted);
            let new = m.verts().iter().skip(before.verts().len());
            assert!(new.clone().all(|v| matches!(v, VertexRef::Interior { .. })));
            // Every point has a place in the mesh, and each triangle once.
            let used: std::collections::BTreeSet<u64> = m.tris().iter().flatten().copied().collect();
            assert_eq!(used.len(), m.verts().len());
            assert!(m.tris().windows(2).all(|w| w[0] < w[1]));
            all += m.tris().len();
        }
    }
    assert!(all > 1000);
}

#[test]
fn ac2_the_triangles_grow_with_the_inverse_of_the_tolerance() {
    let count = |t: f64| {
        let r = run("sphere", t, 1.);
        let mut n = 0;
        for mut m in faces(&r, t) {
            refine_face(&mut m, &r.body, RefineParams::new(t, 1.)).unwrap();
            n += m.tris().len();
        }
        n as f64
    };
    let ratio = count(1e-6) / count(1e-5);
    assert!((5. ..=15.).contains(&ratio), "{ratio}");
}

#[test]
fn ac3_a_coarse_boundary_is_reported_and_stays() {
    // Edges that are ten times as coarse as what the face has to meet.
    let r = run("washer", 10. * T, 1.);
    let (mut reported, mut inside) = (0, 0);
    for mut m in faces(&r, T) {
        let before = border(&m);
        if let Err(e) = refine_face(&mut m, &r.body, RefineParams::new(T, A)) {
            assert_eq!((e.face, e.cause), (m.face_ix(), ToleranceCause::Boundary));
            assert!(e.report.achieved_chordal_m > T, "{e}");
            reported += 1;
        }
        assert_eq!(border(&m), before);
        // What could be made better was: farther from the two rims than these are off, a triangle is within the
        // tolerance. (On the planes everything is.)
        let near = |v: &u64| {
            let z = m.verts()[*v as usize].uv()[1];
            !(10. * T..=0.01 - 10. * T).contains(&z)
        };
        let inner: Vec<_> = m.tris().iter().filter(|t| !t.iter().any(near)).copied().collect();
        inside += inner.len();
        assert!(dense(&r, &m, &inner).0 <= 1.05 * T);
    }
    assert!(inside > 100, "{inside}");
    assert_eq!(reported, 2, "the two cylinders; the planes are exact");
}

#[test]
fn limits_and_wrong_input_are_told() {
    let r = run("sphere", T, A);
    let mut m = faces(&r, T).remove(0);
    let first = m.clone();
    for (chordal, angular) in [(0., A), (T, f64::NAN), (-1., A), (f64::INFINITY, A)] {
        let e = refine_face(&mut m, &r.body, RefineParams::new(chordal, angular)).unwrap_err();
        assert_eq!(e.cause, ToleranceCause::Params);
    }
    let other = run("cube", T, A);
    assert_eq!(refine_face(&mut m, &other.body, RefineParams::new(T, A)).unwrap_err().cause, ToleranceCause::Surface);
    assert_eq!(m, first, "nothing was touched");
    let few = RefineParams { max_tris_face: m.tris().len() + 10, ..RefineParams::new(T / 100., A) };
    let e = refine_face(&mut m, &r.body, few).unwrap_err();
    assert_eq!(e.cause, ToleranceCause::Limit);
    assert!(m.tris().len() > first.tris().len() && m.tris().len() <= few.max_tris_face);
    assert!(e.to_string().starts_with("FaceTolerance: "));
}

/// The bits of the result, which must be the same on every system and in every run (AC-4).
#[test]
fn ac4_the_same_bits_everywhere() {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    let mut add = |x: u64| {
        for b in x.to_le_bytes() {
            hash = (hash ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    for name in SET {
        let r = run(name, T, A);
        for mut m in faces(&r, T) {
            refine_face(&mut m, &r.body, RefineParams::new(T, A)).unwrap();
            m.places().iter().flatten().for_each(|x| add(x.to_bits()));
            m.tris().iter().flatten().for_each(|v| add(*v));
        }
    }
    assert_eq!(hash, 0x05d8_b430_725a_f8bf, "{hash:#x}");
}
