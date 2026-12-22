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
//! 3. **Start.** The least-squares place, from where the nominal is given and from [`TURNS`] directions with
//!    the centre of the curve on that of the points. Each is refined on [`START_POINTS`] points, the best
//!    one on all. Among equal ones the first counts, so a symmetric curve is turned as little as possible.
//! 4. **Coverage.** At the start at least `min_coverage` of the nominal's length must be within `gate` of a
//!    point (`insufficient_coverage`).
//! 5. **Search** ([`crate::cheb`]) from there and from [`CurveOptions::starts`] places about it.
//!
//! With [`Placement::Fixed`] the nominal stays where it is given and nothing is searched.
//!
//! With a certificate four contacts prove that no place near this one is better. **Nothing proves that no
//! other place is.** Starts that end elsewhere set `local_optimum_only`.
//!
//! D0 for a seed.

mod nominal;

use fid_kci::AlgorithmId;
use fid_num::f::{self, total_max};
use fid_num::{red, NumError};
use fid_solv::cert::recomp::Interval;
use fid_solv::cert::{CertError, Certificate, RowLabel};
use fid_solv::nlls::{self, NllsProblem};
use fid_types::{CommandId, CommandName, Determinism};

use crate::cheb::{self, cb, failed, num, Search, Surface, MAXQ};
use crate::contract::{
    self, CommandRow, Field, Fit, FitDiagnostics, FitError, FitParams, FitResult, FittedFeature, Method, PointsView,
    Primitive, ResidualStats, StopReason, ValueType, V2,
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
    /// Starts that ended, and those with the width of the best one.
    pub starts: u32,
    pub agreed: u32,
    /// Some start ended with another width.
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
}

impl NllsProblem for Squares<'_> {
    fn n_params(&self) -> usize {
        3
    }

    fn n_resid(&self) -> usize {
        self.q.len()
    }

    fn eval(&self, x: &[f64], r: &mut [f64], j: &mut [f64]) -> Result<(), NumError> {
        let dom = |detail| NumError::Domain { op: "fit.mz_curve", detail };
        let &[u, v, a] = x else { return Err(dom("param_count")) };
        let m = At { t: [u, v], sn: f::sin(a)?, cs: f::cos(a)?, w: 1.0 };
        for ((q, r), row) in self.q.iter().zip(r).zip(j.chunks_exact_mut(3)) {
            let p = local(*q, &m);
            let near = self.curve.near(p).map_err(|_| dom("nominal"))?;
            let n = near.n;
            *r = near.d;
            row.copy_from_slice(&[m.sn * n[1] - m.cs * n[0], -(m.sn * n[0] + m.cs * n[1]), n[0] * p[1] - n[1] * p[0]]);
        }
        Ok(())
    }
}

/// Step 3 for points `q`: shift and angle, from the shift `given` of the nominal as it is.
fn start(q: &[V2], curve: &Curve, given: V2, params: &FitParams) -> Result<[f64; 3], FitError> {
    let some: Vec<V2> = q.iter().step_by(q.len().div_ceil(START_POINTS)).copied().collect();
    let coarse = nlls::NllsConfig { max_iter: 30, ..params.nlls };
    let mut best: Option<(f64, Vec<f64>)> = None;
    // The centre of the points is the origin; that of the curve is its own.
    let turned = (0..TURNS).map(|k| vec![0.0, 0.0, core::f64::consts::TAU * f64::from(k) / f64::from(TURNS)]);
    for x in core::iter::once(vec![given[0], given[1], 0.0]).chain(turned) {
        let problem = Squares { q: &some, curve };
        // Where the solver has not ended the place is as good as it got.
        let x = match nlls::solve(&problem, &x, &coarse) {
            Ok(r) => r.p,
            Err(_) => x,
        };
        let (mut r, mut j) = (vec![0.0; some.len()], vec![0.0; 3 * some.len()]);
        problem.eval(&x, &mut r, &mut j)?;
        let cost = red::sum_sq(&r)?;
        // Rounding does not make a turned place of a symmetric curve the better one.
        if best.as_ref().is_none_or(|(b, _)| cost < b * (1.0 - 1e-6) - 1e-28 * some.len() as f64) {
            best = Some((cost, x));
        }
    }
    let Some((_, x)) = best else { return Err(failed("starts")) };
    let r = nlls::solve(&Squares { q, curve }, &x, &params.nlls).map_err(|e| FitError::from_solver(e, &params.nlls))?;
    if f::total_cmp(r.cond, params.thresholds.cond_max)? == core::cmp::Ordering::Greater {
        return Err(FitError::IllConditioned { cond: Some(r.cond) });
    }
    <[f64; 3]>::try_from(r.p).map_err(|_| failed("params"))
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

/// Places the nominal, or measures it where it is given. Read [`MzCurve::local_optimum_only`]: the fit comes
/// back with it.
///
/// # Errors
///
/// The contract's checks, `InvalidParams` (`curve.nominal`, `curve.gate`, `curve.min_coverage`,
/// `curve.starts`), [`FitError::InsufficientCoverage`], [`FitError::IllConditioned`] for a nominal that can
/// move along itself (a straight line, a circle), `NotConverged`, `Solver` and `Num`.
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

    let [u, v, angle] = if free { start(&points, &curve, [u, v], &lp)? } else { [u, v, 0.0] };
    let s = Placed { q, curve: &curve, t: [u, v], sn: f::sin(angle)?, cs: f::cos(angle)? };
    let zero = [0.0; 3];
    let at = s.place(&zero).map_err(cheb::cert_err)?;
    let here: Vec<V2> = points.iter().map(|p| local(*p, &at)).collect();
    let covered = curve.covered(&here, map.forward_length(options.gate)?)?;
    if covered < options.min_coverage {
        return Err(FitError::InsufficientCoverage { n, coverage: covered, need: options.min_coverage });
    }
    let (mut cell, mut most) = (Vec::with_capacity(n), 0.0);
    for p in &here {
        let near = curve.near(*p)?;
        most = total_max(most, near.d.abs())?;
        // The cast saturates.
        cell.push(((near.at / curve.length * CELLS as f64) as usize).min(CELLS - 1));
    }
    let start_width = map.inverse_length(2.0 * most)?;
    let found = if free && most > FORM_FLOOR {
        let size = cheb::size(q)?;
        let seed = seed.unwrap_or(0);
        Some(Search { s: &s, cell: &cell, n_cells: CELLS, size, starts: options.starts, seed }.run(&zero)?)
    } else {
        None
    };
    let x = found.as_ref().map_or(&zero[..], |f| &f.band.x);
    let m = s.place(x).map_err(cheb::cert_err)?;
    let (mut residuals, mut most) = (Vec::with_capacity(n), 0.0);
    for p in &points {
        let e = map.inverse_length(curve.near(local(*p, &m))?.d)?;
        most = total_max(most, e.abs())?;
        residuals.push(e);
    }
    let (starts, agreed, iterations) = found.as_ref().map_or((0, 0, 0), |f| (f.ended, f.agreed, f.programs));
    let (critical_points, certified) = found.map_or((Vec::new(), None), |f| (f.band.contacts, f.band.certified));
    let local_optimum_only = agreed < starts;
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
        starts,
        agreed,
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
        with_flag(fit_mz_curve(pts, params, &self.nominal, &self.options, seed)?)
    }
}

/// The contract's result, and whether the fit is marked `local_optimum_only`. The gap of its certificate is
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
