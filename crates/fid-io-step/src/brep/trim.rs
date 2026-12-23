//! The trimming curve of an edge on a surface, as a piecewise cubic over the edge parameter.
//!
//! GEO.CAD.TOPO.PCURVE derives trimming curves by a certified global inversion of every sample.
//! That is right and slow on B-spline surfaces, and it refuses an edge that lies off its surface.
//! Here one global inversion starts a run of local ones along the edge, and what counts is
//! measured in space: the distance between the surface at the trimming curve and the edge.
//!
//! **Rule.** The edge range is halved until on every piece the cubic through the parameters at
//! 0, 1/3, 2/3 and 1 stays, at [`CHECKS`] points between them, within `tol` of the edge, or
//! within `tol` more than the edge itself is from the surface there. The largest distance
//! measured is returned.
//!
//! Beside a narrow rounding the nearest place on the surface can jump from one side to the other
//! while the edge goes on. No curve close to all these places can be cut with, so the rule is tried
//! with the next larger one of [`TOLS_M`], until the curve goes round in pieces that
//! GEO.CAD.TOPO.TRIM can turn into chords.

use core::f64::consts::TAU;

use fid_geo_cad::{Curve2, CurveDef, SurfaceDef, DEFAULT_TOL_M};
use fid_geo_nurbs::{
    invert_surface, AnalyticSurface, Curve, InvertError, NurbsCurve, NurbsCurveParts, NurbsSurface, Surface,
    SurfaceDerivs, Uniqueness,
};

use super::edge::dist;
use crate::geom::place::{dot, sub};

/// Largest distance of an edge from its surface at which it is still trimmed, metres. A larger
/// one leaves the coedge without a trimming curve, which the validation reports.
pub(super) const MAX_TRIM_M: f64 = 1e-4;
/// How much further from the edge than the nearest place its trimming curve may lie, metres: that of
/// a comparison, and more only where there is no curve with it.
const TOLS_M: [f64; 5] = [DEFAULT_TOL_M, 1e-5, 3e-5, 1e-4, 2e-4];
/// Steps along an edge at which its distance from the surface is looked at.
const LOOKS: usize = 16;
/// Pieces before any halving, and halvings of one of them.
const PIECES: usize = 4;
const MAX_DEPTH: u32 = 10;
/// Points of a piece at which the cubic is measured, as fractions.
const CHECKS: [f64; 5] = [1.0 / 12.0, 1.0 / 6.0, 0.5, 5.0 / 6.0, 11.0 / 12.0];
/// Steps of one local inversion.
const MAX_NEWTON: usize = 24;
/// A parameter closer than this, relative to the period, to the seam of a closed surface is on it.
const SEAM_REL: f64 = 1e-11;
/// Squared ratio of the two derivatives below which a direction is singular (a pole).
const SINGULAR2: f64 = 1e-20;
/// A circle around a pole that is shorter than this, in metres, is the pole.
const POLE_M: f64 = 1e-9;

/// Farther than this, in metres, the foot is looked for on the whole surface again.
const FAR_M: f64 = 5e-5;

/// Halvings of a first piece that TRIM can make when it turns a trimming curve into chords: 16 chords
/// for the whole and 12 halvings of each, and how near such a chord has to be, in metres (a little less).
const CHORDS: u32 = 14;
const FLAT_M: f64 = 2e-9;

enum On<'a> {
    Analytic(&'a AnalyticSurface),
    Nurbs(&'a NurbsSurface),
}

/// The foot of a point of the edge.
#[derive(Clone, Copy)]
struct Foot {
    uv: [f64; 2],
    distance: f64,
    /// Which coordinate the point does not determine.
    free: [bool; 2],
}

struct Trimmer<'a> {
    on: On<'a>,
    periods: [Option<f64>; 2],
    lower: [f64; 2],
    curve: &'a CurveDef,
}

fn wrap(x: f64, lo: f64, period: Option<f64>) -> f64 {
    match period {
        Some(p) => {
            let r = x - ((x - lo) / p).floor() * p;
            if r < lo {
                lo
            } else if r > lo + p {
                lo + p
            } else {
                r
            }
        }
        None => x,
    }
}

impl<'a> Trimmer<'a> {
    fn new(surface: &'a SurfaceDef, curve: &'a CurveDef) -> Option<Trimmer<'a>> {
        if let Some(a) = surface.as_analytic() {
            let periods = match a {
                AnalyticSurface::Plane(_) => [None, None],
                AnalyticSurface::Torus(_) => [Some(TAU), Some(TAU)],
                _ => [Some(TAU), None],
            };
            return Some(Trimmer { on: On::Analytic(a), periods, lower: [0.0; 2], curve });
        }
        let n = surface.as_nurbs()?;
        let ((u0, u1), (v0, v1)) = n.domain();
        let periods = [n.periodic_u().then_some(u1 - u0), n.periodic_v().then_some(v1 - v0)];
        Some(Trimmer { on: On::Nurbs(n), periods, lower: [u0, v0], curve })
    }

    fn edge(&self, t: f64) -> Option<[f64; 3]> {
        match (self.curve.as_analytic(), self.curve.as_nurbs()) {
            (Some(a), _) => a.eval(t, 0).ok().map(|d| d.p),
            (_, Some(n)) => n.eval(t, 0).ok().map(|d| d.p),
            _ => None,
        }
    }

    fn eval(&self, uv: [f64; 2], order: usize) -> Option<SurfaceDerivs> {
        match self.on {
            On::Analytic(a) => a.eval(uv[0], uv[1], order).ok(),
            On::Nurbs(n) => {
                let ((u0, u1), (v0, v1)) = n.domain();
                let u = wrap(uv[0], u0, self.periods[0]).clamp(u0, u1);
                let v = wrap(uv[1], v0, self.periods[1]).clamp(v0, v1);
                n.eval(u, v, order).ok()
            }
        }
    }

    /// `[free u, free v]`: a direction in which the surface does not move there.
    fn free(&self, d: &SurfaceDerivs) -> [bool; 2] {
        let (Some(su), Some(sv)) = (d.su, d.sv) else { return [false; 2] };
        let (a, b) = (dot(su, su), dot(sv, sv));
        // Half a turn moves the point by less than what counts: the digits of a file put an edge that starts
        // at a pole this far beside it, and its azimuth there is that of the rounding.
        let still = |d2: f64, period: Option<f64>| period.is_some_and(|p| d2 * p * p <= POLE_M * POLE_M);
        [a <= SINGULAR2 * b || still(a, self.periods[0]), b <= SINGULAR2 * a || still(b, self.periods[1])]
    }

    /// The foot of `q` from the parameters `from`, by damped Gauss-Newton steps.
    fn local(&self, n: &NurbsSurface, q: [f64; 3], from: [f64; 2]) -> Option<Foot> {
        let ((u0, u1), (v0, v1)) = n.domain();
        let keep = |uv: [f64; 2]| {
            [
                if self.periods[0].is_some() { uv[0] } else { uv[0].clamp(u0, u1) },
                if self.periods[1].is_some() { uv[1] } else { uv[1].clamp(v0, v1) },
            ]
        };
        let mut uv = keep(from);
        let mut d = self.eval(uv, 1)?;
        let mut far = dist(d.p, q);
        for _ in 0..MAX_NEWTON {
            let (su, sv, r) = (d.su?, d.sv?, sub(q, d.p));
            let (a, b, c) = (dot(su, su), dot(su, sv), dot(sv, sv));
            let (e, f) = (dot(su, r), dot(sv, r));
            // A coordinate at the end of its range that wants to leave it stays there.
            let held = |x: f64, lo: f64, hi: f64, g: f64, periodic: bool| {
                !periodic && ((x <= lo && g < 0.0) || (x >= hi && g > 0.0))
            };
            let hold_u = a <= SINGULAR2 * c || held(uv[0], u0, u1, e, self.periods[0].is_some());
            let hold_v = c <= SINGULAR2 * a || held(uv[1], v0, v1, f, self.periods[1].is_some());
            let det = a * c - b * b;
            let mut step = match (hold_u, hold_v) {
                (true, true) => break,
                (true, false) => [0.0, f / c],
                (false, true) => [e / a, 0.0],
                (false, false) if det > 1e-14 * a * c => [(c * e - b * f) / det, (a * f - b * e) / det],
                (false, false) => [e / a, 0.0],
            };
            let mut moved = false;
            for _ in 0..12 {
                let next = keep([uv[0] + step[0], uv[1] + step[1]]);
                let there = self.eval(next, 1)?;
                let new = dist(there.p, q);
                if new < far {
                    moved = next != uv;
                    uv = next;
                    d = there;
                    far = new;
                    break;
                }
                step = [0.5 * step[0], 0.5 * step[1]];
            }
            if !moved {
                break;
            }
        }
        Some(Foot { uv, distance: far, free: self.free(&d) })
    }

    /// The foot of `q`, found from the whole surface.
    fn global(&self, q: [f64; 3]) -> Option<Foot> {
        match self.on {
            On::Analytic(a) => {
                let f = a.invert(q).ok()?;
                let mut free = self.free(&self.eval([f.u, f.v], 1)?);
                if f.uniqueness == Uniqueness::NonUnique {
                    // On the axis of the surface the azimuth is open; the rest of the foot holds.
                    free[0] = true;
                }
                Some(Foot { uv: [f.u, f.v], distance: f.distance, free })
            }
            On::Nurbs(n) => {
                let i = match invert_surface(n, q) {
                    Ok(i) | Err(InvertError::NonConvergence { best: i }) => i,
                    Err(_) => return None,
                };
                let free = self.free(&self.eval([i.u, i.v], 1)?);
                Some(Foot { uv: [i.u, i.v], distance: i.distance, free })
            }
        }
    }

    /// The foot of the edge at `t`, continued from the foot `near`.
    fn foot(&self, t: f64, near: [f64; 2]) -> Option<Foot> {
        let q = self.edge(t)?;
        let mut f = match self.on {
            On::Analytic(_) => self.global(q)?,
            On::Nurbs(n) => {
                let f = self.local(n, q, near)?;
                // Beside a narrow rounding the nearest place can be on its other side by now.
                match (f.distance > FAR_M).then(|| self.global(q)).flatten() {
                    Some(g) if g.distance < 0.9 * f.distance => g,
                    _ => f,
                }
            }
        };
        for k in 0..2 {
            if f.free[k] {
                f.uv[k] = near[k];
                continue;
            }
            if let Some(p) = self.periods[k] {
                f.uv[k] += ((near[k] - f.uv[k]) / p).round() * p;
                let seam = self.lower[k] + ((f.uv[k] - self.lower[k]) / p).round() * p;
                if (f.uv[k] - seam).abs() <= SEAM_REL * p {
                    f.uv[k] = seam;
                }
            }
        }
        Some(f)
    }

    fn away(&self, uv: [f64; 2], t: f64) -> Option<f64> {
        let d = dist(self.eval(uv, 0)?.p, self.edge(t)?);
        d.is_finite().then_some(d)
    }
}

/// One piece `[t0, t1]` with its four Bezier points.
type Piece = (f64, f64, [[f64; 2]; 4]);

/// Bernstein form of the cubic through `p` at 0, 1/3, 2/3 and 1.
fn through(p: [[f64; 2]; 4]) -> [[f64; 2]; 4] {
    let f = |k: usize| {
        let (a, b, c, d) = (p[0][k], p[1][k], p[2][k], p[3][k]);
        // Differences to the first point, so that a coordinate that does not change stays exact.
        let (b, c, d) = (b - a, c - a, d - a);
        (a + (18.0 * b - 9.0 * c + 2.0 * d) / 6.0, a + (18.0 * c - 9.0 * b - 5.0 * d) / 6.0)
    };
    let (u, v) = (f(0), f(1));
    [p[0], [u.0, v.0], [u.1, v.1], p[3]]
}

fn bezier(b: &[[f64; 2]; 4], s: f64) -> [f64; 2] {
    let r = 1.0 - s;
    let w = [r * r * r, 3.0 * r * r * s, 3.0 * r * s * s, s * s * s];
    [0, 1].map(|k| w[0] * b[0][k] + w[1] * b[1][k] + w[2] * b[2][k] + w[3] * b[3][k])
}

/// The trimming curve of `curve` over `range` on `surface`, with the largest distance between
/// the two in space, as near to the edge as it can be had. `None` when the edge is farther than
/// [`MAX_TRIM_M`] from the surface.
pub(super) fn trim(surface: &SurfaceDef, curve: &CurveDef, range: [f64; 2]) -> Option<(Curve2, f64)> {
    let [first, others @ ..] = TOLS_M;
    if let Some(made) = within(surface, curve, range, first, MAX_TRIM_M) {
        return Some(made);
    }
    // No tolerance helps an edge that is too far off somewhere.
    let on = Trimmer::new(surface, curve)?;
    for k in 0..=LOOKS {
        let t = if k == LOOKS { range[1] } else { range[0] + (range[1] - range[0]) * k as f64 / LOOKS as f64 };
        if on.global(on.edge(t)?)?.distance > MAX_TRIM_M {
            return None;
        }
    }
    others.iter().find_map(|&tol| within(surface, curve, range, tol, MAX_TRIM_M))
}

/// The trimming curve of `curve` over `range` on `surface`, with the largest distance between
/// the two in space. `None` when it cannot be had with at most `MAX_DEPTH` halvings, or when the
/// edge is farther than `limit` from the surface.
fn within(surface: &SurfaceDef, curve: &CurveDef, range: [f64; 2], tol: f64, limit: f64) -> Option<(Curve2, f64)> {
    let on = Trimmer::new(surface, curve)?;
    let [t0, t1] = range;
    let at = |k: usize| if k == PIECES { t1 } else { t0 + (t1 - t0) * k as f64 / PIECES as f64 };
    // Start in the middle of the edge, where neither end of the edge is a pole, and walk to t0.
    let mut start = None;
    for part in [0.47, 0.31, 0.73] {
        let t = t0 + (t1 - t0) * part;
        let f = on.global(on.edge(t)?)?;
        if f.free == [false; 2] {
            start = Some((t, f.uv));
            break;
        }
    }
    let (tm, mut near) = start?;
    let steps = 32;
    for k in 1..=steps {
        near = on.foot(tm + (t0 - tm) * k as f64 / steps as f64, near)?.uv;
    }
    let mut out: Vec<Piece> = Vec::new();
    let mut worst = 0.0f64;
    let mut stack: Vec<(f64, f64, u32)> = (0..PIECES).rev().map(|k| (at(k), at(k + 1), 0)).collect();
    // The end of the last piece: where the next one starts, exactly.
    let mut joint = near;
    let mut first = true;
    while let Some((a, b, depth)) = stack.pop() {
        let h = b - a;
        let mid = a + 0.5 * h;
        if !(a < mid && mid < b) {
            return None;
        }
        let (ta, tb) = (a + h / 3.0, a + 2.0 * h / 3.0);
        let mut p = [joint; 4];
        let mut open = [[false; 2]; 4];
        for (i, t) in [a, ta, tb, b].into_iter().enumerate() {
            let near = if i == 0 { joint } else { p[i - 1] };
            let f = on.foot(t, near)?;
            p[i] = f.uv;
            open[i] = f.free;
        }
        for k in 0..2 {
            // A pole leaves one coordinate open: it continues what the other points say.
            if open[0][k] && !open[1][k] {
                p[0][k] = 3.0 * p[1][k] - 3.0 * p[2][k] + p[3][k];
            }
            if open[3][k] && !open[2][k] {
                p[3][k] = 3.0 * p[2][k] - 3.0 * p[1][k] + p[0][k];
            }
            if !first && !open[0][k] {
                p[0][k] = joint[k];
            }
        }
        let c = through(p);
        let mut fits = true;
        let mut here = 0.0f64;
        for s in CHECKS {
            let t = a + s * h;
            let uv = bezier(&c, s);
            let d = on.away(uv, t)?;
            here = here.max(d);
            if d > tol && d > on.foot(t, uv)?.distance + tol {
                fits = false;
                break;
            }
        }
        if fits && here > DEFAULT_TOL_M {
            // The foot jumps where the edge passes the middle of a rounding. A trimming curve that crosses
            // it in no time would be none that a face can be cut with: TRIM halves it so often, not more.
            let short = 1.0 / f64::from(1u32 << (CHORDS - depth.min(CHORDS)));
            for part in [0.0, 0.25, 0.5, 0.75, 1.0] {
                let from = part * (1.0 - short);
                let [q0, q, q1] = [0.0, 0.5, 1.0].map(|x| bezier(&c, from + x * short));
                let chord = on.eval([0, 1].map(|k| 0.5 * (q0[k] + q1[k])), 0)?.p;
                fits &= dist(on.eval(q, 0)?.p, chord) <= FLAT_M;
            }
        }
        if fits {
            for (uv, t) in [(p[0], a), (p[1], ta), (p[2], tb), (p[3], b)] {
                here = here.max(on.away(uv, t)?);
            }
        }
        if here > limit && fits {
            return None;
        }
        if fits {
            worst = worst.max(here);
            joint = p[3];
            first = false;
            out.push((a, b, c));
        } else if depth >= MAX_DEPTH {
            return None;
        } else {
            stack.push((mid, b, depth + 1));
            stack.push((a, mid, depth + 1));
        }
    }
    let mut knots = vec![t0; 4];
    let mut ctrl: Vec<[f64; 3]> = Vec::with_capacity(3 * out.len() + 1);
    for (k, (_, b, c)) in out.iter().enumerate() {
        for p in c.iter().skip(usize::from(k > 0)) {
            ctrl.push([p[0], p[1], 0.0]);
        }
        knots.extend([*b; 3]);
    }
    knots.push(t1);
    let c = NurbsCurve::new(NurbsCurveParts { degree: 3, knots, ctrl, weights: None, periodic: false }).ok()?;
    Some((Curve2::nurbs(c).ok()?, worst))
}
