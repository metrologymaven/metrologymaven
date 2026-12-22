//! A planar face with straight edges, for tests that need corners no solid here has.

use super::solids::{diff, len, metres, sc, Place};
use fid_geo_cad::{Body, BodyBuilder, CurveDef, CurveParams, Frame, Sense, SurfaceDef, SurfaceParams};

/// An open planar face with straight edges through `pts` (mm).
pub fn outline(pts: &[[f64; 2]], at: Place) -> Body {
    slit_outline(pts, &(0..pts.len()).collect::<Vec<_>>(), at)
}

/// The same through the vertices `pts` in the order `path`; a side run both ways is one edge.
pub fn slit_outline(pts: &[[f64; 2]], path: &[usize], at: Place) -> Body {
    let mut b = BodyBuilder::new(*b"valid-placed-tst");
    let flat = |p: [f64; 2]| [p[0], p[1], 0.0];
    let vs: Vec<usize> = pts.iter().map(|&p| b.add_vertex(metres(at.point(flat(p))), None)).collect();
    let (mut uses, mut edges) = (Vec::new(), Vec::new());
    for k in 0..path.len() {
        let (i, j) = (path[k], path[(k + 1) % path.len()]);
        if let Some(&(_, _, e)) = edges.iter().find(|x: &&(usize, usize, usize)| (x.0, x.1) == (j, i)) {
            uses.push(b.add_coedge(e, Sense::Reversed, None, None));
            continue;
        }
        let d = diff(flat(pts[j]), flat(pts[i]));
        let frame = Frame {
            origin: metres(at.point(flat(pts[i]))),
            axis: at.dir([0.0, 0.0, 1.0]),
            ref_dir: at.dir(sc(d, 1.0 / len(d))),
        };
        let c = CurveDef::analytic(CurveParams::Line { frame }).unwrap();
        let e = b.add_edge(Some(c), vs[i], vs[j], [0.0, len(d) / 1000.0], None);
        edges.push((i, j, e));
        uses.push(b.add_coedge(e, Sense::Same, None, None));
    }
    let l = b.add_loop(uses, true, None);
    let frame = Frame { origin: at.point([0.0; 3]), axis: at.dir([0.0, 0.0, 1.0]), ref_dir: at.dir([1.0, 0.0, 0.0]) };
    let s = SurfaceDef::analytic(SurfaceParams::Plane { frame: Frame { origin: metres(frame.origin), ..frame } });
    let f = b.add_face(s.unwrap(), Sense::Same, vec![l], None);
    b.add_shell(vec![f], false);
    b.build().unwrap()
}
