//! Two loops of a face that meet: whether they only touch (spec node `GEO.CAD.TOPO.VALID`, REQ-011).
//!
//! Two closed curves cross when one of them runs on both sides of the other. The points looked at are the
//! corners of the trimming polylines and, between two crossings on one segment, the middle; those within
//! the tolerance of the other loop are on neither side. Sides are counted in plain arithmetic: a point
//! that has a side is farther from the loop than any rounding. Loops that lie within the tolerance of each
//! other for more than [`ALONG`] of the shorter one run along each other, which is no touch.
//!
//! Determinism: D0, KNP-1, as `trim`.

use super::pcurve::{dist3, floor, Surf};
use super::trim::TrimSeg;

/// The part of the shorter loop that a contact may take \[unverified\].
const ALONG: f64 = 1.0 / 32.0;

pub(crate) struct Touch<'a> {
    pub s: Surf<'a>,
    pub periods: [Option<f64>; 2],
    pub tol: f64,
}

/// The nearest point of a loop: how far, and where (segment and part of it, in one number).
struct Near {
    dist: f64,
    at: f64,
}

fn point(l: &[TrimSeg], at: f64) -> Option<[f64; 2]> {
    let k = floor(at);
    let t = at - k;
    let g = l.get(k as usize).or_else(|| l.last())?;
    Some([g.a[0] + (g.b[0] - g.a[0]) * t, g.a[1] + (g.b[1] - g.a[1]) * t])
}

impl Touch<'_> {
    /// `x` moved by whole periods to where it is nearest to nothing.
    fn wrap(&self, i: usize, x: f64) -> f64 {
        self.periods[i].map_or(x, |q| x - floor(x / q + 0.5) * q)
    }

    /// The nearest point of `l` to the chart point `x`, by the lengths of the surface at `x`; its distance is
    /// that in space.
    fn nearest(&self, x: [f64; 2], l: &[TrimSeg]) -> Option<Near> {
        let [p, su, sv] = self.s.frame(x)?;
        let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
        let (e, f, g) = (dot(su, su), dot(su, sv), dot(sv, sv));
        let form = |a: [f64; 2], b: [f64; 2]| e * a[0] * b[0] + f * (a[0] * b[1] + a[1] * b[0]) + g * a[1] * b[1];
        let mut best: Option<(f64, f64)> = None;
        for (k, h) in l.iter().enumerate() {
            let d = [h.b[0] - h.a[0], h.b[1] - h.a[1]];
            // The copy whose middle is nearest.
            let a: [f64; 2] = core::array::from_fn(|i| self.wrap(i, (h.a[i] - x[i]) + d[i] * 0.5) - d[i] * 0.5);
            let len = form(d, d);
            let t = if len > 0.0 { ((0.0 - form(a, d)) / len).clamp(0.0, 1.0) } else { 0.0 };
            let c = [a[0] + d[0] * t, a[1] + d[1] * t];
            let q = form(c, c);
            if best.map_or(true, |b| q < b.0) {
                best = Some((q, k as f64 + t));
            }
        }
        let (_, at) = best?;
        // The end of a segment is the start of the next one; as part of its own it keeps its place.
        let foot = {
            let k = floor(at);
            if at == k && k > 0.0 && at >= l.len() as f64 {
                l.last()?.b
            } else {
                point(l, at)?
            }
        };
        Some(Near { dist: dist3(self.s.point(foot).ok()?, p)?, at })
    }

    /// Whether the chart point `x` lies inside of the loop, counted along a line of the chart: a loop
    /// that winds has a side all the same.
    fn inside(&self, x: [f64; 2], l: &[TrimSeg]) -> bool {
        let p = usize::from(self.periods[0].is_none() && self.periods[1].is_some());
        let n = 1 - p;
        let mut odd = false;
        for g in l {
            let (lo, hi) = if g.a[p] < g.b[p] { (g.a[p], g.b[p]) } else { (g.b[p], g.a[p]) };
            let mut k = self.periods[p].map_or(0.0, |q| floor((lo - x[p]) / q));
            loop {
                let line = x[p] + self.periods[p].map_or(0.0, |q| k * q);
                if line >= hi {
                    break;
                }
                if line >= lo {
                    let place = g.a[n] + (line - g.a[p]) * ((g.b[n] - g.a[n]) / (g.b[p] - g.a[p]));
                    odd ^= match self.periods[n] {
                        // All copies above; what they have in common falls out over an even number of crossings.
                        Some(q) => {
                            let copies = floor((place - x[n]) / q);
                            copies - floor(copies * 0.5) * 2.0 != 0.0
                        }
                        None => place > x[n],
                    };
                }
                if self.periods[p].is_none() {
                    break;
                }
                k += 1.0;
            }
        }
        odd
    }

    /// The places on `a` where it crosses `b`, for the given segments of both.
    fn crossings(&self, a: &[TrimSeg], b: &[TrimSeg], pairs: &[(usize, usize)]) -> Vec<f64> {
        let mut out = Vec::new();
        for &(i, j) in pairs {
            let (Some(g), Some(h)) = (a.get(i), b.get(j)) else { continue };
            let (d, e) = ([g.b[0] - g.a[0], g.b[1] - g.a[1]], [h.b[0] - h.a[0], h.b[1] - h.a[1]]);
            let mid = |k: usize| (h.a[k] - g.a[k]) + (e[k] - d[k]) * 0.5;
            let o: [f64; 2] = core::array::from_fn(|k| self.wrap(k, mid(k)) - (e[k] - d[k]) * 0.5);
            let det = d[0] * e[1] - d[1] * e[0];
            let t = (o[0] * e[1] - o[1] * e[0]) / det;
            if t.is_finite() {
                out.push(i as f64 + t.clamp(0.0, 1.0));
            }
        }
        out.sort_by(f64::total_cmp);
        out
    }

    /// Whether `a` has points beyond the tolerance on both sides of `b`; `None` when a point has no answer.
    fn both_sides(&self, a: &[TrimSeg], b: &[TrimSeg], cross: &[f64]) -> Option<bool> {
        let mut far = [false; 2];
        let mut look = |x: [f64; 2]| -> Option<()> {
            let side = usize::from(self.inside(x, b));
            if !far[side] {
                far[side] = self.nearest(x, b)?.dist > self.tol;
            }
            Some(())
        };
        for g in a {
            look(g.a)?;
        }
        for w in cross.windows(2) {
            if let [x, y] = w {
                if floor(*x) == floor(*y) {
                    look(point(a, (x + y) * 0.5)?)?;
                }
            }
        }
        Some(far == [true, true])
    }

    fn length(&self, l: &[TrimSeg], from: f64, to: f64) -> Option<f64> {
        let mut last = self.s.point(point(l, from)?).ok()?;
        let mut out = 0.0;
        let mut k = floor(from) + 1.0;
        while k < to {
            let next = self.s.point(point(l, k)?).ok()?;
            out += dist3(last, next)?;
            last = next;
            k += 1.0;
        }
        let end = if to >= l.len() as f64 { l.last()?.b } else { point(l, to)? };
        Some(out + dist3(last, self.s.point(end).ok()?)?)
    }

    /// The length of the longest stretch of `a` that lies beside `b`.
    fn along(&self, a: &[TrimSeg], b: &[TrimSeg], cross: &[f64]) -> Option<f64> {
        let mut places = cross.to_vec();
        for (k, g) in a.iter().enumerate() {
            if self.nearest(g.a, b)?.dist <= self.tol {
                places.push(k as f64);
            }
        }
        for g in b {
            let n = self.nearest(g.a, a)?;
            if n.dist <= self.tol {
                places.push(n.at);
            }
        }
        places.sort_by(f64::total_cmp);
        let (mut most, mut run) = (0.0, 0.0);
        for w in places.windows(2) {
            let [x, y] = w else { continue };
            if x == y {
                continue;
            }
            if self.nearest(point(a, (x + y) * 0.5)?, b)?.dist <= self.tol {
                run += self.length(a, *x, *y)?;
                if run > most {
                    most = run;
                }
            } else {
                run = 0.0;
            }
        }
        Some(most)
    }

    /// Whether the loops `a` and `b`, which meet at the segments `pairs`, only touch.
    pub fn only(&self, a: &[TrimSeg], b: &[TrimSeg], pairs: &[(usize, usize)]) -> bool {
        let answer = || {
            let back: Vec<(usize, usize)> = pairs.iter().map(|&(i, j)| (j, i)).collect();
            let (on_a, on_b) = (self.crossings(a, b, pairs), self.crossings(b, a, &back));
            if self.both_sides(a, b, &on_a)? || self.both_sides(b, a, &on_b)? {
                return Some(false);
            }
            let (la, lb) = (self.length(a, 0.0, a.len() as f64)?, self.length(b, 0.0, b.len() as f64)?);
            let short = if la < lb { la } else { lb };
            Some(self.along(a, b, &on_a)? <= short * ALONG)
        };
        answer() == Some(true)
    }
}
