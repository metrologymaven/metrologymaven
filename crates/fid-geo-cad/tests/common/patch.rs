//! One spline face with its natural boundary, or cut out of it by curves given in closed form.
#![allow(dead_code)]

use fid_geo_cad::{Body, BodyBuilder, CurveDef, Sense, SurfaceDef};
use fid_geo_nurbs::{NurbsCurve, NurbsCurveParts, NurbsSurface, NurbsSurfaceParts};

pub type P3 = [f64; 3];

/// Knots of a spline of `degree` with `n` control points, evenly spaced and clamped, over [0, 1].
pub fn knots(degree: usize, n: usize) -> Vec<f64> {
    let spans = n - degree;
    let inner = (0..=spans).map(|k| k as f64 / spans as f64);
    let ends = |x: f64| std::iter::repeat_n(x, degree);
    ends(0.0).chain(inner).chain(ends(1.0)).collect()
}

/// The places at which control points give a straight line that runs evenly.
pub fn greville(degree: usize, n: usize) -> Vec<f64> {
    let k = knots(degree, n);
    (0..n).map(|i| k[i + 1..=i + degree].iter().sum::<f64>() / degree as f64).collect()
}

pub struct Net {
    pub degree: [usize; 2],
    pub shape: [usize; 2],
    pub ctrl: Vec<P3>,
    pub weights: Option<Vec<f64>>,
}

impl Net {
    /// `at` gives the control point for the two places of [`greville`].
    pub fn of(degree: [usize; 2], shape: [usize; 2], at: impl Fn(f64, f64) -> P3) -> Net {
        let (us, vs) = (greville(degree[0], shape[0]), greville(degree[1], shape[1]));
        let ctrl = us.iter().flat_map(|&u| vs.iter().map(move |&v| (u, v))).map(|(u, v)| at(u, v)).collect();
        Net { degree, shape, ctrl, weights: None }
    }

    pub fn moved(&self, by: P3) -> Net {
        let ctrl = self.ctrl.iter().map(|p| [0, 1, 2].map(|k| p[k] + by[k])).collect();
        Net { ctrl, weights: self.weights.clone(), ..*self }
    }

    pub fn surface(&self) -> NurbsSurface {
        NurbsSurface::new(NurbsSurfaceParts {
            degree_u: self.degree[0],
            degree_v: self.degree[1],
            knots_u: knots(self.degree[0], self.shape[0]),
            knots_v: knots(self.degree[1], self.shape[1]),
            n_u: self.shape[0],
            n_v: self.shape[1],
            ctrl: self.ctrl.clone(),
            weights: self.weights.clone(),
            periodic_u: false,
            periodic_v: false,
        })
        .unwrap()
    }

    /// The face with the four edges of the net.
    pub fn body(&self) -> Body {
        let [n, m] = self.shape;
        let row = |i: usize| (0..m).map(|j| i * m + j).collect::<Vec<_>>();
        let col = |j: usize| (0..n).map(|i| i * m + j).collect::<Vec<_>>();
        let line = |degree: usize, ix: Vec<usize>| {
            NurbsCurve::new(NurbsCurveParts {
                degree,
                knots: knots(degree, ix.len()),
                ctrl: ix.iter().map(|&i| self.ctrl[i]).collect(),
                weights: self.weights.as_ref().map(|w| ix.iter().map(|&i| w[i]).collect()),
                periodic: false,
            })
            .unwrap()
        };
        let [p, q] = self.degree;
        let ends = [0, (n - 1) * m, n * m - 1, m - 1].map(|i| self.ctrl[i]);
        let edges = [
            (line(p, col(0)), 0, 1, Sense::Same),
            (line(q, row(n - 1)), 1, 2, Sense::Same),
            (line(p, col(m - 1)), 3, 2, Sense::Reversed),
            (line(q, row(0)), 0, 3, Sense::Reversed),
        ];
        let edges = edges.map(|(c, a, b, s)| (CurveDef::nurbs(c).unwrap(), a, b, [0.0, 1.0], s));
        face(self.surface(), &ends, edges.into())
    }
}

/// A face of `s` inside one loop: the curves with their first and last corner, range and sense.
pub fn face(s: NurbsSurface, corners: &[P3], edges: Vec<(CurveDef, usize, usize, [f64; 2], Sense)>) -> Body {
    let mut b = BodyBuilder::new(*b"one-spline-face.");
    let v: Vec<_> = corners.iter().map(|&p| b.add_vertex(p, None)).collect();
    let mut loops = Vec::new();
    for (c, from, to, range, sense) in edges {
        let e = b.add_edge(Some(c), v[from], v[to], range, None);
        loops.push(b.add_coedge(e, sense, None, None));
    }
    let l = b.add_loop(loops, true, None);
    let f = b.add_face(SurfaceDef::nurbs(s).unwrap(), Sense::Same, vec![l], None);
    b.add_shell(vec![f], false);
    b.build().unwrap()
}
