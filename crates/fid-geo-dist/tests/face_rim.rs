//! GEO.DIST.FACE.ONE: the distance to a face whose rim is one spline that bends. The expected distances are those to a
//! polygon and in closed form.
#![allow(clippy::unwrap_used, clippy::panic)]

use fid_geo_cad::{BodyBuilder, CurveDef, EntityIx, Frame, Sense, SurfaceDef, SurfaceParams};
use fid_geo_dist::{FaceSetTarget, ProjectionOptions};
use fid_geo_nurbs::{NurbsCurve, NurbsCurveParts};
use fid_geo_types::FrameRef;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

fn to_segment(p: [f64; 3], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (d, v) = ([b[0] - a[0], b[1] - a[1]], [p[0] - a[0], p[1] - a[1]]);
    let t = ((v[0] * d[0] + v[1] * d[1]) / (d[0] * d[0] + d[1] * d[1])).clamp(0.0, 1.0);
    (v[0] - t * d[0]).hypot(v[1] - t * d[1]).hypot(p[2])
}

/// Beside a notch of the rim two of its sides are about equally near, much nearer to each other than the search
/// steps along the rim.
#[test]
fn a_rim_with_a_notch() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for (deep, degree) in [(1e-4, 1), (1e-3, 2), (1e-2, 1), (1e-2, 3), (0.04, 2)] {
        // A square with a notch at the origin, 100 mm wide.
        let corners = [[0.0, 0.0], [-0.05, deep], [-0.05, -0.1], [0.05, -0.1], [0.05, deep], [0.0, 0.0]];
        let mut ctrl = vec![[0.0; 3]];
        // The rim starts in the middle of a side, so that the notch is no end of it.
        let around: Vec<[f64; 2]> =
            [vec![[0.0, -0.1]], corners[3..5].to_vec(), corners[..3].to_vec(), vec![[0.0, -0.1]]].concat();
        ctrl[0] = [0.0, -0.1, 0.0];
        for w in around.windows(2) {
            for k in 1..=degree {
                let t = k as f64 / degree as f64;
                let at = |i: usize| if k == degree { w[1][i] } else { w[0][i] + t * (w[1][i] - w[0][i]) };
                ctrl.push([at(0), at(1), 0.0]);
            }
        }
        let sides = around.len() - 1;
        let mut knots = vec![0.0];
        (0..=sides).for_each(|k| knots.extend(vec![k as f64; degree]));
        knots.push(sides as f64);
        let curve = NurbsCurve::new(NurbsCurveParts { degree, knots, ctrl, weights: None, periodic: false }).unwrap();
        let mut b = BodyBuilder::new([4; 16]);
        let v = b.add_vertex([0.0, -0.1, 0.0], None);
        let e = b.add_edge(Some(CurveDef::nurbs(curve).unwrap()), v, v, [0.0, sides as f64], None);
        let c = b.add_coedge(e, Sense::Same, None, None);
        let l = b.add_loop(vec![c], true, None);
        let frame = Frame { origin: [0.0; 3], axis: [0.0, 0.0, 1.0], ref_dir: [1.0, 0.0, 0.0] };
        let plane = SurfaceDef::analytic(SurfaceParams::Plane { frame }).unwrap();
        let f = b.add_face(plane, Sense::Same, vec![l], None);
        b.add_shell(vec![f], false);
        let body = b.build().unwrap();
        let Some(EntityIx::Face(face)) = body.lookup(body.faces()[0].id()) else { panic!() };
        let set = FaceSetTarget::new(&body, FrameRef::from_bytes([1; 16]), &[face]).unwrap();
        let slope = deep / 0.05;
        for _ in 0..500 {
            // Outside, over the notch.
            let far = 1e-5 * 1e3f64.powf(rng.next());
            let x = far * 0.2 * (2.0 * rng.next() - 1.0);
            let p = [x, x.abs() * slope + far, 1e-3 * rng.next()];
            let truth = corners.windows(2).map(|w| to_segment(p, w[0], w[1])).fold(f64::INFINITY, f64::min);
            let (_, hit) = set.closest(p, &ProjectionOptions::default()).unwrap().unwrap();
            let off = (hit.distance - truth).abs();
            assert!(off < 1e-12, "{deep} {degree} {p:?}: {:e}, not {truth:e}, by {off:e}", hit.distance);
        }
    }
}
