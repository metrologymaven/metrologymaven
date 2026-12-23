//! Bodies with one face that has no answer for any point.
#![allow(dead_code)]

use fid_geo_cad::{Body, BodyBuilder, EntityIx, FaceIx, SurfaceDef, SurfaceParams};
use fid_geo_nurbs::{NurbsSurface, NurbsSurfaceParts, Surface};

/// Farther than any edge may lie off its face.
const OFF: [f64; 3] = [0.6e-3, 0.64e-3, 0.48e-3];

fn moved(s: &SurfaceDef) -> SurfaceDef {
    let by = |p: [f64; 3]| [p[0] + OFF[0], p[1] + OFF[1], p[2] + OFF[2]];
    if let Some(n) = s.as_nurbs() {
        let ((n_u, n_v), of) = (n.shape(), |k: &[f64]| k.to_vec());
        return SurfaceDef::nurbs(
            NurbsSurface::new(NurbsSurfaceParts {
                degree_u: n.degree_u(),
                degree_v: n.degree_v(),
                knots_u: of(n.knots_u().as_slice()),
                knots_v: of(n.knots_v().as_slice()),
                n_u,
                n_v,
                ctrl: n.ctrl().iter().map(|&c| by(c)).collect(),
                weights: n.weights().map(of),
                periodic_u: n.periodic_u(),
                periodic_v: n.periodic_v(),
            })
            .unwrap(),
        )
        .unwrap();
    }
    let mut p = *s.params().unwrap();
    match &mut p {
        // Along the normal: across it a plane stays the same.
        SurfaceParams::Plane { frame } => {
            for (o, a) in frame.origin.iter_mut().zip(frame.axis) {
                *o += 1e-3 * a;
            }
        }
        SurfaceParams::Cylinder { frame, .. }
        | SurfaceParams::Cone { frame, .. }
        | SurfaceParams::Sphere { frame, .. }
        | SurfaceParams::Torus { frame, .. } => frame.origin = by(frame.origin),
    }
    SurfaceDef::analytic(p).unwrap()
}

/// `body` with the surface of face `blind` moved, its trimming curves left out, and its shells `closed` or not.
pub fn without_an_answer(body: &Body, blind: usize, closed: bool) -> Body {
    let mut b = BodyBuilder::new([3; 16]);
    for v in body.vertices() {
        b.add_vertex(v.point(), None);
    }
    for e in body.edges() {
        b.add_edge(e.curve().cloned(), e.start().index(), e.end().index(), e.param_range(), None);
    }
    for c in body.coedges() {
        let of = body.r#loop(c.r#loop()).unwrap().face().index();
        b.add_coedge(c.edge().index(), c.sense(), c.pcurve().filter(|_| of != blind).cloned(), None);
    }
    for l in body.loops() {
        b.add_loop(l.coedges().iter().map(|c| c.index()).collect(), l.outer(), None);
    }
    for (k, f) in body.faces().iter().enumerate() {
        let surface = if k == blind { moved(f.surface()) } else { f.surface().clone() };
        b.add_face(surface, f.sense(), f.loops().iter().map(|l| l.index()).collect(), None);
    }
    for s in body.shells() {
        b.add_shell(s.faces().iter().map(|f| f.index()).collect(), closed);
    }
    b.build().unwrap()
}

pub fn faces(body: &Body) -> Vec<FaceIx> {
    let ix = |f: &fid_geo_cad::Face| match body.lookup(f.id()) {
        Some(EntityIx::Face(f)) => f,
        x => panic!("{x:?}"),
    };
    body.faces().iter().map(ix).collect()
}
