//! Exact signs of small determinants over binary64 points: error-free sums and products (Knuth,
//! Dekker, Shewchuk's expansions [unverified citation detail]) behind a rounded filter. No FMA.
//! Exact while no product under- or overflows, which holds for coordinates between 1e-60 and 1e60 m.
use crate::edit::{cross, dot, sub, V};
use std::cmp::Ordering;

fn two_sum(a: f64, b: f64) -> (f64, f64) {
    let s = a + b;
    let t = s - a;
    (s, (a - (s - t)) + (b - t))
}
fn two_product(a: f64, b: f64) -> (f64, f64) {
    let split = |v: f64| {
        let c = 134_217_729. * v;
        let hi = c - (c - v);
        (hi, v - hi)
    };
    let p = a * b;
    let ((ah, al), (bh, bl)) = (split(a), split(b));
    (p, ((ah * bh - p) + ah * bl + al * bh) + al * bl)
}

/// A number as a sum of non-overlapping binary64 terms in ascending magnitude, without zeros.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Sum(Vec<f64>);

impl Sum {
    fn grow(&mut self, v: f64) {
        let mut q = v;
        let mut out = Vec::with_capacity(self.0.len() + 1);
        for &x in &self.0 {
            let (s, r) = two_sum(q, x);
            if r != 0. {
                out.push(r);
            }
            q = s;
        }
        if q != 0. {
            out.push(q);
        }
        self.0 = out;
    }
    /// Adds `a b`.
    pub(crate) fn add_product(&mut self, a: f64, b: f64) {
        let (hi, lo) = two_product(a, b);
        self.grow(lo);
        self.grow(hi);
    }
    fn difference(a: f64, b: f64) -> Sum {
        let mut s = Sum::default();
        let (hi, lo) = two_sum(a, 0. - b);
        s.grow(lo);
        s.grow(hi);
        s
    }
    fn times(&self, o: &Sum) -> Sum {
        let mut s = Sum::default();
        for &a in &self.0 {
            for &b in &o.0 {
                s.add_product(a, b);
            }
        }
        s
    }
    fn minus(mut self, o: &Sum) -> Sum {
        for &x in &o.0 {
            self.grow(0. - x);
        }
        self
    }
    fn plus(mut self, o: &Sum) -> Sum {
        for &x in &o.0 {
            self.grow(x);
        }
        self
    }
    pub(crate) fn sign(&self) -> Ordering {
        self.0.last().map_or(Ordering::Equal, |v| if *v > 0. { Ordering::Greater } else { Ordering::Less })
    }
}

/// The side of `d` from the plane through `a`, `b`, `c`: `Greater` where the normal
/// `(b - a) x (c - a)` points.
pub(crate) fn side(a: V, b: V, c: V, d: V) -> Ordering {
    let (u, v, w) = (sub(b, a), sub(c, a), sub(d, a));
    let near = dot(cross(u, v), w);
    let size = |x: V| x[0].abs() + x[1].abs() + x[2].abs();
    // Rounded differences and products, each relative to the size of its terms.
    if near.abs() > 1e-14 * size(u) * size(v) * size(w) {
        return near.total_cmp(&0.);
    }
    let row = |p: V| -> [Sum; 3] { std::array::from_fn(|k| Sum::difference(p[k], a[k])) };
    let (u, v, w) = (row(b), row(c), row(d));
    let mut det = Sum::default();
    for (k, height) in w.iter().enumerate() {
        let (i, j) = ((k + 1) % 3, (k + 2) % 3);
        let minor = u[i].times(&v[j]).minus(&u[j].times(&v[i]));
        det = det.plus(&minor.times(height));
    }
    det.sign()
}

/// The turn from `a` over `b` to `c` in the coordinates `x` and `y`, `Greater` to the left.
pub(crate) fn turn(a: V, b: V, c: V, x: usize, y: usize) -> Ordering {
    let (ux, uy, vx, vy) = (b[x] - a[x], b[y] - a[y], c[x] - a[x], c[y] - a[y]);
    let near = ux * vy - uy * vx;
    if near.abs() > 1e-14 * (ux.abs() + uy.abs()) * (vx.abs() + vy.abs()) {
        return near.total_cmp(&0.);
    }
    let d = Sum::difference;
    d(b[x], a[x]).times(&d(c[y], a[y])).minus(&d(b[y], a[y]).times(&d(c[x], a[x]))).sign()
}

/// Two coordinates in which the triangle keeps its area, or `None` if its corners are collinear.
pub(crate) fn flat_axes(t: [V; 3]) -> Option<(usize, usize)> {
    [(0, 1), (1, 2), (2, 0)].into_iter().find(|&(x, y)| turn(t[0], t[1], t[2], x, y) != Ordering::Equal)
}

/// Whether the closed segment and the closed triangle, whose corners are not collinear, have a
/// common point.
pub(crate) fn segment_meets(p: V, q: V, t: [V; 3]) -> bool {
    let [a, b, c] = t;
    let (sp, sq) = (side(a, b, c, p), side(a, b, c, q));
    if sp == sq && sp != Ordering::Equal {
        return false;
    }
    if sp != sq {
        let s = [side(p, q, a, b), side(p, q, b, c), side(p, q, c, a)];
        return !(s.contains(&Ordering::Less) && s.contains(&Ordering::Greater));
    }
    let Some((x, y)) = flat_axes(t) else { return false };
    let inside = |v: V| {
        let s = [turn(a, b, v, x, y), turn(b, c, v, x, y), turn(c, a, v, x, y)];
        !(s.contains(&Ordering::Less) && s.contains(&Ordering::Greater))
    };
    inside(p) || inside(q) || [(a, b), (b, c), (c, a)].into_iter().any(|(u, v)| crosses(p, q, u, v, x, y))
}

/// Whether two closed segments of one plane meet.
fn crosses(p: V, q: V, u: V, v: V, x: usize, y: usize) -> bool {
    let s = [turn(p, q, u, x, y), turn(p, q, v, x, y), turn(u, v, p, x, y), turn(u, v, q, x, y)];
    if s.iter().all(|o| *o == Ordering::Equal) {
        // On one line: their extents overlap in both coordinates.
        return [x, y].into_iter().all(|k| {
            let order = |a: f64, b: f64| if a <= b { (a, b) } else { (b, a) };
            let ((a, b), (c, d)) = (order(p[k], q[k]), order(u[k], v[k]));
            a <= d && c <= b
        });
    }
    let apart = |a: Ordering, b: Ordering| a == b && a != Ordering::Equal;
    !apart(s[0], s[1]) && !apart(s[2], s[3])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_in_the_last_bit() {
        let e = f64::EPSILON;
        let (a, b, c) = ([1., 1., 1.], [2., 1., 1.], [1., 2., 1.]);
        assert_eq!(side(a, b, c, [1.3, 1.7, 1.]), Ordering::Equal);
        assert_eq!(side(a, b, c, [1.3, 1.7, 1. + e]), Ordering::Greater);
        assert_eq!(side(a, b, c, [1.3, 1.7, 1. - e / 2.]), Ordering::Less);
        // Points on the line y = x with coordinates that are not exact decimals.
        assert_eq!(turn([0.1, 0.1, 0.], [0.3, 0.3, 0.], [0.7, 0.7, 0.], 0, 1), Ordering::Equal);
        assert_eq!(turn([0.1, 0.1, 0.], [0.3, 0.3, 0.], [0.7, 0.7 + e / 2., 0.], 0, 1), Ordering::Greater);
        assert_eq!(flat_axes([[0.1; 3], [0.3; 3], [0.7; 3]]), None);
    }

    #[test]
    fn segments_against_a_triangle() {
        let t = [[0., 0., 0.], [4., 0., 0.], [0., 4., 0.]];
        for (p, q, want) in [
            ([1., 1., -1.], [1., 1., 1.], true),
            ([1., 1., 0.], [1., 1., 1.], true),  // ends on the face
            ([2., 2., -1.], [2., 2., 1.], true), // through an edge
            ([0., 0., -1.], [0., 0., 1.], true), // through a corner
            ([3., 3., -1.], [3., 3., 1.], false),
            ([1., 1., 1.], [1., 1., 2.], false),
            ([1., 1., 0.], [1.5, 1., 0.], true), // inside, in the plane
            ([-1., 1., 0.], [5., 1., 0.], true), // across, in the plane
            ([4., 0., 0.], [5., 0., 0.], true),  // touches a corner along an edge line
            ([5., 0., 0.], [6., 0., 0.], false),
            ([5., 5., 0.], [6., 1., 0.], false),
        ] {
            assert_eq!(segment_meets(p, q, t), want, "{p:?} {q:?}");
            assert_eq!(segment_meets(q, p, t), want, "{q:?} {p:?}");
        }
    }
}
