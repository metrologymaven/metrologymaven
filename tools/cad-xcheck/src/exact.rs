//! Reference evaluators, written from the definitions and run in double-double: placed quadrics
//! and tori, and rational B-splines by the Cox-de Boor recursion. Neither kernel's code is used.

use crate::{
    dd::{cross, dd3, dot, norm, sub, Dd, Real, V},
    parts::{Place, P3},
};

impl Place {
    /// Local to world, exact up to double-double rounding (the rotation is rational).
    pub fn point_dd(&self, l: V<Dd>) -> V<Dd> {
        let d = self.dir_dd(l);
        [Dd::of(self.t[0]) + d[0], Dd::of(self.t[1]) + d[1], Dd::of(self.t[2]) + d[2]]
    }
    pub fn dir_dd(&self, l: V<Dd>) -> V<Dd> {
        self.rows.map(|r| dot(dd3(r), l) / Dd::of(self.den))
    }
    pub fn local_dd(&self, p: P3) -> V<Dd> {
        let q = sub(dd3(p), dd3(self.t));
        [0, 1, 2].map(|k| dot(dd3([self.rows[0][k], self.rows[1][k], self.rows[2][k]]), q) / Dd::of(self.den))
    }
}

/// Analytic surfaces in a part's own frame, mm. Cone: radius at 0 and half angle, `v` along the axis.
#[derive(Debug, Clone, Copy)]
pub enum Quadric {
    Plane,
    Cylinder(f64),
    Cone(f64, f64),
    Sphere(f64),
    Torus(f64, f64),
}

impl Quadric {
    pub fn name(&self) -> &'static str {
        match self {
            Quadric::Plane => "plane",
            Quadric::Cylinder(_) => "cylinder",
            Quadric::Cone(..) => "cone",
            Quadric::Sphere(_) => "sphere",
            Quadric::Torus(..) => "torus",
        }
    }

    /// Point and unit normal (`S_u x S_v`), local. `None` for the normal at an apex.
    pub fn eval(&self, u: f64, v: f64) -> (V<Dd>, Option<V<Dd>>) {
        let (s, c) = Dd::of(u).sin_cos();
        let z0 = Dd::ZERO;
        match *self {
            Quadric::Plane => ([Dd::of(u), Dd::of(v), z0], Some([z0, z0, Dd::of(1.0)])),
            Quadric::Cylinder(r) => ([Dd::of(r) * c, Dd::of(r) * s, Dd::of(v)], Some([c, s, z0])),
            Quadric::Cone(r, a) => {
                let (sa, ca) = Dd::of(a).sin_cos();
                let rho = Dd::of(r) + Dd::of(v) * sa / ca;
                let n = [ca * c, ca * s, -sa];
                let n = if rho.f() > 0.0 { Some(n) } else { (rho.f() < 0.0).then(|| n.map(|x| -x)) };
                ([rho * c, rho * s, Dd::of(v)], n)
            }
            Quadric::Sphere(r) => {
                let (sv, cv) = Dd::of(v).sin_cos();
                let n = [cv * c, cv * s, sv];
                (n.map(|x| Dd::of(r) * x), Some(n))
            }
            Quadric::Torus(m, r) => {
                let (sv, cv) = Dd::of(v).sin_cos();
                let rho = Dd::of(m) + Dd::of(r) * cv;
                ([rho * c, rho * s, Dd::of(r) * sv], Some([cv * c, cv * s, sv]))
            }
        }
    }

    /// Distance from a local point to the whole (untrimmed) surface, both nappes of a cone.
    pub fn distance(&self, l: V<Dd>) -> f64 {
        let rho = (l[0] * l[0] + l[1] * l[1]).sqrt();
        match *self {
            Quadric::Plane => l[2].abs().f(),
            Quadric::Cylinder(r) => (rho - Dd::of(r)).abs().f(),
            Quadric::Cone(r, a) => {
                let (sa, ca) = Dd::of(a).sin_cos();
                let to = |rho: Dd| ((rho - Dd::of(r)) * ca - l[2] * sa).abs().f();
                to(rho).min(to(-rho))
            }
            Quadric::Sphere(r) => (norm(l) - Dd::of(r)).abs().f(),
            Quadric::Torus(m, r) => {
                let d = rho - Dd::of(m);
                ((d * d + l[2] * l[2]).sqrt() - Dd::of(r)).abs().f()
            }
        }
    }
}

/// A clamped B-spline, rational when it has weights. Coordinates in mm.
#[derive(Debug, Clone)]
pub struct Spline {
    pub name: &'static str,
    pub degree: usize,
    pub knots: Vec<f64>,
    pub ctrl: Vec<P3>,
    pub weights: Option<Vec<f64>>,
}

#[derive(Debug, Clone)]
pub struct Patch {
    pub name: &'static str,
    pub degree: [usize; 2],
    pub knots: [Vec<f64>; 2],
    pub n: [usize; 2],
    /// Row-major, `v` fastest.
    pub ctrl: Vec<P3>,
    pub weights: Option<Vec<f64>>,
}

/// The span holding `t`, and its `degree + 1` basis functions extended as polynomials to `x`.
fn basis<T: Real>(p: usize, knots: &[f64], n: usize, t: f64, x: T) -> (usize, Vec<T>) {
    let mut span = p;
    while span + 1 < n && t >= knots[span + 1] {
        span += 1;
    }
    let mut b = vec![T::of(1.0)];
    for k in 1..=p {
        let mut next = vec![T::of(0.0); k + 1];
        for (j, &w) in b.iter().enumerate() {
            let i = span + 1 + j;
            let (lo, hi) = (T::of(knots[i - k]), T::of(knots[i]));
            let a = (x - lo) / (hi - lo);
            next[j] = next[j] + w * (T::of(1.0) - a);
            next[j + 1] = next[j + 1] + w * a;
        }
        b = next;
    }
    (span - p, b)
}

fn blend<T: Real>(terms: impl Iterator<Item = (T, P3, f64)>) -> V<T> {
    let mut num = [T::of(0.0); 3];
    let mut den = T::of(0.0);
    for (b, p, w) in terms {
        let bw = b * T::of(w);
        den = den + bw;
        for k in 0..3 {
            num[k] = num[k] + bw * T::of(p[k]);
        }
    }
    num.map(|x| x / den)
}

impl Spline {
    pub fn domain(&self) -> [f64; 2] {
        [self.knots[self.degree], self.knots[self.ctrl.len()]]
    }
    pub fn at<T: Real>(&self, t: f64, x: T) -> V<T> {
        let (first, b) = basis(self.degree, &self.knots, self.ctrl.len(), t, x);
        let w = |i: usize| self.weights.as_ref().map_or(1.0, |w| w[i]);
        blend(b.iter().enumerate().map(|(j, &b)| (b, self.ctrl[first + j], w(first + j))))
    }
    /// The global minimum distance: every local minimum of a dense sampling, refined.
    pub fn distance(&self, p: P3) -> f64 {
        let [lo, hi] = self.domain();
        let n = 600;
        let par = |i: usize| lo + (hi - lo) * i as f64 / n as f64;
        let d: Vec<f64> = (0..=n).map(|i| sq(self.at(par(i), par(i)), p)).collect();
        let mut best = f64::INFINITY;
        for i in 0..=n {
            if (i > 0 && d[i - 1] < d[i]) || (i < n && d[i + 1] < d[i]) || d[i].sqrt() > best + 2.0 {
                continue;
            }
            let f = |t: f64| sq_dd(self.at(t, Dd::of(t)), p);
            let (_, m) = golden(par(i.saturating_sub(1)), par((i + 1).min(n)), &f);
            best = best.min(m.sqrt().f());
        }
        best
    }
}

impl Patch {
    pub fn domain(&self) -> [[f64; 2]; 2] {
        [0, 1].map(|k| [self.knots[k][self.degree[k]], self.knots[k][self.n[k]]])
    }
    pub fn at<T: Real>(&self, t: [f64; 2], x: [T; 2]) -> V<T> {
        let (fu, bu) = basis(self.degree[0], &self.knots[0], self.n[0], t[0], x[0]);
        let (fv, bv) = basis(self.degree[1], &self.knots[1], self.n[1], t[1], x[1]);
        let terms = bu.iter().enumerate().flat_map(|(i, &a)| {
            let bv = &bv;
            bv.iter().enumerate().map(move |(j, &b)| {
                let k = (fu + i) * self.n[1] + fv + j;
                (a * b, self.ctrl[k], self.weights.as_ref().map_or(1.0, |w| w[k]))
            })
        });
        blend(terms)
    }
    /// Unit `S_u x S_v` by central differences in double-double (error about 1e-16 relative),
    /// `None` where it vanishes.
    pub fn normal(&self, u: f64, v: f64) -> Option<P3> {
        let h = Dd::of(1e-9);
        let (du, dv) = (Dd::of(u), Dd::of(v));
        let a = sub(self.at([u, v], [du + h, dv]), self.at([u, v], [du - h, dv]));
        let b = sub(self.at([u, v], [du, dv + h]), self.at([u, v], [du, dv - h]));
        let n = cross(a, b);
        let l = norm(n);
        // 1e-9 steps on mm-sized derivatives: a regular point gives about 1e-16.
        (l.f() > 1e-24).then(|| n.map(|x| (x / l).f()))
    }
    pub fn distance(&self, p: P3) -> f64 {
        let [[u0, u1], [v0, v1]] = self.domain();
        let n = 48usize;
        let pu = |i: usize| u0 + (u1 - u0) * i as f64 / n as f64;
        let pv = |i: usize| v0 + (v1 - v0) * i as f64 / n as f64;
        let d: Vec<Vec<f64>> =
            (0..=n).map(|i| (0..=n).map(|j| sq(self.at([pu(i), pv(j)], [pu(i), pv(j)]), p)).collect()).collect();
        let around = |i: usize| i.saturating_sub(1)..=(i + 1).min(n);
        // Seeds by distance, then by the sum over their neighbours: a collapsed side ties along its
        // whole length, and the way down from it starts at the tied seed with the lowest neighbours.
        let mut seeds: Vec<(f64, f64, usize, usize)> = Vec::new();
        for i in 0..=n {
            for j in 0..=n {
                if around(i).all(|a| around(j).all(|b| d[a][b] >= d[i][j] * (1.0 - 1e-14))) {
                    let near: Vec<f64> =
                        around(i).flat_map(|a| around(j).map(move |b| (a, b))).map(|(a, b)| d[a][b]).collect();
                    seeds.push((d[i][j].sqrt(), near.iter().sum::<f64>() / near.len() as f64, i, j));
                }
            }
        }
        seeds.sort_by(|a, b| if (a.0 - b.0).abs() < 1e-9 { a.1.total_cmp(&b.1) } else { a.0.total_cmp(&b.0) });
        let mut best = f64::INFINITY;
        for &(s, _, i, j) in seeds.iter().take(8) {
            if s > best + 3.0 {
                break;
            }
            // A curved valley can leave the seed's cells, so the window follows the minimum until
            // it is inside the window or on the patch's border.
            let (hu, hv) = ((u1 - u0) / n as f64, (v1 - v0) / n as f64);
            let (mut u, mut v) = (pu(i), pv(j));
            for _ in 0..60 {
                let (ulo, uhi) = ((u - hu).max(u0), (u + hu).min(u1));
                let (vlo, vhi) = ((v - hv).max(v0), (v + hv).min(v1));
                let along = |u: f64| golden(vlo, vhi, &|v| sq_dd(self.at([u, v], [Dd::of(u), Dd::of(v)]), p));
                let (x, m) = golden(ulo, uhi, &|u| along(u).1);
                let y = along(x).0;
                best = best.min(m.sqrt().f());
                let stuck = |x: f64, lo: f64, hi: f64, a: f64, b: f64| {
                    let e = 1e-6 * (hi - lo);
                    (x - lo < e && lo > a) || (hi - x < e && hi < b)
                };
                (u, v) = (x, y);
                if !stuck(x, ulo, uhi, u0, u1) && !stuck(y, vlo, vhi, v0, v1) {
                    break;
                }
            }
        }
        best
    }
}

fn sq(a: P3, b: P3) -> f64 {
    let d = sub(a, b);
    dot(d, d)
}

fn sq_dd(a: V<Dd>, b: P3) -> Dd {
    let d = sub(a, dd3(b));
    dot(d, d)
}

/// Golden-section search, ends included: 44 steps shrink the bracket by 6e-10.
fn golden(mut a: f64, mut b: f64, f: &dyn Fn(f64) -> Dd) -> (f64, Dd) {
    let g = 0.5 * (5.0f64.sqrt() - 1.0);
    let ends = [(a, f(a)), (b, f(b))];
    let (mut x, mut y) = (b - g * (b - a), a + g * (b - a));
    let (mut fx, mut fy) = (f(x), f(y));
    let less = |p: Dd, q: Dd| (p - q).f() < 0.0;
    for _ in 0..44 {
        if less(fx, fy) {
            (b, y, fy) = (y, x, fx);
            x = b - g * (b - a);
            fx = f(x);
        } else {
            (a, x, fx) = (x, y, fy);
            y = a + g * (b - a);
            fy = f(y);
        }
    }
    let mut best = if less(fx, fy) { (x, fx) } else { (y, fy) };
    for e in ends {
        if less(e.1, best.1) {
            best = e;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A rational quadratic quarter circle: the evaluator and both minimisers against the circle.
    #[test]
    fn quarter_circle_and_its_extrusion() {
        let w = Dd::of(0.5).sqrt().f();
        let k = vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        let arc = [[5.0, 0.0, 0.0], [5.0, 5.0, 0.0], [0.0, 5.0, 0.0]];
        let c = Spline { name: "", degree: 2, knots: k.clone(), ctrl: arc.to_vec(), weights: Some(vec![1.0, w, 1.0]) };
        for i in 0..=10 {
            let t = f64::from(i) / 10.0;
            assert!((norm(c.at(t, Dd::of(t))).f() - 5.0).abs() < 1e-14);
        }
        assert!((c.distance([3.0, 4.0, 12.0]) - 12.0).abs() < 1e-13);
        assert!((c.distance([6.0, 8.0, 0.0]) - 5.0).abs() < 1e-13);
        let ctrl = arc.iter().flat_map(|p| [*p, [p[0], p[1], 7.0]]).collect();
        let s = Patch {
            name: "",
            degree: [2, 1],
            knots: [k, vec![0.0, 0.0, 1.0, 1.0]],
            n: [3, 2],
            ctrl,
            weights: Some(vec![1.0, 1.0, w, w, 1.0, 1.0]),
        };
        assert!((s.distance([6.0, 8.0, 3.0]) - 5.0).abs() < 1e-13);
        assert!((s.distance([3.0, 4.0, 9.0]) - 2.0).abs() < 1e-13);
        let q = s.at([0.3, 0.5], [0.3, 0.5]);
        let n = s.normal(0.3, 0.5).unwrap_or_default();
        assert!((n[0] - q[0] / 5.0).abs() + (n[1] - q[1] / 5.0).abs() + n[2].abs() < 1e-14);
    }
}
