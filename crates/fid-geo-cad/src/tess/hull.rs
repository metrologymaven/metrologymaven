//! A bound on how far a spline surface lies from the triangles that stand for it, for rule 9 of
//! [`super::face`] and rule 1 of [`super::refine`].
//!
//! Over a cell `[u0, u1] x [v0, v1]` inside one knot span the surface is a Bezier patch. Its
//! coefficients are the values of the polar form at `u0` and `u1` repeated: de Boor's recursion with
//! another parameter at each level. All its factors are in `[0, 1]`, so the coefficients are means of
//! the control points. With positive weights the patch lies in the hull of its coefficients, and
//! its height over a plane is at most the largest height of one of them. The corner coefficients
//! are points of the surface.
//!
//! The part of the surface that a triangle stands for is `S` over the triangle's part of the
//! chart. That part is covered by cells, one for each knot span it meets. A cell whose bound is not
//! near enough to a height known to be reached is cut in four, up to [`DEPTH`] times; cells apart
//! from the triangle do not count. No detail can be missed: the control points show all of them.

use super::face::{abs, cross, dot3, norm3, sub3};
use crate::topo::pcurve::larger;
use fid_geo_nurbs::{NurbsSurface, MAX_DEGREE};

/// How often a cell is cut in four at most.
const DEPTH: u32 = 6;
/// A bound this much over a height that is reached is near enough.
const NEAR: f64 = 1.0625;
/// Allowance for rounding, as a part of the size of the numbers a height is worked out from.
const ROUNDING: f64 = 1.0 / 35_184_372_088_832.0; // 2^-45

/// The knot spans of a surface in one direction, for the polar form.
struct Axis<'a> {
    knots: &'a [f64],
    degree: usize,
    lo: f64,
    period: Option<f64>,
}

/// The part of a knot span that a triangle's box covers.
struct Piece {
    span: usize,
    ends: [f64; 2],
    /// From the parameter to the chart, on a closed surface.
    by: f64,
}

impl Axis<'_> {
    /// The parts of `[a, b]` of the chart in each knot span.
    fn pieces(&self, a: f64, b: f64) -> Vec<Piece> {
        let mut out = Vec::new();
        let copy = |x: f64| self.period.map_or(0.0, |p| ((x - self.lo) / p).floor());
        let (first, last) = (copy(a), copy(b));
        let mut at = first;
        // No triangle is wider than the few copies that a face may take.
        while at <= last && at - first <= 4.0 {
            let by = self.period.map_or(0.0, |p| at * p);
            for (k, w) in self.knots.windows(2).enumerate().skip(self.degree) {
                let &[x, y] = w else { continue };
                if k + self.degree + 1 >= self.knots.len() || x + by >= b {
                    break;
                }
                let ends = [if x + by > a { x } else { a - by }, if y + by < b { y } else { b - by }];
                if x < y && ends[0] < ends[1] {
                    out.push(Piece { span: k, ends, by });
                }
            }
            at += 1.0;
        }
        out
    }
}

/// The Bezier coefficients on `[a, b]`, inside of knot span `k`, of the spline with the `p + 1`
/// coefficients `c` that count there, one after the other to `put`.
fn restrict(
    knots: &[f64],
    k: usize,
    c: &[f64],
    [a, b]: [f64; 2],
    mut put: impl FnMut(usize, f64) -> Option<()>,
) -> Option<()> {
    let p = c.len().checked_sub(1)?;
    let mut all = [0.0; MAX_DEGREE + 1];
    let d = all.get_mut(..=p)?;
    for m in 0..=p {
        d.copy_from_slice(c);
        for r in 1..=p {
            let t = if r + m <= p { a } else { b };
            for j in (r..=p).rev() {
                let (lo, hi) = (*knots.get((j + k).checked_sub(p)?)?, *knots.get((j + 1 + k).checked_sub(r)?)?);
                let x = (t - lo) / (hi - lo);
                let y = (1.0 - x) * *d.get(j - 1)? + x * *d.get(j)?;
                *d.get_mut(j)? = y;
            }
        }
        put(m, *d.last()?)?;
    }
    Some(())
}

/// What [`Hull::bound`] found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Far {
    /// No point of the surface is farther from the plane.
    pub at_most: f64,
    /// The highest place that was met, in the chart, and its height. It can be a corner of the triangle
    /// or on an edge.
    pub at: Option<([f64; 2], f64)>,
}

/// The spline surface, looked at span by span.
pub(super) struct Hull<'a> {
    n: &'a NurbsSurface,
    axes: [Axis<'a>; 2],
}

impl<'a> Hull<'a> {
    pub(super) fn of(n: &'a NurbsSurface) -> Self {
        let (du, dv) = n.domain();
        let axis = |knots: &'a [f64], degree: usize, (lo, hi): (f64, f64), periodic: bool| Axis {
            knots,
            degree,
            lo,
            period: periodic.then_some(hi - lo),
        };
        let u = axis(n.knots_u().as_slice(), n.degree_u(), du, n.periodic_u());
        let v = axis(n.knots_v().as_slice(), n.degree_v(), dv, n.periodic_v());
        Hull { n, axes: [u, v] }
    }

    /// How far the surface over the part `uvs` of the chart gets from the plane of the triangle `ps`
    /// at most, when that is more than `least`; `least` otherwise. It is at most [`NEAR`] times the
    /// distance that is reached, or `fine`, unless [`DEPTH`] ends the search before. `work` counts the
    /// cells. Infinite when it cannot be told.
    pub(super) fn bound(&self, uvs: [[f64; 2]; 3], ps: [[f64; 3]; 3], least: f64, fine: f64, work: &mut u64) -> Far {
        let unknown = Far { at_most: f64::INFINITY, at: None };
        self.over(uvs, ps, least, fine, work).filter(|x| !x.at_most.is_nan()).unwrap_or(unknown)
    }

    fn over(&self, uvs: [[f64; 2]; 3], ps: [[f64; 3]; 3], least: f64, fine: f64, work: &mut u64) -> Option<Far> {
        let normal = cross(sub3(ps[1], ps[0]), sub3(ps[2], ps[0]));
        let len = norm3(normal).filter(|&l| l > 0.0)?;
        let (mut lo, mut hi) = (uvs[0], uvs[0]);
        for q in &uvs {
            for k in 0..2 {
                lo[k] = if q[k] < lo[k] { q[k] } else { lo[k] };
                hi[k] = larger(hi[k], q[k]);
            }
        }
        let [us, vs] = [0, 1].map(|k| self.axes[k].pieces(lo[k], hi[k]));
        let turn =
            (uvs[1][0] - uvs[0][0]) * (uvs[2][1] - uvs[0][1]) - (uvs[1][1] - uvs[0][1]) * (uvs[2][0] - uvs[0][0]);
        let mut at = Search {
            hull: self,
            uvs,
            turn: if turn < 0.0 { -1.0 } else { 1.0 },
            normal: normal.map(|c| c / len),
            origin: ps[0],
            fine,
            reached: least,
            at: None,
            out: least,
        };
        // The pair of spans whose control points are highest comes first: it raises the bar for the others, which follow
        // in their order.
        let mut cells = Vec::with_capacity(us.len() * vs.len());
        for (i, u) in us.iter().enumerate() {
            for (j, v) in vs.iter().enumerate() {
                *work = work.saturating_add(1);
                if at.apart(at.corners([u, v], [u.ends, v.ends])) {
                    continue;
                }
                cells.push((at.highest([u, v])?, i, j));
            }
        }
        let highest = cells.iter().enumerate().reduce(|m, k| if k.1 .0 > m.1 .0 { k } else { m }).map(|x| x.0);
        if let Some(part) = highest.and_then(|k| cells.get_mut(..=k)) {
            part.rotate_right(1);
        }
        for (most, i, j) in cells {
            let (u, v) = (us.get(i)?, vs.get(j)?);
            if most <= at.out {
                continue;
            }
            let net = at.net([u, v])?;
            at.cell([u, v], &net, [u.ends, v.ends], 0, work)?;
        }
        Some(Far { at_most: at.out, at: at.at })
    }
}

/// The part of the control net that counts in one pair of knot spans: heights over the plane, times
/// the weights, and the weights, `v` fastest; and the rounding of a height.
struct Net {
    heights: Vec<f64>,
    weights: Option<Vec<f64>>,
    rounding: f64,
}

/// One triangle.
struct Search<'a> {
    hull: &'a Hull<'a>,
    uvs: [[f64; 2]; 3],
    turn: f64,
    normal: [f64; 3],
    origin: [f64; 3],
    fine: f64,
    /// A height that a point of the surface has.
    reached: f64,
    at: Option<([f64; 2], f64)>,
    out: f64,
}

impl Search<'_> {
    fn corners(&self, [u, v]: [&Piece; 2], [a, b]: [[f64; 2]; 2]) -> [[f64; 2]; 4] {
        [[a[0], b[0]], [a[0], b[1]], [a[1], b[0]], [a[1], b[1]]].map(|q| [q[0] + u.by, q[1] + v.by])
    }

    /// On which side of each edge `q` is, positive inside, and the rounding of that.
    fn sides(&self, q: [f64; 2]) -> [(f64, f64); 3] {
        core::array::from_fn(|k| {
            let (a, b) = (self.uvs[k], self.uvs[(k + 1) % 3]);
            let (x, y) = ((b[0] - a[0]) * (q[1] - a[1]), (b[1] - a[1]) * (q[0] - a[0]));
            ((x - y) * self.turn, ROUNDING * (abs(x) + abs(y)))
        })
    }

    /// Whether one edge has all of the cell on its outer side.
    fn apart(&self, corners: [[f64; 2]; 4]) -> bool {
        let of = corners.map(|q| self.sides(q));
        (0..3).any(|k| of.iter().all(|s| s[k].0 < -s[k].1))
    }

    /// The largest height of a control point that counts in a pair of knot spans, rounded up: a bound for all
    /// of the surface there.
    fn highest(&self, [u, v]: [&Piece; 2]) -> Option<f64> {
        let n = self.hull.n;
        let (i0, j0) = (u.span.checked_sub(n.degree_u())?, v.span.checked_sub(n.degree_v())?);
        let (from, across) = (norm3(self.origin)?, n.shape().1);
        let mut most = 0.0;
        for i in i0..=u.span {
            for j in j0..=v.span {
                n.weights().map_or(Some(&1.0), |w| w.get(i * across + j)).filter(|&&w| w > 0.0)?;
                let d = sub3(*n.ctrl_at(i, j)?, self.origin);
                most = larger(most, abs(dot3(self.normal, d)) + ROUNDING * (norm3(d)? + from));
            }
        }
        Some(most)
    }

    fn net(&self, [u, v]: [&Piece; 2]) -> Option<Net> {
        let n = self.hull.n;
        let (p, q) = (n.degree_u(), n.degree_v());
        let (i0, j0, across) = (u.span.checked_sub(p)?, v.span.checked_sub(q)?, n.shape().1);
        let count = (p + 1) * (q + 1);
        let mut out = Net { heights: Vec::with_capacity(count), weights: None, rounding: 0.0 };
        let mut weights = Vec::with_capacity(count);
        let from = norm3(self.origin)?;
        for i in i0..=i0 + p {
            for j in j0..=j0 + q {
                let d = sub3(*n.ctrl_at(i, j)?, self.origin);
                let w = match n.weights() {
                    None => 1.0,
                    Some(w) => *w.get(i * across + j).filter(|&&w| w > 0.0)?,
                };
                out.heights.push(w * dot3(self.normal, d));
                weights.push(w);
                out.rounding = larger(out.rounding, ROUNDING * (norm3(d)? + from));
            }
        }
        out.weights = n.weights().map(|_| weights);
        Some(out)
    }

    /// The Bezier coefficients of `net` on a cell.
    fn on(&self, [u, v]: [&Piece; 2], net: &[f64], [a, b]: [[f64; 2]; 2]) -> Option<Vec<f64>> {
        let [ku, kv] = [&self.hull.axes[0], &self.hull.axes[1]];
        let (m, l) = (ku.degree + 1, kv.degree + 1);
        let mut rows = Vec::with_capacity(m * l);
        for row in net.chunks_exact(l) {
            restrict(kv.knots, v.span, row, b, |_, x| {
                rows.push(x);
                Some(())
            })?;
        }
        let mut out = vec![0.0; m * l];
        let mut column = [0.0; MAX_DEGREE + 1];
        for j in 0..l {
            for (to, x) in column.iter_mut().zip(rows.iter().skip(j).step_by(l)) {
                *to = *x;
            }
            restrict(ku.knots, u.span, column.get(..m)?, a, |i, x| {
                *out.get_mut(i * l + j)? = x;
                Some(())
            })?;
        }
        Some(out)
    }

    fn cell(&mut self, at: [&Piece; 2], net: &Net, [a, b]: [[f64; 2]; 2], depth: u32, work: &mut u64) -> Option<()> {
        *work = work.saturating_add(1);
        let mut heights = self.on(at, &net.heights, [a, b])?;
        if let Some(w) = &net.weights {
            for (h, w) in heights.iter_mut().zip(self.on(at, w, [a, b])?) {
                *h /= w;
            }
        }
        let most = heights.iter().fold(0.0, |m, &h| larger(m, abs(h))) + net.rounding;
        if !most.is_finite() {
            return None;
        }
        if most <= self.out {
            return Some(());
        }
        let corners = self.corners(at, [a, b]);
        let l = self.hull.axes[1].degree + 1;
        let ends = [0, l - 1, heights.len().checked_sub(l)?, heights.len() - 1];
        for (q, i) in corners.into_iter().zip(ends) {
            if self.sides(q).iter().all(|s| s.0 >= 0.0) {
                let height = abs(*heights.get(i)?);
                if self.at.is_none_or(|(_, most)| height > most) {
                    self.at = Some((q, height));
                }
                self.reached = larger(self.reached, height);
            }
        }
        if depth >= DEPTH || most <= self.fine || most <= NEAR * self.reached {
            self.out = most;
            return Some(());
        }
        let (mu, mv) = (0.5 * (a[0] + a[1]), 0.5 * (b[0] + b[1]));
        for a in [[a[0], mu], [mu, a[1]]] {
            for b in [[b[0], mv], [mv, b[1]]] {
                if !self.apart(self.corners(at, [a, b])) {
                    self.cell(at, net, [a, b], depth + 1, work)?;
                }
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use fid_geo_nurbs::{NurbsSurfaceParts, Surface};

    struct Rng(u64);

    impl Rng {
        fn within(&mut self, lo: f64, hi: f64) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            lo + (hi - lo) * (self.0 >> 11) as f64 / (1_u64 << 53) as f64
        }
    }

    /// A sheet over [0, 1]^2 with uneven knots, raised at random; rational or not.
    fn sheet(rng: &mut Rng, [p, q]: [usize; 2], rational: bool) -> NurbsSurface {
        let mut knots = |p: usize| {
            let mut k = vec![0.0; p + 1];
            for i in 1..6 {
                k.push((f64::from(i) + rng.within(-0.4, 0.4)) / 6.0);
                if i == 3 && p > 1 {
                    k.push(k[k.len() - 1]);
                }
            }
            k.extend(vec![1.0; p + 1]);
            k
        };
        let (knots_u, knots_v) = (knots(p), knots(q));
        let (n_u, n_v) = (knots_u.len() - p - 1, knots_v.len() - q - 1);
        let at = |k: &[f64], i: usize, p: usize| k[i + 1..=i + p].iter().sum::<f64>() / p as f64;
        let ctrl = (0..n_u * n_v)
            .map(|k| [at(&knots_u, k / n_v, p), at(&knots_v, k % n_v, q), rng.within(-0.1, 0.1).powi(3)])
            .collect();
        let weights = rational.then(|| (0..n_u * n_v).map(|_| rng.within(0.5, 2.0)).collect());
        let parts = NurbsSurfaceParts {
            degree_u: p,
            degree_v: q,
            knots_u,
            knots_v,
            n_u,
            n_v,
            ctrl,
            weights,
            periodic_u: false,
            periodic_v: false,
        };
        NurbsSurface::new(parts).unwrap()
    }

    /// No sampled point is farther than the bound, and the bound is reached within [`NEAR`] (and the
    /// spacing of the samples).
    #[test]
    fn the_bound_is_a_bound_and_near() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut near = 0;
        for case in 0..60 {
            let s = sheet(&mut rng, [1 + case % 3, 1 + case / 3 % 4], case % 2 == 1);
            let size = [1.0, 0.3, 0.02][case / 12 % 3];
            let c = [rng.within(0.0, 1.0 - size), rng.within(0.0, 1.0 - size)];
            let uvs = [(); 3].map(|()| [c[0] + size * rng.within(0.0, 1.0), c[1] + size * rng.within(0.0, 1.0)]);
            let ps = uvs.map(|q| s.eval(q[0], q[1], 0).unwrap().p);
            let mut work = 0;
            let says = Hull::of(&s).bound(uvs, ps, 0.0, 0.0, &mut work).at_most;
            let n = cross(sub3(ps[1], ps[0]), sub3(ps[2], ps[0]));
            let n = n.map(|c| c / norm3(n).unwrap());
            let mut far = 0.0f64;
            let m = 150;
            for i in 0..=m {
                for j in 0..=m - i {
                    let (x, y) = (f64::from(i) / f64::from(m), f64::from(j) / f64::from(m));
                    let q = [0, 1].map(|k| uvs[0][k] + x * (uvs[1][k] - uvs[0][k]) + y * (uvs[2][k] - uvs[0][k]));
                    far = far.max(dot3(n, sub3(s.eval(q[0], q[1], 0).unwrap().p, ps[0])).abs());
                }
            }
            assert!(far <= says, "{case}: {far:e} {says:e}");
            // Beside a needle the smallest cells still reach far outside of it.
            let [ab, ac, bc] = [(0, 1), (0, 2), (1, 2)].map(|(i, j)| [0, 1].map(|k: usize| uvs[j][k] - uvs[i][k]));
            let long = [ab, ac, bc].iter().fold(0.0f64, |m, d| m.max(d[0] * d[0] + d[1] * d[1]));
            if (ab[0] * ac[1] - ab[1] * ac[0]).abs() > 0.1 * long {
                near += 1;
                assert!(says <= 1.2 * far + 1e-12, "{case}: {far:e} {says:e} {work}");
            }
            assert!(work < 20_000, "{case}: {work}");
        }
        assert!(near > 30, "{near}");
    }
}
