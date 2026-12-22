//! `fit.curve2d.mz@1.0.0`: the form of a planar profile without datums (spec node `KRN.MZ.EXT.CURVE`). The
//! place of a nominal curve in its plane at which the largest distance of the points from it is least, and
//! twice that distance: the width of an even band about the placed nominal that holds every point.
//!
//! # Steps
//!
//! 1. **Checks.** The method is `mz`, the only constraint is the projection plane, the weights are uniform.
//!    The nominal is a list of corners in the coordinates of that plane, metres, open or closed; the curve
//!    is straight between them. A curve that crosses itself is not looked for: its sides are not defined.
//! 2. **Distance** from the nearest piece, ties by the lower number. Outside of a closed curve is positive,
//!    and the left side of an open one. At a corner the side is that of the mean of the two normals.
//! 3. **Start.** Least-squares places, from where the nominal is given, from [`TURNS`] directions with
//!    the centre of the curve on that of the points, and from the hollows of the least sum of squares for each of
//!    [`SCAN`] turns and, of an open curve, of [`SLIDES`] slides along itself, each refined on [`START_POINTS`] points. A curve that
//!    is nearly symmetric has several that are nearly as good, and the one with the least squares need not
//!    have the narrowest zone: every place whose root mean square is within [`NEARLY`] times the least one
//!    is searched, at most [`MAX_PLACES`]: the place as it is given and the best of the others. Among equal zones the first place counts, so a symmetric curve
//!    is turned as little as possible. [`MzCurve::places`] says how many there were, and
//!    [`MzCurve::left_out`] how many were not searched to the end; with one of these the fit is marked.
//! 4. **Play.** A curve that can move along itself, as a straight line and a circle, has a zone of a definite width
//!    and no definite place. Let the normals of the points resist the three motions (shifts, and a turn on the scale of
//!    the part) by the root mean square of their share: below 1 / [`MAX_PLAY`] for some motion the result says
//!    [`MzCurve::loose`], and the [`Fit`] trait, whose result cannot say so, refuses it (`ill_conditioned`, measure
//!    `play`). The normals are those of the rounded curve: the corners that stand for a circle do not hold it. Loose
//!    places of one turn whose least squares agree within [`SAME`] count as one, and all turns of a curve count as one
//!    where the least squares of all of them agree that well.
//! 5. **Coverage.** At the start at least `min_coverage` of the nominal's length must be within `gate` of a
//!    point (`insufficient_coverage`).
//! 6. **Search** ([`crate::cheb`]) from each and from [`CurveOptions::starts`] starts about it.
//!
//! With [`Placement::Fixed`] the nominal stays where it is given and nothing is searched.
//!
//! With a certificate four contacts prove that no place near this one is better. **Nothing proves that no
//! other place is.** Starts about the best place that end elsewhere set `local_optimum_only`, and so does a place that was
//! left out.
//!
//! D0 for a seed.

mod nominal;

use fid_kci::AlgorithmId;
use fid_num::f::{self, total_max, total_min};
use fid_num::la::{sym_eig, Mat};
use fid_num::{red, NumError};
use fid_solv::cert::recomp::Interval;
use fid_solv::cert::{CertError, Certificate, RowLabel};
use fid_solv::nlls::{self, NllsProblem};
use fid_types::{CommandId, CommandName, Determinism};

use crate::cheb::{self, cb, failed, num, Search, Surface, MAXQ};
use crate::contract::{
    self, CommandRow, Field, Fit, FitDiagnostics, FitError, FitParams, FitResult, FittedFeature, Method, PointsView,
    Primitive, ResidualStats, StopReason, ValueType, DEFAULT_RANK_TOL, V2,
};
use crate::ls_prof::{in_space, planar};
use nominal::Curve;

/// Version of `fit.curve2d.mz`.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// Most corners of a nominal.
pub const MAX_CORNERS: usize = 100_000;
/// Directions of the start, and points on which it is chosen.
pub const TURNS: u32 = 24;
pub const START_POINTS: usize = 256;
/// Turns at which the sum of squares is looked at, the hollows that are followed at most, the golden sections of each,
/// and the steps of a shift.
pub const SCAN: u32 = 360;
pub const HOLLOWS: usize = 48;
const SECTIONS: usize = 24;
const FINE: u32 = 10;
const EXACT: (usize, f64) = (8, 1e-9);
const COARSE: (usize, f64) = (4, 1e-2);
/// Of an open curve: the slides along itself that are looked at for each of the best turns, and how many of those.
pub const SLIDES: u32 = 240;
const SLIDE_TURNS: usize = 4;
const GOLDEN: f64 = 0.618_033_988_749_894_9;
/// Which least-squares places are searched, and how many at most.
pub const NEARLY: f64 = 4.0;
pub const MAX_PLACES: usize = 12;
/// Largest play of a place \[unverified\].
pub const MAX_PLAY: f64 = 1000.0;
/// Up to this part the root mean squares of two loose places count as equal.
pub const SAME: f64 = 1e-3;
/// Starts besides the least-squares place, and the most of them.
pub const DEFAULT_STARTS: u32 = 7;
pub const MAX_STARTS: u32 = 255;
/// A largest distance at the start up to this fraction of the size of the part counts as a perfect profile.
pub const FORM_FLOOR: f64 = 1e-12;
/// Least part of the nominal's length near a point, when the caller has no wish \[unverified\].
pub const DEFAULT_MIN_COVERAGE: f64 = 0.5;
const CELLS: usize = 32;

/// A nominal curve: corners in the coordinates of the projection plane (metres).
#[derive(Debug, Clone, PartialEq)]
pub struct Nominal {
    pub corners: Vec<V2>,
    /// The last corner is joined with the first, which is not repeated.
    pub closed: bool,
}

/// Whether the nominal may move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Placement {
    /// It is shifted and turned in the plane.
    #[default]
    Free,
    /// It stays where it is given.
    Fixed,
}

/// The options of the fit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurveOptions {
    pub placement: Placement,
    /// Starts besides the least-squares place, at most [`MAX_STARTS`].
    pub starts: u32,
    /// A place of the nominal within this distance of a point is covered, metres.
    pub gate: f64,
    /// Least covered part of its length, from 0 to 1.
    pub min_coverage: f64,
}

impl CurveOptions {
    /// The defaults for a distance `gate`, for which there is none.
    pub fn new(gate: f64) -> CurveOptions {
        CurveOptions { placement: Placement::Free, starts: DEFAULT_STARTS, gate, min_coverage: DEFAULT_MIN_COVERAGE }
    }
}

/// `fit.curve2d.mz@1.0.0` through the [`Fit`] trait.
#[derive(Debug, Clone, PartialEq)]
pub struct Curve2dMz {
    pub nominal: Nominal,
    pub options: CurveOptions,
}

/// A placed nominal with its record.
#[derive(Debug, Clone, PartialEq)]
pub struct MzCurve {
    pub algorithm: AlgorithmId,
    /// The placed nominal: its corners in space (metres), the first one again at the end of a closed curve.
    pub feature: FittedFeature,
    /// A corner `v` of the nominal is placed at `R v + shift` in the plane, with `R` the turn by `turn`.
    pub shift: V2,
    /// Radians, in `(-pi, pi]`.
    pub turn: f64,
    /// Twice the largest distance over every point (metres).
    pub width: f64,
    /// Signed distance of each point (metres).
    pub residuals: Vec<f64>,
    pub stats: ResidualStats,
    /// The contacts, ascending: side 0 on the positive side. Empty for a fixed place and a perfect profile.
    pub critical_points: Vec<RowLabel>,
    /// For contacts that prove a strict local minimum.
    pub certificate: Option<Certificate>,
    /// Least-squares places that were searched.
    pub places: u32,
    /// Places that were good enough to be searched and gave nothing: beyond [`MAX_PLACES`], or refused
    /// (coverage, solver) while another one was not.
    pub left_out: u32,
    /// Starts about the best place that ended, and those with the width of the best one.
    pub starts: u32,
    pub agreed: u32,
    /// The curve can move along itself: the width holds, and the place is one of many.
    pub loose: bool,
    /// Some start ended with another width, or a place was left out; and always for a closed curve that is nearly, but
    /// not quite, round for the points, and for an open one that is loose and not straight.
    pub local_optimum_only: bool,
    /// Part of the nominal's length within the gate of a point, at the start of the search.
    pub coverage: f64,
    /// Twice the largest distance at the least-squares place (metres).
    pub start_width: f64,
    /// Linear programs solved.
    pub iterations: u32,
}

/// The algorithm ID.
pub fn algorithm() -> AlgorithmId {
    // The contract has no primitive for a given curve.
    AlgorithmId {
        module: "fit".to_string(),
        feature: contract::CURVE2D.to_string(),
        method: Method::MinimumZone.slug().to_string(),
        version: VERSION,
    }
}

/// The command data row `fit.mz_curve2d@1` (W2, dry run R1, D0 per seed).
pub fn mz_curve_command_row() -> Result<CommandRow, FitError> {
    const L: Option<(&str, &str)> = Some(("length", "m"));
    const C: Option<(&str, &str)> = Some(("count", "1"));
    const ONE: Option<(&str, &str)> = Some(("dimensionless", "1"));
    let fld = |name, ty, quantity, required| Field { name, ty, quantity, required };
    // The row of a polyline with the names of this algorithm.
    let mut row = contract::command_row(Primitive::Polyline, Method::LeastSquares, VERSION, Determinism::D0)?;
    let command = CommandName::parse("fit.mz_curve2d").and_then(|n| CommandId::new(&n, 1));
    row.command = command.map_err(|_| FitError::InvalidParams { field: "command" })?;
    row.algorithm = algorithm();
    row.params.extend([
        fld("curve.nominal", ValueType::NumberArray, L, true),
        fld("curve.closed", ValueType::Boolean, None, true),
        fld("curve.placement", ValueType::String, None, false),
        fld("curve.gate", ValueType::Number, L, true),
        fld("curve.min_coverage", ValueType::Number, ONE, false),
        fld("curve.starts", ValueType::Integer, C, false),
    ]);
    row.result.extend([
        fld("zone_width", ValueType::Number, L, true),
        fld("placement.shift", ValueType::NumberArray, L, true),
        fld("placement.turn", ValueType::Number, Some(("angle", "rad")), true),
        fld("placement.covered", ValueType::Number, ONE, true),
        fld("local_optimum_only", ValueType::Boolean, None, true),
        fld("starts.ended", ValueType::Integer, C, true),
        fld("starts.agreed", ValueType::Integer, C, true),
        fld("certificate.digest", ValueType::String, None, false),
    ]);
    Ok(row)
}

/// The curve at `t` turned by `(sn, cs)`, in scaled units; the parameters are a shift and `y` about it.
struct Placed<'a> {
    q: &'a [f64],
    curve: &'a Curve,
    t: V2,
    sn: f64,
    cs: f64,
}

/// A place: shift, sine and cosine, and `1 + y^2`.
struct At {
    t: V2,
    sn: f64,
    cs: f64,
    w: f64,
}

impl Placed<'_> {
    fn point(&self, i: u32) -> Result<V2, CertError> {
        let i = i as usize;
        match self.q.get(3 * i..3 * i + 2) {
            Some(&[u, v]) => Ok([u, v]),
            _ => Err(cb("point index")),
        }
    }

    fn place(&self, x: &[f64]) -> Result<At, CertError> {
        let &[u, v, y] = x else { return Err(cb("parameters")) };
        let w = 1.0 + y * y;
        let l = f::sqrt(w).map_err(num)?;
        let (sn, cs) = ((self.sn + y * self.cs) / l, (self.cs - y * self.sn) / l);
        Ok(At { t: [self.t[0] + u, self.t[1] + v], sn, cs, w })
    }
}

/// A point of the plane in the coordinates of the curve.
fn local(q: V2, m: &At) -> V2 {
    let (du, dv) = (q[0] - m.t[0], q[1] - m.t[1]);
    [m.cs * du + m.sn * dv, m.cs * dv - m.sn * du]
}

impl Surface for Placed<'_> {
    fn params(&self) -> usize {
        3
    }

    fn points(&self) -> usize {
        self.q.len() / 3
    }

    fn at(&self, i: u32, x: &[f64]) -> Result<(f64, [f64; MAXQ]), CertError> {
        let m = self.place(x)?;
        let p = local(self.point(i)?, &m);
        let near = self.curve.near(p).map_err(|_| cb("nominal"))?;
        let n = near.n;
        let turn = (n[0] * p[1] - n[1] * p[0]) / m.w;
        Ok((near.d, [m.sn * n[1] - m.cs * n[0], -(m.sn * n[0] + m.cs * n[1]), turn, 0.0, 0.0, 0.0]))
    }

    fn at_box(&self, i: u32, x: &[Interval]) -> Result<Interval, CertError> {
        Ok(self.curve.boxed(self.boxed(i, x)?.0)?.0)
    }

    fn slope_box(&self, i: u32, x: &[Interval]) -> Result<Option<[Interval; MAXQ]>, CertError> {
        let (p, sn, cs, w) = self.boxed(i, x)?;
        let Some(n) = self.curve.boxed(p)?.1 else { return Ok(None) };
        let zero = Interval::point(0.0)?;
        Ok(Some([
            sn.mul(n[1])?.sub(cs.mul(n[0])?)?,
            sn.mul(n[0])?.add(cs.mul(n[1])?)?.neg(),
            n[0].mul(p[1])?.sub(n[1].mul(p[0])?)?.div(w)?,
            zero,
            zero,
            zero,
        ]))
    }
}

type Boxed = ([Interval; 2], Interval, Interval, Interval);

impl Placed<'_> {
    /// Bounds of a point in the coordinates of the curve, of sine and cosine, and of `1 + y^2`.
    fn boxed(&self, i: u32, x: &[Interval]) -> Result<Boxed, CertError> {
        let pt = Interval::point;
        let &[u, v, y] = x else { return Err(cb("parameters")) };
        let w = pt(1.0)?.add(y.sqr()?)?;
        let l = w.sqrt()?;
        let (c0, s0) = (pt(self.cs)?, pt(self.sn)?);
        let (sn, cs) = (s0.add(y.mul(c0)?)?.div(l)?, c0.sub(y.mul(s0)?)?.div(l)?);
        let q = self.point(i)?;
        let du = pt(q[0])?.sub(pt(self.t[0])?.add(u)?)?;
        let dv = pt(q[1])?.sub(pt(self.t[1])?.add(v)?)?;
        Ok(([cs.mul(du)?.add(sn.mul(dv)?)?, cs.mul(dv)?.sub(sn.mul(du)?)?], sn, cs, w))
    }
}

/// The least-squares place: shift and angle.
struct Squares<'a> {
    q: &'a [V2],
    curve: &'a Curve,
    /// Three more residuals pull weakly to this place.
    hold: Option<[f64; 3]>,
    /// Asked whether to go on.
    pts: PointsView<'a>,
}

/// Points between two questions whether to go on.
const ASK: usize = 1024;

/// The weight of that pull for each point, on the scale of the part.
const PULL: f64 = 1e-6;

impl NllsProblem for Squares<'_> {
    fn n_params(&self) -> usize {
        3
    }

    fn n_resid(&self) -> usize {
        self.q.len() + if self.hold.is_some() { 3 } else { 0 }
    }

    fn eval(&self, x: &[f64], r: &mut [f64], j: &mut [f64]) -> Result<(), NumError> {
        let dom = |detail| NumError::Domain { op: "fit.mz_curve", detail };
        if let Some(to) = self.hold {
            let n = self.q.len();
            let pull = PULL * f::sqrt(n as f64)?;
            for (k, ((x, to), (r, row))) in
                x.iter().zip(&to).zip(r.iter_mut().skip(n).zip(j.chunks_exact_mut(3).skip(n))).enumerate()
            {
                *r = pull * (x - to);
                row.fill(0.0);
                if let Some(d) = row.get_mut(k) {
                    *d = pull;
                }
            }
        }
        let &[u, v, a] = x else { return Err(dom("param_count")) };
        let m = At { t: [u, v], sn: f::sin(a)?, cs: f::cos(a)?, w: 1.0 };
        for (i, ((q, r), row)) in self.q.iter().zip(r).zip(j.chunks_exact_mut(3)).enumerate() {
            // Whoever calls the solver asks again, and gives the right error.
            if i % ASK == 0 && self.pts.go_on().is_err() {
                return Err(dom("cancelled"));
            }
            let p = local(*q, &m);
            let near = self.curve.near(p).map_err(|_| dom("nominal"))?;
            let n = near.n;
            *r = near.d;
            row.copy_from_slice(&[m.sn * n[1] - m.cs * n[0], -(m.sn * n[0] + m.cs * n[1]), n[0] * p[1] - n[1] * p[0]]);
        }
        Ok(())
    }
}

/// A sum of squares and its place.
type Hollow = (f64, [f64; 3]);

/// The sum of the squares at a place.
fn cost(q: &[V2], curve: &Curve, x: &[f64; 3], pts: PointsView<'_>) -> Result<f64, FitError> {
    let m = At { t: [x[0], x[1]], sn: f::sin(x[2])?, cs: f::cos(x[2])?, w: 1.0 };
    let mut d = Vec::with_capacity(q.len());
    for some in q.chunks(ASK) {
        pts.go_on()?;
        for p in some {
            d.push(curve.near(local(*p, &m))?.d);
        }
    }
    Ok(red::sum_sq(&d)?)
}

/// The least sum of squares for the turn of `x`, by the shift alone from that of `x`, and its place.
/// At most `steps`, and none after one that gains less than the part `little`.
fn shifted(
    q: &[V2],
    curve: &Curve,
    x: [f64; 3],
    (steps, little): (usize, f64),
    pts: PointsView<'_>,
) -> Result<Hollow, FitError> {
    let mut at = (cost(q, curve, &x, pts)?, x);
    let problem = Squares { q, curve, hold: None, pts };
    let (mut r, mut j) = (vec![0.0; q.len()], vec![0.0; 3 * q.len()]);
    for _ in 0..steps {
        problem.eval(&at.1, &mut r, &mut j)?;
        let col = |k: usize| j.iter().skip(k).step_by(3).copied().collect::<Vec<_>>();
        let (a, b) = (col(0), col(1));
        let (aa, ab, bb) = (red::dot(&a, &a)?, red::dot(&a, &b)?, red::dot(&b, &b)?);
        let (ra, rb) = (red::dot(&a, &r)?, red::dot(&b, &r)?);
        // Along a line the shift is not held; a little of the mean holds it.
        let ease = 1e-9 * (aa + bb);
        let (aa, bb) = (aa + ease, bb + ease);
        let det = aa * bb - ab * ab;
        if det.is_nan() || det <= 0.0 {
            break;
        }
        let next = [at.1[0] - (bb * ra - ab * rb) / det, at.1[1] - (aa * rb - ab * ra) / det, at.1[2]];
        let then = cost(q, curve, &next, pts)?;
        if then.is_nan() || then >= at.0 {
            break;
        }
        let last = then > at.0 * (1.0 - little);
        at = (then, next);
        if last {
            break;
        }
    }
    Ok(at)
}

/// The hollows of the sum of squares over the whole turn. The solver alone does not find them where the curve is nearly
/// round: the sum hardly depends on the turn there, and it stops early.
/// With them whether the curve is round as far as the points can tell.
fn hollows(q: &[V2], curve: &Curve, pts: PointsView<'_>) -> Result<(Vec<Hollow>, bool), FitError> {
    let step = core::f64::consts::TAU / f64::from(SCAN);
    let mut all: Vec<Hollow> = Vec::with_capacity(SCAN as usize);
    for k in 0..SCAN {
        pts.go_on()?;
        let angle = step * f64::from(k);
        // From the shift of the turn before, and now and then from the centres on each other.
        let mut here = (f64::INFINITY, [0.0, 0.0, angle]);
        if let Some((_, x)) = all.last() {
            here = shifted(q, curve, [x[0], x[1], angle], COARSE, pts)?;
        }
        if k % 12 == 0 {
            let centred = shifted(q, curve, [0.0, 0.0, angle], COARSE, pts)?;
            here = if centred.0 < here.0 { centred } else { here };
        }
        all.push(here);
    }
    let n = all.len();
    let (mut least, mut most) = (f64::INFINITY, 0.0);
    for (c, _) in &all {
        (least, most) = (total_min(least, *c)?, total_max(most, *c)?);
    }
    let round = most <= least * ((1.0 + SAME) * (1.0 + SAME)) + 1e-24 * q.len() as f64;
    let mut low: Vec<Hollow> = (0..n)
        .filter(|i| all[*i].0 <= all[(i + 1) % n].0 && all[*i].0 <= all[(i + n - 1) % n].0)
        .map(|i| all[i])
        .collect();
    low.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1[2].total_cmp(&b.1[2])));
    low.truncate(if round { 1 } else { HOLLOWS });
    // The corners of a round curve make hollows of their own within a step: a closer look about each, and golden
    // sections of every hollow that it shows.
    let fine = step / f64::from(FINE);
    let mut found: Vec<Hollow> = Vec::new();
    for middle in low {
        pts.go_on()?;
        let mut look = Vec::with_capacity(2 * FINE as usize + 1);
        for k in 0..=2 * FINE {
            let angle = middle.1[2] + fine * (f64::from(k) - f64::from(FINE));
            look.push(shifted(q, curve, [middle.1[0], middle.1[1], angle], EXACT, pts)?);
        }
        for w in look.windows(3).filter(|w| w[1].0 <= w[0].0 && w[1].0 <= w[2].0) {
            let mut at = w[1];
            let (mut a, mut b) = (at.1[2] - fine, at.1[2] + fine);
            for _ in 0..SECTIONS {
                let (l, r) = (b - GOLDEN * (b - a), a + GOLDEN * (b - a));
                let left = shifted(q, curve, [at.1[0], at.1[1], l], EXACT, pts)?;
                let right = shifted(q, curve, [at.1[0], at.1[1], r], EXACT, pts)?;
                let better = if left.0 < right.0 { left } else { right };
                if left.0 < right.0 {
                    b = r;
                } else {
                    a = l;
                }
                if better.0 < at.0 {
                    at = better;
                }
            }
            found.push(at);
        }
        if round {
            break;
        }
    }
    Ok((found, round))
}

/// The hollows of the sum of squares over the slides of an open curve along its chord, for the turns of the best of
/// `low`. A nearly straight curve with a groove or a step is hardly held against sliding, and the solver stays where it
/// starts.
fn slides(q: &[V2], curve: &Curve, low: &[Hollow], pts: PointsView<'_>) -> Result<Vec<Hollow>, FitError> {
    let Some(([dx, dy], length)) = curve.chord()? else { return Ok(Vec::new()) };
    let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for p in q {
        for k in 0..2 {
            (lo[k], hi[k]) = (total_min(lo[k], p[k])?, total_max(hi[k], p[k])?);
        }
    }
    let reach = 0.5 * (length + f::hypot(hi[0] - lo[0], hi[1] - lo[1])?);
    let step = 2.0 * reach / f64::from(SLIDES);
    let mut turns: Vec<Hollow> = Vec::new();
    for h in low {
        let mut new = turns.len() < SLIDE_TURNS;
        for t in &turns {
            new = new && f::sin(0.5 * (h.1[2] - t.1[2]))?.abs() > 0.02;
        }
        if new {
            turns.push(*h);
        }
    }
    let mut out = Vec::new();
    for (_, x) in turns {
        let (sn, cs) = (f::sin(x[2])?, f::cos(x[2])?);
        let along = [cs * dx - sn * dy, sn * dx + cs * dy];
        // From the place where the middles of the curve and of the points are nearest along it.
        let from = x[0] * along[0] + x[1] * along[1];
        let mut look = Vec::with_capacity(SLIDES as usize + 1);
        for k in 0..=SLIDES {
            pts.go_on()?;
            let s = step * f64::from(k) - reach - from;
            look.push(shifted(q, curve, [x[0] + s * along[0], x[1] + s * along[1], x[2]], COARSE, pts)?);
        }
        out.extend(look.windows(3).filter(|w| w[1].0 <= w[0].0 && w[1].0 <= w[2].0).map(|w| w[1]));
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.truncate(HOLLOWS);
    Ok(out)
}

/// Step 3 for points `q`: shifts and angles, from the shift `given` of the nominal as it is, the first
/// place first; how many of the places that are good enough are left out; and whether the curve is round for them.
fn starts(
    q: &[V2],
    curve: &Curve,
    given: V2,
    params: &FitParams,
    pts: PointsView<'_>,
) -> Result<(Vec<[f64; 3]>, u32, bool), FitError> {
    let some: Vec<V2> = crate::init::some_of(q.len(), START_POINTS)?.iter().map(|i| q[*i]).collect();
    let coarse = nlls::NllsConfig { max_iter: 30, ..params.nlls };
    let (mut low, round) = hollows(&some, curve, pts)?;
    low.sort_by(|a, b| a.0.total_cmp(&b.0));
    low.extend(slides(&some, curve, &low, pts)?);
    // The centre of the points is the origin; that of the curve is its own.
    let turned = (0..TURNS).map(|k| [0.0, 0.0, core::f64::consts::TAU * f64::from(k) / f64::from(TURNS)]);
    let mut all: Vec<(usize, f64, [f64; 3])> = Vec::new();
    let from = core::iter::once([given[0], given[1], 0.0]).chain(low.iter().map(|l| l.1)).chain(turned);
    for (k, x) in from.enumerate() {
        pts.go_on()?;
        // Where the solver has not ended, or ended higher, the start itself is judged.
        let mut at = (cost(&some, curve, &x, pts)?, x);
        if let Ok(y) = least_squares(&some, curve, &x, &coarse, pts) {
            let then = cost(&some, curve, &y, pts)?;
            at = if then < at.0 { (then, y) } else { at };
        }
        all.push((k, at.0, at.1));
    }
    let mut least = f64::INFINITY;
    for (_, cost, _) in &all {
        least = total_min(least, *cost)?;
    }
    // A perfect profile leaves the rounding only.
    let limit = NEARLY * NEARLY * least + 1e-24 * some.len() as f64;
    // The best ones count, so in the order of their costs; the place as it is given is always one.
    all.retain(|(k, c, _)| *k == 0 || *c <= limit);
    all.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
    let mut out: Vec<(usize, [f64; 3])> = Vec::new();
    let mut left = 0u32;
    // Root mean squares of loose places.
    let mut loose: Vec<(f64, f64)> = Vec::new();
    for (k, cost, x) in all {
        let turned = |a: f64| Ok::<_, FitError>(f::sin(0.5 * (x[2] - a))?.abs());
        let mut new = true;
        if play(&some, curve, &x)? > MAX_PLAY {
            // The same place but for a slide along itself, or for a turn of a round curve.
            let rms = f::sqrt(cost / some.len() as f64)?;
            for (r, a) in &loose {
                let same = (r - rms).abs() <= SAME * rms + FORM_FLOOR;
                new = new && !(same && (round || turned(*a)? < 1e-3));
            }
            loose.push((rms, x[2]));
        }
        for (_, y) in &out {
            new = new && !(turned(y[2])? < 1e-3 && (x[0] - y[0]).abs() < 1e-3 && (x[1] - y[1]).abs() < 1e-3);
        }
        if !new {
            continue;
        }
        if out.len() < MAX_PLACES {
            out.push((k, x));
            continue;
        }
        left = left.saturating_add(1);
        if let Some(last) = out.last_mut().filter(|_| k == 0) {
            *last = (k, x);
        }
    }
    // Among equal zones the first place counts: the given one, then that with the least turn.
    let mut keyed = Vec::with_capacity(out.len());
    for (k, x) in out {
        keyed.push((k != 0, 1.0 - f::cos(x[2])?, x));
    }
    keyed.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2[2].total_cmp(&b.2[2])));
    Ok((keyed.into_iter().map(|(_, _, x)| x).collect(), left, round))
}

/// How far the curve can be from its place while the points move across it by one (step 4).
fn play(q: &[V2], curve: &Curve, x: &[f64; 3]) -> Result<f64, FitError> {
    let &[u, v, a] = x;
    let m = At { t: [u, v], sn: f::sin(a)?, cs: f::cos(a)?, w: 1.0 };
    let mut cols: [Vec<f64>; 3] = core::array::from_fn(|_| Vec::with_capacity(q.len()));
    for q in q {
        let p = local(*q, &m);
        let n = curve.rounded_normal(p)?;
        for (col, x) in cols.iter_mut().zip([n[0], n[1], n[0] * p[1] - n[1] * p[0]]) {
            col.push(x);
        }
    }
    let mut rows = Vec::with_capacity(3);
    for a in &cols {
        rows.push(cols.iter().map(|b| Ok(red::dot(a, b)? / q.len() as f64)).collect::<Result<Vec<_>, NumError>>()?);
    }
    let gram = Mat::from_rows(&rows)?;
    // The least eigenvalue is the mean square share for the motion that the normals resist least.
    let least =
        sym_eig(&gram, DEFAULT_RANK_TOL)?.values().iter().fold(f64::INFINITY, |a, b| if *b < a { *b } else { a });
    let play = if least > 0.0 { 1.0 / f::sqrt(least)? } else { f64::INFINITY };
    if play.is_nan() {
        return Err(failed("play"));
    }
    Ok(play)
}

/// The place of the least squares near `x`. Where the points leave a motion free the solver has no end, and a weak
/// pull towards `x` gives it one.
fn least_squares(
    q: &[V2],
    curve: &Curve,
    x: &[f64; 3],
    cfg: &nlls::NllsConfig,
    pts: PointsView<'_>,
) -> Result<[f64; 3], FitError> {
    let made = nlls::solve(&Squares { q, curve, hold: None, pts }, x, cfg)
        .or_else(|e| nlls::solve(&Squares { q, curve, hold: Some(*x), pts }, x, cfg).map_err(|_| e));
    pts.go_on()?;
    let made = made.map_err(|e| FitError::from_solver(e, cfg))?;
    <[f64; 3]>::try_from(made.p).map_err(|_| failed("params"))
}

fn check(nominal: &Nominal, options: &CurveOptions) -> Result<(), FitError> {
    let bad = |field| Err(FitError::InvalidParams { field });
    let n = nominal.corners.len();
    if n > MAX_CORNERS
        || n < 2 + usize::from(nominal.closed)
        || !nominal.corners.iter().flatten().all(|x| x.is_finite())
    {
        return bad("curve.nominal");
    }
    if options.starts > MAX_STARTS {
        return bad("curve.starts");
    }
    if !(options.gate.is_finite() && options.gate > 0.0) {
        return bad("curve.gate");
    }
    if !(0.0..=1.0).contains(&options.min_coverage) {
        return bad("curve.min_coverage");
    }
    Ok(())
}

/// What the search about one least-squares place gave.
struct Tried {
    /// `None` for a fixed place and a perfect profile.
    found: Option<cheb::Found>,
    at: At,
    /// The largest distance, in the end and at the start.
    half: f64,
    start: f64,
    covered: f64,
}

/// Steps 5 and 6 about the place of `s`; without a seed nothing is searched.
fn search(
    s: &Placed<'_>,
    points: &[V2],
    options: &CurveOptions,
    (gate, size): (f64, f64),
    seed: Option<u64>,
    pts: PointsView<'_>,
) -> Result<Tried, FitError> {
    let zero = [0.0; 3];
    let at = s.place(&zero).map_err(cheb::cert_err)?;
    let here: Vec<V2> = points.iter().map(|p| local(*p, &at)).collect();
    let covered = s.curve.covered(&here, gate)?;
    if covered < options.min_coverage {
        let n = points.len();
        return Err(FitError::InsufficientCoverage { n, coverage: covered, need: options.min_coverage });
    }
    let (mut cell, mut most) = (Vec::with_capacity(here.len()), 0.0);
    for p in &here {
        let near = s.curve.near(*p)?;
        most = total_max(most, near.d.abs())?;
        // The cast saturates.
        cell.push(((near.at / s.curve.length * CELLS as f64) as usize).min(CELLS - 1));
    }
    let Some(seed) = seed.filter(|_| most > FORM_FLOOR) else {
        return Ok(Tried { found: None, at, half: most, start: most, covered });
    };
    let found = Search { s, cell: &cell, n_cells: CELLS, size, starts: options.starts, seed, pts }.run(&zero)?;
    let at = s.place(&found.band.x).map_err(cheb::cert_err)?;
    Ok(Tried { half: found.band.half, start: most, at, covered, found: Some(found) })
}

/// Places the nominal, or measures it where it is given. Read [`MzCurve::local_optimum_only`]: the fit comes
/// back with it.
///
/// # Errors
///
/// The contract's checks, `InvalidParams` (`curve.nominal`, `curve.gate`, `curve.min_coverage`,
/// `curve.starts`), [`FitError::InsufficientCoverage`], `NotConverged`, `Solver` and `Num`.
pub fn fit_mz_curve(
    pts: &PointsView<'_>,
    params: &FitParams,
    nominal: &Nominal,
    options: &CurveOptions,
    seed: Option<u64>,
) -> Result<MzCurve, FitError> {
    if params.method != Method::MinimumZone {
        return Err(FitError::InvalidParams { field: "method" });
    }
    check(nominal, options)?;
    let mut lp = params.clone();
    lp.method = Method::LeastSquares;
    let plane = planar(Primitive::Polyline, pts, &lp)?;
    let (q, map) = (plane.c.xyz(), plane.c.map());
    let free = options.placement == Placement::Free;
    let n = plane.c.len();
    if free && n < 4 {
        return Err(FitError::TooFewPoints { n, need: 4 });
    }

    // The curve about its own centre, the mean of its corners.
    let count = nominal.corners.len() as f64;
    let mean = |k: usize| -> Result<f64, FitError> {
        let x: Vec<f64> = nominal.corners.iter().map(|c| c[k]).collect();
        Ok(red::sum(&x)? / count)
    };
    let g = [mean(0)?, mean(1)?];
    let scaled = |c: &V2| Ok::<_, FitError>([map.forward_length(c[0] - g[0])?, map.forward_length(c[1] - g[1])?]);
    let corners = nominal.corners.iter().map(scaled).collect::<Result<Vec<_>, _>>()?;
    let curve = Curve::new(&corners, nominal.closed)?;
    let [u, v, _] = map.forward([g[0], g[1], 0.0])?;
    let points: Vec<V2> = q.chunks_exact(3).filter_map(|p| Some([*p.first()?, *p.get(1)?])).collect();

    let (places, mut left_out, round) =
        if free { starts(&points, &curve, [u, v], &lp, *pts)? } else { (vec![[u, v, 0.0]], 0, false) };
    let gate = map.forward_length(options.gate)?;
    let size = cheb::size(q)?;
    let mut best: Option<Tried> = None;
    let (mut refused, mut iterations, mut searched) = (None, 0u32, 0u32);
    for x in &places {
        let tried = if free {
            // Where the solver does not end, as on the corners of a round curve, or ends higher, the place from
            // the part of the points is good enough to search from.
            match least_squares(&points, &curve, x, &lp.nlls, *pts) {
                Err(FitError::Cancelled) => return Err(FitError::Cancelled),
                Ok(y) if cost(&points, &curve, &y, *pts)? <= cost(&points, &curve, x, *pts)? => Ok(y),
                _ => Ok(*x),
            }
        } else {
            Ok(*x)
        };
        let tried = tried.and_then(|[u, v, angle]| {
            let s = Placed { q, curve: &curve, t: [u, v], sn: f::sin(angle)?, cs: f::cos(angle)? };
            search(&s, &points, options, (gate, size), if free { Some(seed.unwrap_or(0)) } else { None }, *pts)
        });
        match tried {
            Ok(t) => {
                searched = searched.saturating_add(1);
                iterations = iterations.saturating_add(t.found.as_ref().map_or(0, |f| f.programs));
                if best.as_ref().is_none_or(|b| t.half < b.half * (1.0 - cheb::AGREE) - FORM_FLOOR) {
                    best = Some(t);
                }
            }
            Err(FitError::Cancelled) => return Err(FitError::Cancelled),
            // The first place is the one that a user expects an answer about.
            Err(e) => {
                refused = refused.or(Some(e));
                left_out = left_out.saturating_add(1);
            }
        }
    }
    let Some(Tried { found, at: m, start, covered, .. }) = best else {
        return Err(refused.unwrap_or(failed("starts")));
    };
    let start_width = map.inverse_length(2.0 * start)?;
    let loose = free && play(&points, &curve, &[m.t[0], m.t[1], f::atan2(m.sn, m.cs)?])? > MAX_PLAY;
    let (mut residuals, mut most) = (Vec::with_capacity(n), 0.0);
    for p in &points {
        let e = map.inverse_length(curve.near(local(*p, &m))?.d)?;
        most = total_max(most, e.abs())?;
        residuals.push(e);
    }
    let (starts, agreed) = found.as_ref().map_or((0, 0), |f| (f.ended, f.agreed));
    let (critical_points, certified) = found.map_or((Vec::new(), None), |f| (f.band.contacts, f.band.certified));
    // A closed curve that is nearly round is hardly held against turning, and its hollows can be finer than the scan.
    // So is an open one that is nearly straight against sliding, unless it is straight and all slides are alike.
    let nearly_round =
        loose && !round && (nominal.closed || curve.chord()?.is_some_and(|(_, l)| l < curve.length * (1.0 - 1e-12)));
    let local_optimum_only = agreed < starts || left_out > 0 || nearly_round;
    let mut certificate = certified.map(|c| c.into_certificate());
    if let Some(c) = certificate.as_mut().filter(|_| local_optimum_only) {
        c.set_local_optimum_only().map_err(|_| failed("cert_flag"))?;
    }
    // `R (v - g) + t`: the centre of the curve is at `t`.
    let t = map.inverse2(m.t)?;
    let shift =
        if free { [t[0] - (m.cs * g[0] - m.sn * g[1]), t[1] - (m.sn * g[0] + m.cs * g[1])] } else { [0.0, 0.0] };
    let mut vertices = Vec::with_capacity(nominal.corners.len() + 1);
    for v in nominal.corners.iter().chain(nominal.corners.first().filter(|_| nominal.closed)) {
        let c = [(m.cs * v[0] - m.sn * v[1]) + shift[0], (m.sn * v[0] + m.cs * v[1]) + shift[1]];
        vertices.push(in_space(&plane.frame, c, 0.0)?.0);
    }
    Ok(MzCurve {
        algorithm: algorithm(),
        feature: FittedFeature::Polyline { vertices }.canonical()?,
        shift,
        turn: if free { f::atan2(m.sn, m.cs)? } else { 0.0 },
        width: 2.0 * most,
        stats: ResidualStats::of(&residuals)?,
        residuals,
        critical_points,
        certificate,
        places: if free { searched } else { 0 },
        left_out,
        starts,
        agreed,
        loose,
        local_optimum_only,
        coverage: covered,
        start_width,
        iterations,
    })
}

impl Fit for Curve2dMz {
    fn algorithm_id(&self) -> AlgorithmId {
        algorithm()
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, seed: Option<u64>) -> Result<FitResult, FitError> {
        match self.fit_flagged(pts, params, seed)? {
            (r, false) => Ok(r),
            _ => Err(FitError::FlaggedFit { local_optimum_only: true, suspect_axis: false, rms_ratio: 1.0 }),
        }
    }

    fn fit_flagged(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        seed: Option<u64>,
    ) -> Result<(FitResult, bool), FitError> {
        let m = fit_mz_curve(pts, params, &self.nominal, &self.options, seed)?;
        if m.loose {
            return Err(FitError::IllConditionedMeasure { measure: "play", value: MAX_PLAY });
        }
        with_flag(m)
    }
}

/// The contract's result, which leaves out [`MzCurve::loose`], and whether the fit is marked `local_optimum_only`. The gap of its certificate is
/// the whole width: no narrower zone is ruled out. A fixed place and a perfect profile have no certificate.
///
/// # Errors
///
/// The contract's own checks.
pub fn with_flag(m: MzCurve) -> Result<(FitResult, bool), FitError> {
    let flag = m.local_optimum_only;
    let (stop, certificate) = if m.starts == 0 {
        (StopReason::ClosedForm, None)
    } else {
        let mut support: Vec<usize> = m.critical_points.iter().map(|l| l.point as usize).collect();
        support.sort_unstable();
        support.dedup();
        (StopReason::Exchange, Some(contract::Certificate { support, gap: m.width }))
    };
    let cond = m.certificate.as_ref().map_or(0.0, Certificate::cond);
    let rank = m.critical_points.len();
    let diagnostics = FitDiagnostics { grad_norm: 0.0, rank, cond, iterations: m.iterations as usize, stop };
    Ok((FitResult::assemble(&m.feature, m.residuals, diagnostics, certificate, m.algorithm)?, flag))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The gradient and the bounds of the certificate, for the pieces and the corners.
    #[test]
    fn bounds() {
        let corners: Vec<V2> = (0..24)
            .map(|i| {
                let a = std::f64::consts::TAU * f64::from(i) / 24.0;
                [0.8 * a.cos(), 0.5 * a.sin() + 0.1 * (2.0 * a).cos()]
            })
            .collect();
        let q: Vec<f64> = (0..200)
            .flat_map(|i| {
                let (a, r) = (0.0314 * f64::from(i), 1.0 + 0.05 * (f64::from(i) * 2.4).sin());
                [0.8 * r * a.cos(), 0.5 * r * a.sin() + 0.1 * (2.0 * a).cos(), 0.0]
            })
            .collect();
        for closed in [true, false] {
            let curve = Curve::new(&corners, closed).unwrap();
            let s = Placed { q: &q, curve: &curve, t: [0.01, -0.02], sn: 0.05f64.sin(), cs: 0.05f64.cos() };
            crate::cheb::check_bounds(&s, 150);
        }
    }
}
