//! The least-squares fit of a rounded box in a plane, shared by the slot
//! ([`crate::ls_slot`], `KRN.LSQ.PLAN2D.SLOT`) and the rectangle ([`crate::ls_rect`],
//! `KRN.LSQ.PLAN2D.RECT`).
//!
//! Both shapes are a box of half lengths `p` and `q` about a centre, turned by `theta` and grown by a
//! radius `r`: a slot has `q = 0` and `r` half its width, a sharp rectangle `r = 0`, a rounded one the
//! radius of its corners.
//!
//! # Pinned procedure
//!
//! 1. **Points.** Projected and checked as `ls_ell` rules 1 and 2 (the only constraint is the projection
//!    plane, the weights are uniform); everything below runs on the centred, scaled plane coordinates.
//! 2. **Distance.** With the local coordinates `x`, `y` of a point, `ex = |x| - p` and `ey = |y| - q`,
//!    the signed distance (positive outside) to the nearest place of the boundary is
//!    `hypot(ex, ey) - r` when both are positive and the larger of them less `r` otherwise. It is the
//!    distance to the nearest segment of `plan2d_assign`, whatever that segment is, so every evaluation
//!    assigns every point anew: there is no alternation between assigning and solving that could settle
//!    on an assignment which is not the nearest one. The leaves name such an alternation with at most
//!    20 rounds; this minimises the objective of their first requirement itself.
//! 3. **Start.** For [`SWEEP`] directions over the range of the shape's symmetry the bounding box of at
//!    most [`START_POINTS`] points (one of each of so many runs) gives a shape, and the one with the least sum of
//!    squares wins, ties by order; twice more about the winner, each time over two steps of the round
//!    before. The leaves name the principal axes, which a square does not have. A free corner radius
//!    starts from the best of [`CORNERS`] fractions of the shorter half side.
//! 4. **Solve.** One `fid_solv::nlls::solve` under `params.nlls`, with the normal at the foot of each
//!    point as the gradient of its distance.
//!    A point near a corner is nearest to one side or to the other, so there can be several local
//!    minima. Where the root mean square of the distances is more than [`ROUGH`] of the shorter half
//!    side, the solver starts again from shapes that are shorter, narrower, longer or wider by that
//!    root mean square and by its double, and turned by as much, from the best shape so far, until a
//!    round ([`ROUNDS`] at most) finds nothing less. Those starts can still miss the least one.
//! 5. **Under-sampled segments.** At the solution, or where the solver failed at the best shape that it
//!    evaluated, `plan2d_assign::assign` gives the segment of every point. A point counts for a segment
//!    when its foot is at least [`END`] of the segment's length from both ends: the last points of the
//!    neighbouring sides lie on a side that nobody measured, and do not define it. Fewer than
//!    `Profile2::default_min_points` is `UnderSampled`.
//!
//! # Determinism
//!
//! D0 as `ls_ell`: `fid_num` transcendentals and reductions, no FMA, no hash container, bounded loops,
//! no seed.

use core::cell::Cell;
use core::f64::consts::{FRAC_PI_2, PI};

use fid_num::{f, red, NumError};
use fid_solv::nlls::{self, NllsProblem, NllsResult};

use crate::contract::{
    check_points, Centred, Constraint, FitError, FitParams, Method, PointsView, Primitive, Weights, V2, V3,
};
use crate::ls_ell::norm_angle;
use crate::ls_lin::projection_frame;
use crate::plan2d_assign::{assign, AssignError, Assignment, Profile2, Seg2};

/// Directions of one round of the start (rule 3).
pub const SWEEP: usize = 64;
/// Most points of the start (rule 3).
pub const START_POINTS: usize = 1024;
/// Fractions of the shorter half side tried as the start of a free corner radius (rule 3).
pub const CORNERS: [f64; 5] = [0.05, 0.2, 0.4, 0.6, 0.8];
/// Part of a segment at each end where a foot does not count for it (rule 5) [unverified].
pub const END: f64 = 0.01;

/// Root mean square of the distances, as a part of the shorter half side, from which on the solver starts
/// again from other shapes (rule 4). Below it none of 450 random shapes had a lesser minimum.
pub const ROUGH: f64 = 1e-3;
/// Changes of the length, the width and the angle of those starts, in units of the root mean square.
const STARTS: [(f64, f64, f64); 12] = [
    (-1.0, 0.0, 0.0),
    (0.0, -1.0, 0.0),
    (-1.0, -1.0, 0.0),
    (1.0, 0.0, 0.0),
    (0.0, 1.0, 0.0),
    (1.0, -1.0, 0.0),
    (-1.0, 1.0, 0.0),
    (-2.0, 0.0, 0.0),
    (0.0, -2.0, 0.0),
    (0.0, 0.0, 1.0),
    (0.0, 0.0, -1.0),
    (1.0, 1.0, 0.0),
];
/// A lesser minimum is less by this part at least.
const LESS: f64 = 1e-9;
/// Most rounds of those starts.
pub const ROUNDS: usize = 4;

const OP: &str = "fit.ls_prof";

pub(crate) fn dom(detail: &'static str) -> NumError {
    NumError::Domain { op: OP, detail }
}

/// Which parameters are free. Lengths are in scaled units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    /// Centre, angle, `p`, and `r` unless it is given.
    Slot { r: Option<f64> },
    /// Centre, angle, the half sides `p + r` and `q + r`, and `r` unless it is given.
    Rect { r: Option<f64> },
}

/// A box of half lengths `p` and `q` about `c`, turned by `angle` and grown by `r`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Shape {
    pub c: V2,
    pub angle: f64,
    pub p: f64,
    pub q: f64,
    pub r: f64,
}

/// A shape with the sine and cosine of its angle.
struct Turned {
    s: Shape,
    sn: f64,
    cs: f64,
}

/// Distance, normal at the foot and place of a point, the last two in the shape's own frame.
struct Foot {
    d: f64,
    n: V2,
    at: V2,
}

impl Turned {
    fn new(s: Shape) -> Result<Turned, NumError> {
        Ok(Turned { s, sn: f::sin(s.angle)?, cs: f::cos(s.angle)? })
    }

    fn local(&self, u: f64, v: f64) -> V2 {
        let (du, dv) = (u - self.s.c[0], v - self.s.c[1]);
        [self.cs * du + self.sn * dv, self.cs * dv - self.sn * du]
    }

    /// Rule 2.
    fn foot(&self, u: f64, v: f64) -> Result<Foot, NumError> {
        let at = self.local(u, v);
        let (ex, ey) = (at[0].abs() - self.s.p, at[1].abs() - self.s.q);
        let (h, nx, ny) = if ex > 0.0 && ey > 0.0 {
            let h = f::hypot(ex, ey)?;
            (h, ex / h, ey / h)
        } else if ex > ey {
            (ex, 1.0, 0.0)
        } else {
            (ey, 0.0, 1.0)
        };
        let sign = |x: f64, n: f64| if x < 0.0 { -n } else { n };
        Ok(Foot { d: h - self.s.r, n: [sign(at[0], nx), sign(at[1], ny)], at })
    }
}

impl Kind {
    fn len(self) -> usize {
        match self {
            Kind::Slot { r: Some(_) } => 4,
            Kind::Slot { r: None } | Kind::Rect { r: Some(_) } => 5,
            Kind::Rect { r: None } => 6,
        }
    }

    fn shape(self, x: &[f64]) -> Result<Shape, NumError> {
        let made = |u, v, angle, p, q, r| Ok(Shape { c: [u, v], angle, p, q, r });
        match (self, x) {
            (Kind::Slot { r: None }, &[u, v, t, p, r]) => made(u, v, t, p, 0.0, r),
            (Kind::Slot { r: Some(r) }, &[u, v, t, p]) => made(u, v, t, p, 0.0, r),
            (Kind::Rect { r: None }, &[u, v, t, a, b, r]) => made(u, v, t, a - r, b - r, r),
            (Kind::Rect { r: Some(r) }, &[u, v, t, a, b]) => made(u, v, t, a - r, b - r, r),
            _ => Err(dom("param_count")),
        }
    }

    fn params(self, s: &Shape) -> Vec<f64> {
        let mut x = vec![s.c[0], s.c[1], s.angle];
        match self {
            Kind::Slot { .. } => x.push(s.p),
            Kind::Rect { .. } => x.extend([s.p + s.r, s.q + s.r]),
        }
        if matches!(self, Kind::Slot { r: None } | Kind::Rect { r: None }) {
            x.push(s.r);
        }
        x
    }

    /// The shape whose bounding box has the centre `c` and the half sides `a` along `angle` and `b`
    /// across; `None` for a slot that is shorter than wide.
    fn boxed(self, c: V2, angle: f64, a: f64, b: f64, corner: f64) -> Option<Shape> {
        match self {
            Kind::Slot { r } => {
                let r = r.unwrap_or(b);
                (a >= r).then_some(Shape { c, angle, p: a - r, q: 0.0, r })
            }
            Kind::Rect { r } => {
                let r = r.unwrap_or(corner * if a < b { a } else { b });
                Some(Shape { c, angle, p: a - r, q: b - r, r })
            }
        }
    }
}

struct Model<'a> {
    q: &'a [f64],
    kind: Kind,
    /// The least sum of squares that was evaluated, and where.
    best: Cell<(f64, Option<Shape>)>,
}

fn uv(q: &[f64]) -> impl Iterator<Item = V2> + '_ {
    q.chunks_exact(3).filter_map(|p| match p {
        [u, v, _] => Some([*u, *v]),
        _ => None,
    })
}

impl NllsProblem for Model<'_> {
    fn n_params(&self) -> usize {
        self.kind.len()
    }

    fn n_resid(&self) -> usize {
        self.q.len() / 3
    }

    fn eval(&self, x: &[f64], r: &mut [f64], j: &mut [f64]) -> Result<(), NumError> {
        let t = Turned::new(self.kind.shape(x)?)?;
        let rows = j.chunks_exact_mut(self.kind.len());
        for (([u, v], ri), row) in uv(self.q).zip(r.iter_mut()).zip(rows) {
            let Foot { d, n, at } = t.foot(u, v)?;
            *ri = d;
            let (gu, gv) = (t.sn * n[1] - t.cs * n[0], -(t.sn * n[0] + t.cs * n[1]));
            let gt = n[0] * at[1] - n[1] * at[0];
            let (nx, ny) = (n[0].abs(), n[1].abs());
            match (self.kind, row) {
                (Kind::Slot { r: None }, [a, b, c, d, e]) => (*a, *b, *c, *d, *e) = (gu, gv, gt, -nx, -1.0),
                (Kind::Slot { r: Some(_) }, [a, b, c, d]) => (*a, *b, *c, *d) = (gu, gv, gt, -nx),
                (Kind::Rect { r: None }, [a, b, c, d, e, g]) => {
                    (*a, *b, *c, *d, *e, *g) = (gu, gv, gt, -nx, -ny, (nx + ny) - 1.0);
                }
                (Kind::Rect { r: Some(_) }, [a, b, c, d, e]) => (*a, *b, *c, *d, *e) = (gu, gv, gt, -nx, -ny),
                _ => return Err(dom("jac_len")),
            }
        }
        let cost = red::sum_sq(r)?;
        if self.best.get().1.is_none() || cost < self.best.get().0 {
            self.best.set((cost, Some(t.s)));
        }
        Ok(())
    }
}

/// Rule 3.
fn start(q: &[f64], kind: Kind) -> Result<Shape, FitError> {
    let all: Vec<V2> = uv(q).collect();
    let some: Vec<V2> = crate::init::some_of(all.len(), START_POINTS)?.iter().map(|i| all[*i]).collect();
    let cost = |s: Shape| -> Result<f64, NumError> {
        let t = Turned::new(s)?;
        let mut d = Vec::with_capacity(some.len());
        for [u, v] in &some {
            d.push(t.foot(*u, *v)?.d);
        }
        red::sum_sq(&d)
    };
    let boxed = |angle: f64, corner: f64| -> Result<Option<Shape>, NumError> {
        let (sn, cs) = (f::sin(angle)?, f::cos(angle)?);
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for [u, v] in &some {
            for (k, x) in [cs * u + sn * v, cs * v - sn * u].into_iter().enumerate() {
                lo[k] = f::total_min(lo[k], x)?;
                hi[k] = f::total_max(hi[k], x)?;
            }
        }
        let [x, y] = [0.5 * (lo[0] + hi[0]), 0.5 * (lo[1] + hi[1])];
        let c = [cs * x - sn * y, sn * x + cs * y];
        Ok(kind.boxed(c, angle, 0.5 * (hi[0] - lo[0]), 0.5 * (hi[1] - lo[1]), corner))
    };
    let range = if matches!(kind, Kind::Slot { .. }) { PI } else { FRAC_PI_2 };
    let mut step = range / SWEEP as f64;
    let (mut from, mut best): (f64, Option<(f64, Shape)>) = (0.0, None);
    for _ in 0..3 {
        for i in 0..SWEEP {
            let Some(s) = boxed(from + step * i as f64, CORNERS[0])? else { continue };
            let c = cost(s)?;
            if best.is_none_or(|(b, _)| c < b) {
                best = Some((c, s));
            }
        }
        let Some((_, s)) = best else { break };
        from = s.angle - step;
        step *= 2.0 / SWEEP as f64;
    }
    // Only a slot with a given width can have no box as long as it is wide.
    let (mut least, mut out) =
        best.ok_or(FitError::IllConditionedMeasure { measure: "length_over_width", value: 0.0 })?;
    if matches!(kind, Kind::Rect { r: None }) {
        for corner in CORNERS {
            let Some(s) = boxed(out.angle, corner)? else { continue };
            let c = cost(s)?;
            if c < least {
                (least, out) = (c, s);
            }
        }
    }
    Ok(out)
}

/// The segments of `s` counter-clockwise from the side at negative `y`: side, arc (when `r > 0`), side at
/// positive `x` (when `q > 0`), arc, and so on.
pub(crate) fn profile(s: &Shape) -> Result<Profile2, FitError> {
    let t = Turned::new(*s)?;
    let at = |x: f64, y: f64| [s.c[0] + (t.cs * x - t.sn * y), s.c[1] + (t.sn * x + t.cs * y)];
    let mut out = Vec::with_capacity(8);
    if s.q == 0.0 {
        out.push(Seg2::Line { a: at(-s.p, -s.r), b: at(s.p, -s.r) });
        out.push(Seg2::Arc { c: at(s.p, 0.0), r: s.r, start: s.angle - FRAC_PI_2, sweep: PI });
        out.push(Seg2::Line { a: at(s.p, s.r), b: at(-s.p, s.r) });
        out.push(Seg2::Arc { c: at(-s.p, 0.0), r: s.r, start: s.angle + FRAC_PI_2, sweep: PI });
    } else {
        let (a, b) = (s.p + s.r, s.q + s.r);
        let sides = [
            ([-s.p, -b], [s.p, -b], [s.p, -s.q]),
            ([a, -s.q], [a, s.q], [s.p, s.q]),
            ([s.p, b], [-s.p, b], [-s.p, s.q]),
            ([-a, s.q], [-a, -s.q], [-s.p, -s.q]),
        ];
        for (k, (from, to, corner)) in sides.into_iter().enumerate() {
            out.push(Seg2::Line { a: at(from[0], from[1]), b: at(to[0], to[1]) });
            if s.r > 0.0 {
                let start = s.angle + FRAC_PI_2 * (k as f64 - 1.0);
                out.push(Seg2::Arc { c: at(corner[0], corner[1]), r: s.r, start, sweep: FRAC_PI_2 });
            }
        }
    }
    Profile2::new(out).map_err(from_assign)
}

fn from_assign(e: AssignError) -> FitError {
    match e {
        AssignError::UnderSampled { segment, required, actual } => FitError::UnderSampled { segment, required, actual },
        AssignError::InvalidProfile { reason, .. } => FitError::Num(dom(reason)),
        AssignError::Num(e) => FitError::Num(e),
    }
}

/// Rule 5: the assignment to the segments of `s`, each of which has enough points.
pub(crate) fn sampled(q: &[f64], s: &Shape, fixed_r: bool) -> Result<Assignment, FitError> {
    let points: Vec<V2> = uv(q).collect();
    let prof = profile(s)?;
    let out = assign(&points, &prof).map_err(from_assign)?;
    let t = Turned::new(*s)?;
    let mut counts = vec![0usize; prof.segments.len()];
    for ([u, v], seg) in points.into_iter().zip(&out.segment_of) {
        let [x, y] = t.local(u, v).map(f64::abs);
        // The place of the foot along its segment, 0 and 1 at the ends.
        let place = match prof.segments.get(*seg) {
            // The sides along x come first and third; with corners there is an arc after each.
            Some(Seg2::Line { .. }) => {
                let along_x = s.q == 0.0 || seg % (prof.segments.len() / 2) == 0;
                let (at, half) = if along_x { (x, s.p) } else { (y, s.q) };
                0.5 + 0.5 * (at / half)
            }
            Some(Seg2::Arc { .. }) if s.q == 0.0 => 0.5 + f::atan2(y, x - s.p)? / PI,
            _ => f::atan2(y - s.q, x - s.p)? / FRAC_PI_2,
        };
        if let Some(n) = counts.get_mut(*seg).filter(|_| (END..=1.0 - END).contains(&place)) {
            *n += 1;
        }
    }
    let need = prof.default_min_points(fixed_r);
    match counts.iter().zip(need).enumerate().find(|(_, (have, need))| *have < need) {
        Some((segment, (have, need))) => Err(FitError::UnderSampled { segment, required: need, actual: *have }),
        None => Ok(out),
    }
}

/// The projected points and the frame that they are in.
pub(crate) struct Planar {
    pub c: Centred,
    pub frame: (V3, V3, V3),
}

/// Rule 1.
pub(crate) fn planar(prim: Primitive, pts: &PointsView<'_>, params: &FitParams) -> Result<Planar, FitError> {
    params.validate(pts)?;
    if params.method != Method::LeastSquares {
        return Err(FitError::InvalidParams { field: "method" });
    }
    if !matches!(params.weights, Weights::Uniform) {
        return Err(FitError::InvalidParams { field: "weights" });
    }
    if params.constraints.iter().any(|c| !matches!(c, Constraint::ProjectionPlane { .. })) {
        return Err(FitError::InvalidParams { field: "constraints" });
    }
    let buf = crate::mcc_cvx::project(pts, params)?;
    let (c, _) = check_points(prim, &PointsView::new(&buf, None)?, &params.thresholds)?;
    Ok(Planar { c, frame: projection_frame(params)? })
}

/// The starts of rule 4 from other shapes about `res`.
fn again(q: &[f64], kind: Kind, params: &FitParams, mut res: NllsResult) -> Result<NllsResult, FitError> {
    let n = q.len() / 3;
    for _ in 0..ROUNDS {
        let s = kind.shape(&res.p)?;
        let mut r = vec![0.0; n];
        let mut j = vec![0.0; n * kind.len()];
        Model { q, kind, best: Cell::new((0.0, None)) }.eval(&res.p, &mut r, &mut j)?;
        let rms = red::norm2(&r)? / f::sqrt(n as f64)?;
        let (long, short) = if s.p + s.r > s.q + s.r { (s.p + s.r, s.q + s.r) } else { (s.q + s.r, s.p + s.r) };
        if rms.is_nan() || rms <= ROUGH * short {
            break;
        }
        let mut best: Option<NllsResult> = None;
        for (along, across, turn) in STARTS {
            let mut x = res.p.clone();
            if let [_, _, t, a, rest @ ..] = x.as_mut_slice() {
                *t += turn * rms / long;
                *a += along * rms;
                if let Some(b) = rest.first_mut() {
                    *b += across * rms;
                }
            }
            // A start that leads nowhere is no reason to refuse the fit that is there.
            let Ok(r) = nlls::solve(&Model { q, kind, best: Cell::new((0.0, None)) }, &x, &params.nlls) else {
                continue;
            };
            if r.cost < best.as_ref().unwrap_or(&res).cost * (1.0 - LESS) {
                best = Some(r);
            }
        }
        match best {
            Some(b) => res = b,
            None => break,
        }
    }
    Ok(res)
}

/// The solution of rule 4, not yet judged but for rule 5 when the solver failed.
pub(crate) fn solve(
    q: &[f64],
    kind: Kind,
    params: &FitParams,
    ok: impl Fn(&Shape) -> Result<(), FitError>,
) -> Result<(Shape, NllsResult), FitError> {
    let first = start(q, kind)?;
    ok(&first)?;
    let model = Model { q, kind, best: Cell::new((0.0, None)) };
    let res = nlls::solve(&model, &kind.params(&first), &params.nlls);
    let res = match res {
        Ok(r) => r,
        Err(e) => {
            if let Some(s) = model.best.get().1 {
                ok(&s)?;
                let fixed = matches!(kind, Kind::Slot { r: Some(_) } | Kind::Rect { r: Some(_) });
                if let Err(e @ FitError::UnderSampled { .. }) = sampled(q, &s, fixed) {
                    return Err(e);
                }
            }
            return Err(FitError::from_solver(e, &params.nlls));
        }
    };
    let res = again(q, kind, params, res)?;
    let mut s = kind.shape(&res.p)?;
    ok(&s)?;
    if matches!(kind, Kind::Rect { .. }) && s.p < s.q {
        (s.p, s.q, s.angle) = (s.q, s.p, s.angle + FRAC_PI_2);
    }
    s.angle = norm_angle(s.angle)?;
    if f::total_cmp(res.cond, params.thresholds.cond_max)? == core::cmp::Ordering::Greater {
        return Err(FitError::IllConditioned { cond: Some(res.cond) });
    }
    Ok((s, res))
}

/// The signed distances of the points from `s`, metres.
pub(crate) fn residuals(c: &Centred, s: &Shape) -> Result<Vec<f64>, FitError> {
    let t = Turned::new(*s)?;
    let mut out = Vec::with_capacity(c.len());
    for [u, v] in uv(c.xyz()) {
        out.push(c.map().inverse_length(t.foot(u, v)?.d)?);
    }
    Ok(out)
}

/// The centre, the normal and the direction in space of a shape at `centre` (metres in the plane).
pub(crate) fn in_space(frame: &(V3, V3, V3), centre: V2, angle: f64) -> Result<(V3, V3, V3), FitError> {
    let (p0, e1, e2) = frame;
    let (cs, sn) = (f::cos(angle)?, f::sin(angle)?);
    Ok((
        core::array::from_fn(|k| (p0[k] + centre[0] * e1[k]) + centre[1] * e2[k]),
        [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]],
        core::array::from_fn(|k| cs * e1[k] + sn * e2[k]),
    ))
}

/// The residuals and their statistics of a scaled assignment, in metres.
pub(crate) fn in_metres(mut a: Assignment, c: &Centred) -> Result<Assignment, FitError> {
    let map = c.map();
    for r in &mut a.residuals {
        *r = map.inverse_length(*r)?;
    }
    for s in &mut a.stats {
        for x in [&mut s.rms, &mut s.max, &mut s.min].into_iter().flatten() {
            *x = map.inverse_length(*x)?;
        }
    }
    Ok(a)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const SHAPES: [Shape; 4] = [
        Shape { c: [0.1, -0.2], angle: 0.4, p: 0.5, q: 0.0, r: 0.3 },
        Shape { c: [0.1, -0.2], angle: 2.4, p: 0.5, q: 0.3, r: 0.0 },
        Shape { c: [0.0, 0.0], angle: 0.0, p: 0.4, q: 0.4, r: 0.1 },
        Shape { c: [-0.3, 0.2], angle: 1.0, p: 0.7, q: 0.2, r: 0.2 },
    ];

    /// Rule 2 is the distance to the nearest segment, inside, outside and beyond the corners.
    #[test]
    fn the_distance_is_that_of_the_assignment() {
        for s in SHAPES {
            let points: Vec<V2> =
                (0..900).map(|i| [f64::from(i % 30) / 10.0 - 1.45, f64::from(i / 30) / 10.0 - 1.43]).collect();
            let a = assign(&points, &profile(&s).unwrap()).unwrap();
            let t = Turned::new(s).unwrap();
            for (p, want) in points.iter().zip(&a.residuals) {
                let got = t.foot(p[0], p[1]).unwrap().d;
                assert!((got - want).abs() < 1e-15, "{s:?} {p:?}: {got} {want}");
            }
        }
    }

    /// The Jacobian against central differences.
    #[test]
    fn the_jacobian_is_the_derivative() {
        let q: Vec<f64> = (0..40)
            .flat_map(|i| {
                let a = 0.157 * f64::from(i) + 0.01;
                [1.1 * a.cos(), 0.7 * a.sin(), 0.0]
            })
            .collect();
        for (s, kind) in [
            (SHAPES[0], Kind::Slot { r: None }),
            (SHAPES[0], Kind::Slot { r: Some(0.3) }),
            (SHAPES[3], Kind::Rect { r: None }),
            (SHAPES[1], Kind::Rect { r: Some(0.0) }),
        ] {
            let (m, n) = (Model { q: &q, kind, best: Cell::new((0.0, None)) }, kind.len());
            let x = kind.params(&s);
            let (mut r, mut j, mut other) = (vec![0.0; 40], vec![0.0; 40 * n], vec![0.0; 40 * n]);
            m.eval(&x, &mut r, &mut j).unwrap();
            for k in 0..n {
                let (mut up, mut down) = (x.clone(), x.clone());
                up[k] += 1e-6;
                down[k] -= 1e-6;
                let (mut ru, mut rd) = (r.clone(), r.clone());
                m.eval(&up, &mut ru, &mut other).unwrap();
                m.eval(&down, &mut rd, &mut other).unwrap();
                for i in 0..40 {
                    let want = (ru[i] - rd[i]) / 2e-6;
                    assert!((j[i * n + k] - want).abs() < 1e-5, "{kind:?} {i} {k}: {} {want}", j[i * n + k]);
                }
            }
        }
    }

    /// The solver's starts of rule 4 against 60 random ones about their result, for points on every side with
    /// noise of 0.1 % to 10 % of the size. From the first start alone 13 of these 120 end above.
    #[test]
    fn rough_shapes() {
        let mut state = 12345u64;
        let mut u = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        let params = FitParams::new(Method::LeastSquares);
        for (k, noise) in [0.001, 0.01, 0.03, 0.1].iter().cycle().take(120).enumerate() {
            let sharp = k % 3 > 0;
            let (kind, q0, r0) = if sharp {
                (Kind::Rect { r: Some(0.0) }, 0.2 + 0.8 * u(), 0.0)
            } else {
                (Kind::Slot { r: None }, 0.0, 0.2 + 0.5 * u())
            };
            let t = Turned::new(Shape { c: [0.0; 2], angle: 3.0 * u(), p: 1.0, q: q0, r: r0 }).unwrap();
            let m = 24 + (u() * 80.0) as usize;
            let mut q = Vec::new();
            for i in 0..m {
                let a = 2.0 * PI * (i as f64 + u()) / m as f64;
                let (mut lo, mut hi) = (0.0, 5.0);
                for _ in 0..50 {
                    let mid = 0.5 * (lo + hi);
                    if t.foot(mid * a.cos(), mid * a.sin()).unwrap().d < 0.0 {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                let rho = lo + noise * 2.0 * (u() + u() + u() - 1.5);
                q.extend([rho * a.cos(), rho * a.sin(), 0.0]);
            }
            let (s, res) = solve(&q, kind, &params, |_| Ok(())).unwrap();
            for _ in 0..60 {
                let mut x = kind.params(&s);
                for (i, x) in x.iter_mut().enumerate() {
                    *x += if i < 2 { 3.0 } else { 6.0 } * noise * (u() - 0.5);
                }
                let model = Model { q: &q, kind, best: Cell::new((0.0, None)) };
                if let Ok(other) = nlls::solve(&model, &x, &params.nlls) {
                    assert!(res.cost <= other.cost * (1.0 + 1e-8), "{k} {noise}: {} {}", res.cost, other.cost);
                }
            }
        }
    }
}
