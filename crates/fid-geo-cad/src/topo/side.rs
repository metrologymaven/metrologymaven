//! Which side of its loops a face lies on. Helper of [`trim`](super::trim) and [`valid`](super::valid)
//! (spec node `GEO.CAD.TOPO.TRIM`).
//!
//! # The loops of a face on a periodic surface
//!
//! The material lies left of every loop (right for a `Reversed` face). Along a line on which one
//! parameter `p` is constant the boundary must then enter and leave the material by turns.
//! [`loops_agree`] draws such a line through each loop, in the middle of one of its longest
//! segments along `p`, and looks at every crossing with it. Two loops do not cross each other (that is
//! a defect of its own), so what holds on one line through a loop holds all along it. Two
//! crossings nearer to each other than what the curve tolerance can move them have no order; then
//! another segment is tried, [`LINES`] in all.
//!
//! Determinism: D0, KNP-1, as `trim`.

use core::f64::consts::FRAC_PI_2;

use fid_geo_nurbs::AnalyticSurface;

use super::pcurve::{floor, larger, Surf};
use super::trim::TrimSeg;

/// Lines tried through one loop.
const LINES: usize = 8;
/// Most strips of [`Strips`], and most of them that one segment is entered in.
const MAX_STRIPS: usize = 4096;
const WIDE: f64 = 64.0;
/// Two crossings are told apart when they are farther from each other than this many times what
/// the curve tolerance can do.
const CLEAR: f64 = 4.0;
/// `2^-40`: the surface comes to a point where `|S_p|` is this small beside `|S_n|`.
const POINT: f64 = 1.0 / 1_099_511_627_776.0;

fn abs(x: f64) -> f64 {
    x.abs()
}

/// Why the side of a face is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fault {
    /// The loop at this place has material on neither or on both of its sides.
    Disagree(usize),
    /// No line through the loop at this place tells its crossings apart.
    Unclear,
}

/// A crossing of the boundary with a line of constant `p`.
pub(crate) struct Hit {
    pub n: f64,
    pub enters: bool,
    /// How far the curve tolerance can move it.
    by: f64,
}

/// Whether two crossings `gap` apart cannot change places.
fn clear(gap: f64, a: &Hit, b: &Hit) -> bool {
    gap > CLEAR * (a.by + b.by)
}

/// The boundary as the side of a face needs it.
pub(crate) struct View<'a> {
    pub s: Surf<'a>,
    pub cycle: &'a [TrimSeg],
    pub reversed: bool,
    pub periods: [Option<f64>; 2],
    pub domain: [(f64, f64); 2],
    pub tol: f64,
}

impl View<'_> {
    fn speeds(&self, uv: [f64; 2]) -> Option<[f64; 2]> {
        let mut at = uv;
        for (i, x) in at.iter_mut().enumerate() {
            if self.periods[i].is_none() {
                let (lo, hi) = self.domain[i];
                if *x < lo {
                    *x = lo;
                } else if *x > hi {
                    *x = hi;
                }
            }
        }
        self.s.speeds(at)
    }

    /// The crossings of `segments` with the line `p = at` in all its copies, in ascending order along `n`
    /// (within one period where `n` has one).
    pub fn hits<'s>(&self, p: usize, at: f64, segments: impl Iterator<Item = &'s TrimSeg>) -> Option<Vec<Hit>> {
        let (n, period) = (1 - p, self.periods[p]?);
        let mut out = Vec::new();
        for g in segments {
            let dp = g.b[p] - g.a[p];
            let (lo, hi) = if dp < 0.0 { (g.b[p], g.a[p]) } else { (g.a[p], g.b[p]) };
            let mut k = floor((lo - at) / period);
            // A segment is at most the width of the face, a few periods.
            while at + k * period < hi {
                let line = at + k * period;
                k += 1.0;
                if line < lo {
                    continue;
                }
                let slope = (g.b[n] - g.a[n]) / dp;
                let place = g.a[n] + (line - g.a[p]) * slope;
                let mut uv = [line; 2];
                uv[n] = place;
                let speed = self.speeds(uv)?;
                let mut by = self.tol / speed[n];
                if slope != 0.0 {
                    by += abs(slope) * (self.tol / speed[p]);
                }
                let n_in = self.periods[n].map_or(place, |q| place - floor(place / q) * q);
                out.push(Hit { n: n_in, enters: ((dp > 0.0) == (p == 0)) != self.reversed, by });
            }
        }
        out.sort_by(|a, b| a.n.total_cmp(&b.n));
        Some(out)
    }

    /// Whether the crossings enter and leave by turns; `None` when their order is not clear.
    pub fn turns(&self, p: usize, hits: &[Hit]) -> Option<bool> {
        let mut good = true;
        for w in hits.windows(2) {
            let [a, b] = w else { continue };
            if !clear(b.n - a.n, a, b) {
                return None;
            }
            good &= a.enters != b.enters;
        }
        if let (Some(q), Some(a), Some(b)) = (self.periods[1 - p], hits.last(), hits.first()) {
            if !clear((b.n + q) - a.n, a, b) {
                return None;
            }
            good &= a.enters != b.enters;
        }
        Some(good)
    }

    /// The middle of the widest gap between two crossings of the line `p = at`, or a point beside the only
    /// one, and whether it is material.
    fn beside(&self, p: usize, at: f64, hits: &[Hit]) -> Option<([f64; 2], bool)> {
        let n = 1 - p;
        let mut best: Option<(f64, f64, bool)> = None;
        let mut take = |lo: f64, hi: f64, inside: bool| {
            if best.map_or(true, |b| hi - lo > b.1) {
                best = Some(((lo + hi) * 0.5, hi - lo, inside));
            }
        };
        for w in hits.windows(2) {
            if let [a, b] = w {
                take(a.n, b.n, a.enters);
            }
        }
        let (first, last) = (hits.first()?, hits.last()?);
        match self.periods[n] {
            Some(q) => take(last.n, first.n + q, last.enters),
            None => {
                let (lo, hi) = self.domain[n];
                if first.n > lo {
                    take(if lo.is_finite() { lo } else { first.n - 1.0 }, first.n, !first.enters);
                }
                if hi > last.n {
                    take(last.n, if hi.is_finite() { hi } else { last.n + 1.0 }, last.enters);
                }
            }
        }
        let (place, _, inside) = best?;
        let mut uv = [at; 2];
        uv[n] = place;
        Some((uv, inside))
    }
}

/// The longest segments of a loop along `p`, at most [`LINES`].
fn longest(row: &[TrimSeg], p: usize) -> Vec<&TrimSeg> {
    let mut out: Vec<&TrimSeg> = Vec::with_capacity(LINES + 1);
    let long = |g: &TrimSeg| abs(g.b[p] - g.a[p]);
    for g in row.iter().filter(|g| long(g) > 0.0) {
        let place = out.iter().position(|o| long(g) > long(o)).unwrap_or(out.len());
        if place < LINES {
            out.insert(place, g);
            out.truncate(LINES);
        }
    }
    out
}

/// The segments of the cycle by where they lie along `p`, so that a line of constant `p` meets few of
/// them: a face with a thousand holes asks for a thousand lines.
struct Strips {
    lo: f64,
    period: f64,
    /// Per strip of the period the segments that reach into it, in the order of the cycle.
    strips: Vec<Vec<usize>>,
    /// Segments that reach into more than [`WIDE`] strips.
    wide: Vec<usize>,
}

impl Strips {
    fn new(view: &View<'_>, p: usize) -> Option<Strips> {
        let (lo, period) = (view.domain[p].0, view.periods[p]?);
        let count = (view.cycle.len() / 8).clamp(1, MAX_STRIPS);
        let mut out = Strips { lo, period, strips: vec![Vec::new(); count], wide: Vec::new() };
        for (i, g) in view.cycle.iter().enumerate() {
            let (a, b) = if g.a[p] < g.b[p] { (g.a[p], g.b[p]) } else { (g.b[p], g.a[p]) };
            // One strip more on either side: rounding never leaves a segment out.
            let (from, to) = (out.place(a) - 1.0, out.place(b) + 1.0);
            if to - from > WIDE {
                out.wide.push(i);
                continue;
            }
            let mut k = from;
            while k <= to {
                let at = out.strip(k);
                if let Some(s) = out.strips.get_mut(at).filter(|s| s.last() != Some(&i)) {
                    s.push(i);
                }
                k += 1.0;
            }
        }
        Some(out)
    }

    /// The number of the strip that holds `x`, counted on beyond the period.
    fn place(&self, x: f64) -> f64 {
        floor((x - self.lo) / self.period * self.strips.len() as f64)
    }

    /// The strip of a number.
    fn strip(&self, k: f64) -> usize {
        let n = self.strips.len() as f64;
        (k - floor(k / n) * n) as usize
    }

    /// The segments that can meet the line `at`, in the order of the cycle.
    fn near(&self, at: f64) -> Vec<usize> {
        let mut out = self.strips.get(self.strip(self.place(at))).cloned().unwrap_or_default();
        out.extend(&self.wide);
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// What the direction of a loop says.
pub(crate) struct Beside {
    /// The place of the loop.
    pub place: usize,
    /// A point beside it, and whether it is material.
    pub uv: [f64; 2],
    pub inside: bool,
    /// Whether the material goes on to the upper end of `n`, where `n` has no period.
    pub top: Option<bool>,
}

/// Whether every loop of the counted cycle has the material on its left (its right on a reversed
/// face), on a surface with a period (module docs).
///
/// Gives for each loop a point beside it and whether it is material by the direction of that loop:
/// loops that no line has in common can still contradict each other.
pub(crate) fn loops_agree(view: &View<'_>) -> Result<Vec<Beside>, Fault> {
    let mut out = Vec::new();
    let mut strips = [None, None];
    for row in view.cycle.chunk_by(|a, b| a.loop_ix == b.loop_ix) {
        let Some(place) = row.first().map(|g| g.loop_ix) else { continue };
        if row.iter().all(|g| g.seam) {
            // Nothing but the joints between seams: no curve.
            continue;
        }
        let mut found = None;
        for p in (0..2).filter(|&p| view.periods[p].is_some()) {
            if strips[p].is_none() {
                strips[p] = Strips::new(view, p);
            }
            let Some(strips) = &strips[p] else { return Err(Fault::Unclear) };
            for g in longest(row, p) {
                let line = (g.a[p] + g.b[p]) * 0.5;
                let near = strips.near(line);
                let segments = near.iter().filter_map(|&i| view.cycle.get(i));
                let hits = view.hits(p, line, segments).ok_or(Fault::Unclear)?;
                match view.turns(p, &hits) {
                    Some(true) => {
                        let top = hits.last().filter(|_| view.periods[1 - p].is_none()).map(|h| h.enters);
                        let beside = |(uv, inside)| Beside { place, uv, inside, top };
                        found = view.beside(p, line, &hits).map(beside);
                    }
                    Some(false) => return Err(Fault::Disagree(place)),
                    None => continue,
                }
                break;
            }
            if found.is_some() {
                break;
            }
        }
        out.push(found.ok_or(Fault::Unclear)?);
    }
    Ok(out)
}

/// Whether the surface comes to an end by itself at the lower and at the upper end of `n`, seen
/// from the boundary: in a pole, an apex or, on a NURBS surface, the end of its domain
/// (`point`: only where that is one point).
pub(crate) fn ends(view: &View<'_>, p: usize, point: bool) -> [Option<f64>; 2] {
    let n = 1 - p;
    match view.s {
        Surf::A(AnalyticSurface::Sphere(_)) => [Some(-FRAC_PI_2), Some(FRAC_PI_2)],
        Surf::A(AnalyticSurface::Cone(_)) => {
            let Some(apex) = view.s.poles().first().map(|(uv, _)| uv[1]) else { return [None, None] };
            let (mut above, mut below) = (0.0, 0.0);
            for g in view.cycle {
                for v in [g.a[n] - apex, g.b[n] - apex] {
                    above = larger(above, v);
                    below = larger(below, 0.0 - v);
                }
            }
            if above >= below {
                [Some(apex), None]
            } else {
                [None, Some(apex)]
            }
        }
        Surf::A(_) => [None, None],
        Surf::N(_) => {
            let ((lo, hi), (p0, p1)) = (view.domain[n], view.domain[p]);
            [lo, hi].map(|e| {
                let one = |t: f64| {
                    let mut uv = [e; 2];
                    uv[p] = p0 + (p1 - p0) * t;
                    view.speeds(uv).is_some_and(|s| s[p] <= POINT * s[n])
                };
                (!point || [0.125, 0.375, 0.875].into_iter().all(one)).then_some(e)
            })
        }
    }
}
