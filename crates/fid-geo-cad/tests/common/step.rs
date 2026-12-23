//! The bodies of `fixtures/geo/cad/topo/step/`, as written and placed elsewhere. The includer has
//! `mod common` and `mod solids`.

#![allow(dead_code)]

use fid_geo_cad::{Body, BodyBuilder, CurveDef, CurveParams, Frame, SurfaceDef, SurfaceParams};
use fid_geo_nurbs::{NurbsCurve, NurbsSurface};

use super::common::{builder, curve, load, pcurve, sense, surface, unhex, DIR, J};
use super::solids::Place;

/// The names of all parts, sorted.
pub fn names() -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(format!("{DIR}step"))
        .unwrap()
        .filter_map(|e| Some(e.unwrap().file_name().to_str()?.strip_suffix(".json")?.to_string()))
        .collect();
    out.sort();
    assert_eq!(out.len(), 63);
    out
}

pub fn script(name: &str) -> J {
    load(&format!("step/{name}.json"))
}

/// The part exactly as the file has it.
pub fn as_written(s: &J) -> Body {
    builder(s).build().unwrap()
}

/// The part at `at` (whose shift is in millimetres).
pub fn placed(s: &J, at: &Place) -> Body {
    let point = |p: [f64; 3]| {
        let (d, t) = (at.dir(p), at.t.map(|x| x / 1000.0));
        [d[0] + t[0], d[1] + t[1], d[2] + t[2]]
    };
    let turn = |f: &mut Frame| {
        *f = Frame { origin: point(f.origin), axis: at.dir(f.axis), ref_dir: at.dir(f.ref_dir) };
    };
    let curved = |c: CurveDef| {
        if let Some(n) = c.as_nurbs() {
            let mut n = n.clone().into_parts();
            n.ctrl.iter_mut().for_each(|p| *p = point(*p));
            return CurveDef::nurbs(NurbsCurve::new(n).unwrap()).unwrap();
        }
        let mut p = *c.params().unwrap();
        match &mut p {
            CurveParams::Line { frame } | CurveParams::Circle { frame, .. } | CurveParams::Ellipse { frame, .. } => {
                turn(frame);
            }
        }
        CurveDef::analytic(p).unwrap()
    };
    let faced = |s: SurfaceDef| {
        if let Some(n) = s.as_nurbs() {
            let mut n = n.clone().into_parts();
            n.ctrl.iter_mut().for_each(|p| *p = point(*p));
            return SurfaceDef::nurbs(NurbsSurface::new(n).unwrap()).unwrap();
        }
        let mut p = *s.params().unwrap();
        match &mut p {
            SurfaceParams::Plane { frame }
            | SurfaceParams::Cylinder { frame, .. }
            | SurfaceParams::Cone { frame, .. }
            | SurfaceParams::Sphere { frame, .. }
            | SurfaceParams::Torus { frame, .. } => turn(frame),
        }
        SurfaceDef::analytic(p).unwrap()
    };
    let ixs = |j: &J| j.arr().iter().map(J::u).collect::<Vec<_>>();
    let mut b = BodyBuilder::new(unhex(s.get("body_id").str()).try_into().unwrap());
    for v in s.get("vertices").arr() {
        b.add_vertex(point(v.get("point").v3()), None);
    }
    for e in s.get("edges").arr() {
        let c = curve(e.get("curve")).map(curved);
        b.add_edge(c, e.get("start").u(), e.get("end").u(), e.get("range").v2(), None);
    }
    for c in s.get("coedges").arr() {
        b.add_coedge(c.get("edge").u(), sense(c.get("sense")), pcurve(c.get("pcurve")), None);
    }
    for l in s.get("loops").arr() {
        b.add_loop(ixs(l.get("coedges")), l.get("outer").bool(), None);
    }
    for f in s.get("faces").arr() {
        b.add_face(faced(surface(f.get("surface"))), sense(f.get("sense")), ixs(f.get("loops")), None);
    }
    for sh in s.get("shells").arr() {
        b.add_shell(ixs(sh.get("faces")), sh.get("closed").bool());
    }
    b.build().unwrap()
}
