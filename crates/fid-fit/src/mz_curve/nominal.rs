//! A nominal curve, straight from corner to corner, and the distance of a point from it (module
//! documentation of [`super`], rule 2).

use fid_num::f::{self, total_max, total_min};
use fid_num::red;
use fid_solv::cert::recomp::Interval;
use fid_solv::cert::CertError;

use crate::cheb::{cb, failed, num};
use crate::contract::{FitError, V2};

/// Segments that share a bounding box.
const BLOCK: usize = 16;

/// Cosine of the bend at a corner of a rounded curve, 6 degrees \[unverified\].
const SMOOTH: f64 = 0.9945;

/// One straight piece.
#[derive(Debug, Clone, Copy)]
struct Piece {
    a: V2,
    /// Unit direction, length, and the normal on the positive side.
    d: V2,
    len: f64,
    n: V2,
    /// Arc length at its start.
    from: f64,
}

/// The curve in scaled units about its own centre.
#[derive(Debug, Clone)]
pub(super) struct Curve {
    pieces: Vec<Piece>,
    boxes: Vec<[f64; 4]>,
    closed: bool,
    /// The positive normal is the direction turned by a quarter against the clock.
    left: bool,
    pub length: f64,
}

/// The nearest place of the curve to a point.
#[derive(Debug, Clone, Copy)]
pub(super) struct Near {
    /// Signed distance and its gradient.
    pub d: f64,
    pub n: V2,
    /// Arc length of the place.
    pub at: f64,
}

fn sub(a: V2, b: V2) -> V2 {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: V2, b: V2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

/// Squared distance from a box `[x0, x1, y0, y1]`.
fn from_box(b: &[f64; 4], p: V2) -> f64 {
    let out = |x: f64, lo: f64, hi: f64| {
        if x < lo {
            lo - x
        } else if x > hi {
            x - hi
        } else {
            0.0
        }
    };
    let (u, v) = (out(p[0], b[0], b[1]), out(p[1], b[2], b[3]));
    u * u + v * v
}

/// Joins the intervals that touch, in ascending order.
fn join(parts: &mut Vec<(f64, f64)>) {
    parts.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for &(a, b) in parts.iter() {
        match out.last_mut() {
            Some(last) if a <= last.1 => last.1 = if b > last.1 { b } else { last.1 },
            _ => out.push((a, b)),
        }
    }
    *parts = out;
}

impl Curve {
    /// Refused as `curve.nominal`: a segment without a length, and a closed curve without an area.
    pub(super) fn new(points: &[V2], closed: bool) -> Result<Curve, FitError> {
        let bad = || FitError::InvalidParams { field: "curve.nominal" };
        let count = if closed { points.len() } else { points.len().saturating_sub(1) };
        let mut area = 0.0;
        let mut pieces = Vec::with_capacity(count);
        let mut from = 0.0;
        for i in 0..count {
            let (Some(&a), Some(&b)) = (points.get(i), points.get((i + 1) % points.len())) else { return Err(bad()) };
            let d = sub(b, a);
            let len = f::hypot(d[0], d[1])?;
            if !(len.is_finite() && len > 0.0) {
                return Err(bad());
            }
            area += a[0] * b[1] - a[1] * b[0];
            pieces.push(Piece { a, d: [d[0] / len, d[1] / len], len, n: [0.0; 2], from });
            from += len;
        }
        if pieces.is_empty() || closed && (area == 0.0 || !area.is_finite()) {
            return Err(bad());
        }
        // Outward is on the right hand where the curve runs against the clock.
        let left = !closed || area < 0.0;
        for p in &mut pieces {
            p.n = if left { [-p.d[1], p.d[0]] } else { [p.d[1], -p.d[0]] };
        }
        let mut boxes = Vec::with_capacity(pieces.len().div_ceil(BLOCK));
        for part in pieces.chunks(BLOCK) {
            let mut b = [f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY];
            for p in part {
                for q in [p.a, [p.a[0] + p.len * p.d[0], p.a[1] + p.len * p.d[1]]] {
                    b[0] = total_min(b[0], q[0])?;
                    b[1] = total_max(b[1], q[0])?;
                    b[2] = total_min(b[2], q[1])?;
                    b[3] = total_max(b[3], q[1])?;
                }
            }
            // The far end is rounded.
            boxes.push([b[0] - 1e-14, b[1] + 1e-14, b[2] - 1e-14, b[3] + 1e-14]);
        }
        Ok(Curve { pieces, boxes, closed, left, length: from })
    }

    /// Squared distance of `p` from piece `i` and the place on it, from 0 to its length.
    fn piece(&self, i: usize, p: V2) -> (f64, f64) {
        let Some(s) = self.pieces.get(i) else { return (f64::INFINITY, 0.0) };
        let w = sub(p, s.a);
        let along = dot(w, s.d);
        let t = if along <= 0.0 {
            0.0
        } else if along >= s.len {
            s.len
        } else {
            along
        };
        let across = s.d[0] * w[1] - s.d[1] * w[0];
        let over = along - t;
        (over * over + across * across, t)
    }

    fn blocks(&self) -> impl Iterator<Item = (usize, &[f64; 4])> {
        self.boxes.iter().enumerate()
    }

    /// Calls `f` with every piece whose block is within the squared distance that `f` returns last.
    fn visit(&self, p: V2, mut within: f64, mut f: impl FnMut(usize) -> f64) {
        for (k, b) in self.blocks() {
            if from_box(b, p) <= within {
                for i in k * BLOCK..self.pieces.len().min((k + 1) * BLOCK) {
                    within = f(i);
                }
            }
        }
    }

    /// The nearest piece, ties by the lower number, with the squared distance and the place on it.
    fn nearest(&self, p: V2) -> (usize, f64, f64) {
        // The nearest box first: it gives a good bound for the others.
        let mut first = (f64::INFINITY, 0);
        for (k, b) in self.blocks() {
            let d = from_box(b, p);
            if d < first.0 {
                first = (d, k);
            }
        }
        let mut best = (usize::MAX, f64::INFINITY, 0.0);
        let mut look = |i: usize| {
            let (d, t) = self.piece(i, p);
            if d < best.1 || d == best.1 && i < best.0 {
                best = (i, d, t);
            }
            best.1
        };
        let from = first.1 * BLOCK;
        let mut within = f64::INFINITY;
        for i in from..self.pieces.len().min(from + BLOCK) {
            within = look(i);
        }
        self.visit(p, within, look);
        best
    }

    /// The pieces that meet at the start of piece `i` (`i` may be the number of pieces of an open curve, for
    /// its end).
    fn corner(&self, i: usize) -> [Option<&Piece>; 2] {
        let n = self.pieces.len();
        let before = if i > 0 {
            Some(i - 1)
        } else if self.closed {
            Some(n - 1)
        } else {
            None
        };
        let after = if i < n {
            Some(i)
        } else if self.closed {
            Some(0)
        } else {
            None
        };
        [before, after].map(|k| k.and_then(|k| self.pieces.get(k)))
    }

    /// The side of `p` from the corner at the start of piece `i`: that of the mean of the normals there.
    fn side(&self, i: usize, v: V2, p: V2) -> f64 {
        let mut n = [0.0; 2];
        for s in self.corner(i).into_iter().flatten() {
            n = [n[0] + s.n[0], n[1] + s.n[1]];
        }
        if dot(sub(p, v), n) < 0.0 {
            -1.0
        } else {
            1.0
        }
    }

    pub(super) fn near(&self, p: V2) -> Result<Near, FitError> {
        let (i, d2, t) = self.nearest(p);
        let s = self.pieces.get(i).ok_or(failed("nominal"))?;
        let w = sub(p, s.a);
        if t > 0.0 && t < s.len {
            return Ok(Near { d: dot(w, s.n), n: s.n, at: s.from + t });
        }
        let (corner, v) = self.end(i, t > 0.0)?;
        let side = self.side(corner, v, p);
        let d = f::sqrt(d2)?;
        // On the corner itself any normal will do.
        let n = if d > 0.0 { sub(p, v).map(|x| side * x / d) } else { s.n };
        Ok(Near { d: side * d, n, at: s.from + t })
    }

    /// Of an open curve the direction from its first corner to its last and their distance; `None` for a closed one and
    /// for one that ends where it begins.
    pub(super) fn chord(&self) -> Result<Option<(V2, f64)>, FitError> {
        let (Some(a), Some(b)) = (self.pieces.first(), self.pieces.last()) else { return Ok(None) };
        let d = [(b.a[0] + b.len * b.d[0]) - a.a[0], (b.a[1] + b.len * b.d[1]) - a.a[1]];
        let l = f::hypot(d[0], d[1])?;
        Ok((!self.closed && l > 1e-9 * self.length).then(|| (d.map(|x| x / l), l)))
    }

    /// The normal of the curve near `p` as if it were rounded: between the mean normals of the two corners of
    /// the nearest piece, where the curve bends by less than [`SMOOTH`] there, else that of the piece. The
    /// pieces that stand for a circle do not hold it against a turn; their own normals would seem to.
    pub(super) fn rounded_normal(&self, p: V2) -> Result<V2, FitError> {
        let (i, _, t) = self.nearest(p);
        let s = self.pieces.get(i).ok_or(failed("nominal"))?;
        let end = |corner: usize| -> Result<V2, FitError> {
            let [Some(a), Some(b)] = self.corner(corner) else { return Ok(s.n) };
            if dot(a.n, b.n) < SMOOTH {
                return Ok(s.n);
            }
            let sum = [a.n[0] + b.n[0], a.n[1] + b.n[1]];
            let len = f::hypot(sum[0], sum[1])?;
            Ok([sum[0] / len, sum[1] / len])
        };
        let (a, b, t) = (end(i)?, end(i + 1)?, t / s.len);
        Ok([a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])])
    }

    /// The corner at the start or the end of piece `i`: its number and its place.
    fn end(&self, i: usize, last: bool) -> Result<(usize, V2), FitError> {
        let s = self.pieces.get(i).ok_or(failed("nominal"))?;
        if !last {
            return Ok((i, s.a));
        }
        Ok(match self.pieces.get(i + 1) {
            Some(next) => (i + 1, next.a),
            None if self.closed => (0, self.pieces.first().ok_or(failed("nominal"))?.a),
            None => (i + 1, [s.a[0] + s.len * s.d[0], s.a[1] + s.len * s.d[1]]),
        })
    }

    /// The part of the length that is within `gate` of one of `points`.
    ///
    /// The parts of the pieces are joined whenever twice as many have come as were left the last time, and
    /// pieces that are covered from end to end are not looked at again, so a wide gate costs neither memory
    /// nor time.
    pub(super) fn covered(&self, points: &[V2], gate: f64) -> Result<f64, FitError> {
        let mut parts: Vec<(f64, f64)> = Vec::new();
        let mut done = vec![false; self.pieces.len()];
        // Pieces of each block that are not done.
        let mut open: Vec<usize> = self.pieces.chunks(BLOCK).map(<[Piece]>::len).collect();
        let mut room = 1024;
        for p in points {
            for ((k, b), open) in self.blocks().zip(&mut open) {
                if *open == 0 || from_box(b, *p) > gate * gate {
                    continue;
                }
                for (s, done) in self.pieces.iter().zip(&mut done).skip(k * BLOCK).take(BLOCK) {
                    let w = sub(*p, s.a);
                    let (along, across) = (dot(w, s.d), s.d[0] * w[1] - s.d[1] * w[0]);
                    let half = gate * gate - across * across;
                    if *done || half < 0.0 || half.is_nan() {
                        continue;
                    }
                    let h = f::sqrt(half)?;
                    let lo = if along - h > 0.0 { along - h } else { 0.0 };
                    let hi = if along + h < s.len { along + h } else { s.len };
                    if lo < hi {
                        parts.push((s.from + lo, s.from + hi));
                    }
                    if lo <= 0.0 && hi >= s.len {
                        *done = true;
                        *open -= 1;
                    }
                }
            }
            if parts.len() > room {
                join(&mut parts);
                room = 1024 + 2 * parts.len();
            }
        }
        join(&mut parts);
        let lengths: Vec<f64> = parts.iter().map(|(a, b)| b - a).collect();
        Ok(red::sum(&lengths)? / self.length)
    }

    /// Bounds of the signed distance over a box of places, and of its gradient where one piece or one corner
    /// is the nearest for all of them.
    pub(super) fn boxed(&self, p: [Interval; 2]) -> Result<(Interval, Option<[Interval; 2]>), CertError> {
        let pt = Interval::point;
        let mid = p.map(|x| 0.5 * (x.lo() + x.hi()));
        let half = p.map(|x| x.hi() - x.lo());
        let reach = f::hypot(half[0], half[1]).map_err(num)?;
        let (_, d2, _) = self.nearest(mid);
        let least = f::sqrt(d2).map_err(num)?;
        // No other piece can be the nearest anywhere in the box; the last term is far above the rounding.
        let limit = least + 2.0 * reach + 1e-12;
        let mut near = Vec::new();
        self.visit(mid, limit * limit, |i| {
            if self.piece(i, mid).0 <= limit * limit {
                near.push(i);
            }
            limit * limit
        });
        let mut all: Option<Interval> = None;
        // The one place where the feet of all pieces are: a piece's inside, or a corner.
        let mut foot: Option<Option<(bool, usize)>> = None;
        for &i in &near {
            let s = self.pieces.get(i).ok_or(cb("nominal"))?;
            let (corner, end) = self.end(i, true).map_err(|_| cb("nominal"))?;
            let w = [p[0].sub(pt(s.a[0])?)?, p[1].sub(pt(s.a[1])?)?];
            let d = [pt(end[0])?.sub(pt(s.a[0])?)?, pt(end[1])?.sub(pt(s.a[1])?)?];
            let len = d[0].sqr()?.add(d[1].sqr()?)?.sqrt()?;
            let along = w[0].mul(d[0])?.add(w[1].mul(d[1])?)?.div(len)?;
            let across = d[0].mul(w[1])?.sub(d[1].mul(w[0])?)?.div(len)?;
            let beyond = along.sub(len)?;
            let (dist, place) = if along.lo() >= 0.0 && beyond.hi() <= 0.0 {
                (
                    Interval::new(
                        if across.lo() > 0.0 {
                            across.lo()
                        } else if across.hi() < 0.0 {
                            -across.hi()
                        } else {
                            0.0
                        },
                        across.mag(),
                    )?,
                    Some((true, i)),
                )
            } else {
                let over = |x: Interval| {
                    Interval::new(if x.lo() > 0.0 { x.lo() } else { 0.0 }, if x.hi() > 0.0 { x.hi() } else { 0.0 })
                };
                let (a, b) = (over(along.neg())?, over(beyond)?);
                let place = if along.hi() <= 0.0 {
                    Some((false, i))
                } else if beyond.lo() >= 0.0 {
                    Some((false, corner))
                } else {
                    None
                };
                (a.sqr()?.add(b.sqr()?)?.add(across.sqr()?)?.sqrt()?, place)
            };
            all = Some(match all {
                None => dist,
                Some(x) => Interval::new(
                    total_min(x.lo(), dist.lo()).map_err(num)?,
                    total_min(x.hi(), dist.hi()).map_err(num)?,
                )?,
            });
            foot = Some(match foot {
                None => place,
                Some(x) if x == place => x,
                _ => None,
            });
        }
        let dist = all.ok_or(cb("nominal"))?;
        let here = self.near(mid).map_err(|_| cb("nominal"))?;
        // The side can change only where the curve itself is in the box.
        if dist.lo() <= 0.0 || least <= 2.0 * reach {
            return Ok((Interval::new(-dist.hi(), dist.hi())?, None));
        }
        // Beyond the end of an open curve the side changes on the line through the last piece.
        for (i, last) in [(0, false), (self.pieces.len().saturating_sub(1), true)] {
            if self.closed || !near.contains(&i) {
                continue;
            }
            let s = self.pieces.get(i).ok_or(cb("nominal"))?;
            let v = self.end(i, last).map_err(|_| cb("nominal"))?.1;
            let side = p[0].sub(pt(v[0])?)?.mul(pt(s.n[0])?)?.add(p[1].sub(pt(v[1])?)?.mul(pt(s.n[1])?)?)?;
            if side.lo() <= 0.0 && side.hi() >= 0.0 {
                return Ok((Interval::new(-dist.hi(), dist.hi())?, None));
            }
        }
        let signed = if here.d < 0.0 { dist.neg() } else { dist };
        let slope = match foot.flatten() {
            Some((true, i)) => {
                let s = self.pieces.get(i).ok_or(cb("nominal"))?;
                let (_, end) = self.end(i, true).map_err(|_| cb("nominal"))?;
                let d = [pt(end[0])?.sub(pt(s.a[0])?)?, pt(end[1])?.sub(pt(s.a[1])?)?];
                let len = d[0].sqr()?.add(d[1].sqr()?)?.sqrt()?;
                let d = [d[0].div(len)?, d[1].div(len)?];
                Some(if self.left { [d[1].neg(), d[0]] } else { [d[1], d[0].neg()] })
            }
            Some((false, corner)) => {
                let v = match self.pieces.get(corner) {
                    Some(s) => s.a,
                    None => self.end(corner.saturating_sub(1), true).map_err(|_| cb("nominal"))?.1,
                };
                Some([p[0].sub(pt(v[0])?)?.div(signed)?, p[1].sub(pt(v[1])?)?.div(signed)?])
            }
            None => None,
        };
        Ok((signed, slope))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// A star with 60 corners, closed and open, against every piece looked at alone.
    #[test]
    fn against_every_piece() {
        let points: Vec<V2> = (0..60)
            .map(|i| {
                let (a, r) = (0.1047 * f64::from(i), if i % 2 == 0 { 1.0 } else { 0.7 });
                [r * a.cos(), r * a.sin()]
            })
            .collect();
        let inside = |p: V2| {
            let mut odd = false;
            for i in 0..60 {
                let (a, b) = (points[i], points[(i + 1) % 60]);
                if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
                    odd = !odd;
                }
            }
            odd
        };
        let back: Vec<V2> = points.iter().rev().copied().collect();
        for (list, closed) in [(&points, true), (&back, true), (&points, false)] {
            let c = Curve::new(list, closed).unwrap();
            for i in 0..2500 {
                let p = [f64::from(i % 50) / 20.0 - 1.21, f64::from(i / 50) / 20.0 - 1.23];
                let n = if closed { 60 } else { 59 };
                let least = (0..n).map(|i| {
                    let (a, b) = (list[i], list[(i + 1) % 60]);
                    let d = sub(b, a);
                    let t = (dot(sub(p, a), d) / dot(d, d)).clamp(0.0, 1.0);
                    (p[0] - a[0] - t * d[0]).hypot(p[1] - a[1] - t * d[1])
                });
                let least = least.fold(f64::INFINITY, f64::min);
                let near = c.near(p).unwrap();
                assert!((near.d.abs() - least).abs() < 1e-14, "{p:?} {near:?} {least}");
                if closed {
                    assert_eq!(near.d < 0.0, inside(p), "{p:?} {near:?}");
                }
            }
        }
        // A quarter of the outline has points: 15 of 60 pieces.
        let c = Curve::new(&points, true).unwrap();
        let some: Vec<V2> = (0..150)
            .map(|i| {
                let (k, t) = (i / 10, f64::from(i as u32 % 10) / 10.0 + 0.05);
                let (a, b) = (points[k], points[k + 1]);
                [a[0] + t * (b[0] - a[0]), a[1] + t * (b[1] - a[1])]
            })
            .collect();
        let part = c.covered(&some, 0.02).unwrap();
        assert!((part - 0.25).abs() < 0.005, "{part}");
        assert!(Curve::new(&[[0.0; 2], [0.0; 2]], false).is_err() && Curve::new(&points[..1], false).is_err());
        assert!(Curve::new(&[[0.0; 2], [1.0, 0.0], [2.0, 0.0]], true).is_err());
    }
}
