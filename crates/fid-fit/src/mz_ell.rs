//! `fit.ellipse.mz@1.0.0`: the minimum-zone ellipse in a plane (spec node `KRN.MZ.EXT.ELL`), the ellipse
//! with the least maximum distance from the points.
//!
//! # Steps
//!
//! 1. **Start.** The least-squares ellipse ([`crate::ls_ell`]) with its own checks and refusals, among them
//!    an axis ratio within `ratio_tol` of 1. The method is `mz`, the only constraint is the projection
//!    plane, the weights are uniform. The points must cover at least `thresholds.min_coverage` about its
//!    centre (`insufficient_coverage`).
//! 2. **Distance.** Signed, from the foot point of [`foot_point`]. The parameters are centre, direction and
//!    semi-axes about the start, the direction as `(c - y s, s + y c)` over its length.
//! 3. **Search** ([`crate::cheb`]) from there and from [`MzEllipseOptions::starts`] places about it.
//! 4. **Bounds for the certificate.** The foot has no formula, but any point `E` of the ellipse near it
//!    will do. With the normal `n` at `E`, let `d` and `t` be the components of `q - E` along and across
//!    `n`. The place `E + d n` has the signed distance `d` as long as `|d|` is less than the least radius
//!    of curvature `R`, and in the tube of that size the signed distance has second derivatives of at most
//!    `1 / (R - |d|)`. So the distance of `q` is `d` up to `t^2 / (2 (R - |d| - |t|))` and the normal at
//!    its foot is `n` up to `|t| / (R - |d| - |t|)`.
//!
//! With a certificate six contacts prove that no ellipse near this one is better. **Nothing proves that no
//! other ellipse is.** Starts that end elsewhere set `local_optimum_only`.
//!
//! D0 for a seed.

use fid_kci::AlgorithmId;
use fid_num::f::{self, total_max, total_min};
use fid_solv::cert::recomp::Interval;
use fid_solv::cert::{CertError, Certificate, RowLabel};
use fid_types::Determinism;

use crate::cheb::{self, cb, cert_err, failed, num, Search, Surface, MAXQ};
use crate::contract::{
    self, algorithm_id, CommandRow, Field, Fit, FitDiagnostics, FitError, FitParams, FitResult, FittedFeature, Method,
    PointsView, Primitive, ResidualStats, StopReason, ValueType, V2,
};
use crate::ls_ell::{self, foot_point, norm_angle, EllipseOptions};
use crate::ls_prof::{in_space, planar};
use crate::mz_cyl::coverage;

/// Version of `fit.ellipse.mz`.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// A spread about the least-squares ellipse up to this fraction of the size of the part counts as a perfect
/// ellipse.
pub const FORM_FLOOR: f64 = 1e-12;
/// Starts besides the least-squares ellipse, and the most of them.
pub const DEFAULT_STARTS: u32 = 7;
pub const MAX_STARTS: u32 = 255;
/// Tangent residual of a foot, scaled units; the distance has its square.
const FOOT_TOL: f64 = 1e-12;
const SECTORS: usize = 32;

/// The trait implementation of `fit.ellipse.mz@1.0.0` with the default options.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EllipseMz;

/// The ellipse's own options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MzEllipseOptions {
    /// Least distance of the axis ratio from 1.
    pub ratio_tol: f64,
    /// Starts besides the least-squares ellipse, at most [`MAX_STARTS`].
    pub starts: u32,
}

impl Default for MzEllipseOptions {
    fn default() -> Self {
        MzEllipseOptions { ratio_tol: ls_ell::DEFAULT_RATIO_TOL, starts: DEFAULT_STARTS }
    }
}

/// A minimum-zone ellipse with its record.
#[derive(Debug, Clone, PartialEq)]
pub struct MzEllipse {
    pub algorithm: AlgorithmId,
    pub feature: FittedFeature,
    /// The centre in the plane's coordinates, metres.
    pub centre: V2,
    /// The major axis from the plane's first axis to its second, in `[0, pi)`.
    pub angle: f64,
    pub a: f64,
    pub b: f64,
    /// Width of the band: twice the largest distance over every point (metres).
    pub width: f64,
    /// Signed distance of each point, positive outside (metres).
    pub residuals: Vec<f64>,
    pub stats: ResidualStats,
    /// The contacts, ascending: side 0 outside, side 1 inside. Empty for a perfect ellipse.
    pub critical_points: Vec<RowLabel>,
    /// For contacts that prove a strict local minimum.
    pub certificate: Option<Certificate>,
    /// Starts that ended, and those with the width of the best one.
    pub starts: u32,
    pub agreed: u32,
    /// Some start ended with another width.
    pub local_optimum_only: bool,
    /// Angle about the centre that the points cover (radians).
    pub coverage: f64,
    /// Spread of the points about the least-squares ellipse (metres).
    pub start_width: f64,
    /// Linear programs solved.
    pub iterations: u32,
}

/// The algorithm ID.
pub fn algorithm() -> AlgorithmId {
    algorithm_id(Primitive::Ellipse, Method::MinimumZone, VERSION).unwrap_or_else(|_| AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Ellipse.slug().to_string(),
        method: Method::MinimumZone.slug().to_string(),
        version: VERSION,
    })
}

/// The command data row `fit.mz_ellipse@1` (W2, dry run R1, D0 per seed).
pub fn mz_ellipse_command_row() -> Result<CommandRow, FitError> {
    const L: Option<(&str, &str)> = Some(("length", "m"));
    const C: Option<(&str, &str)> = Some(("count", "1"));
    let fld = |name, ty, quantity, required| Field { name, ty, quantity, required };
    let mut row = contract::command_row(Primitive::Ellipse, Method::MinimumZone, VERSION, Determinism::D0)?;
    row.params.extend([
        fld("ellipse.ratio_tol", ValueType::Number, Some(("dimensionless", "1")), false),
        fld("ellipse.starts", ValueType::Integer, C, false),
    ]);
    row.result.extend([
        fld("zone_width", ValueType::Number, L, true),
        fld("local_optimum_only", ValueType::Boolean, None, true),
        fld("starts.ended", ValueType::Integer, C, true),
        fld("starts.agreed", ValueType::Integer, C, true),
        fld("certificate.digest", ValueType::String, None, false),
    ]);
    Ok(row)
}

/// An ellipse in scaled units about which the parameters `(u, v, y, a, b)` are.
struct Oval<'a> {
    q: &'a [f64],
    c: V2,
    sn: f64,
    cs: f64,
    a: f64,
    b: f64,
}

struct At {
    c: V2,
    sn: f64,
    cs: f64,
    /// `1 + y^2`.
    w: f64,
    a: f64,
    b: f64,
}

impl Oval<'_> {
    fn point(&self, i: u32) -> Result<V2, CertError> {
        let i = i as usize;
        match self.q.get(3 * i..3 * i + 2) {
            Some(&[u, v]) => Ok([u, v]),
            _ => Err(cb("point index")),
        }
    }

    fn oval(&self, x: &[f64]) -> Result<At, CertError> {
        let &[u, v, y, da, db] = x else { return Err(cb("parameters")) };
        let w = 1.0 + y * y;
        let l = f::sqrt(w).map_err(num)?;
        let (a, b) = (self.a + da, self.b + db);
        if !(a > 0.0 && b > 0.0) {
            return Err(cb("semi-axis"));
        }
        let (sn, cs) = ((self.sn + y * self.cs) / l, (self.cs - y * self.sn) / l);
        Ok(At { c: [self.c[0] + u, self.c[1] + v], sn, cs, w, a, b })
    }

    fn local(&self, i: u32, m: &At) -> Result<V2, CertError> {
        let q = self.point(i)?;
        let (du, dv) = (q[0] - m.c[0], q[1] - m.c[1]);
        Ok([m.cs * du + m.sn * dv, m.cs * dv - m.sn * du])
    }

    /// Step 4: the distance and its gradient.
    fn boxed(&self, i: u32, x: &[Interval]) -> Result<(Interval, [Interval; MAXQ]), CertError> {
        let pt = Interval::point;
        let &[u, v, y, da, db] = x else { return Err(cb("parameters")) };
        let one = pt(1.0)?;
        let w = one.add(y.sqr()?)?;
        let l = w.sqrt()?;
        let (c0, s0) = (pt(self.cs)?, pt(self.sn)?);
        let (sn, cs) = (s0.add(y.mul(c0)?)?.div(l)?, c0.sub(y.mul(s0)?)?.div(l)?);
        let (a, b) = (pt(self.a)?.add(da)?, pt(self.b)?.add(db)?);
        let q = self.point(i)?;
        let du = pt(q[0])?.sub(pt(self.c[0])?.add(u)?)?;
        let dv = pt(q[1])?.sub(pt(self.c[1])?.add(v)?)?;
        let at = [cs.mul(du)?.add(sn.mul(dv)?)?, cs.mul(dv)?.sub(sn.mul(du)?)?];

        // A point of the ellipse near the foot: `(a c, b s)` with `(c, s)` of length 1.
        let mid = |x: Interval| 0.5 * (x.lo() + x.hi());
        let near = foot_point(mid(a), mid(b), mid(at[0]), mid(at[1]), FOOT_TOL).map_err(num)?.point;
        let (c, s) = (pt(near[0] / mid(a))?, pt(near[1] / mid(b))?);
        let l = c.sqr()?.add(s.sqr()?)?.sqrt()?;
        let (c, s) = (c.div(l)?, s.div(l)?);
        let (bc, as_) = (b.mul(c)?, a.mul(s)?);
        let l = bc.sqr()?.add(as_.sqr()?)?.sqrt()?;
        let n = [bc.div(l)?, as_.div(l)?];
        let from = [at[0].sub(a.mul(c)?)?, at[1].sub(b.mul(s)?)?];
        let d = from[0].mul(n[0])?.add(from[1].mul(n[1])?)?;
        let t = from[1].mul(n[0])?.sub(from[0].mul(n[1])?)?;
        let (small, large) = if a.lo() < b.lo() { (a, b) } else { (b, a) };
        // The least radius of curvature is the square of the shorter semi-axis over the longer one.
        let far = pt(small.lo())?.sqr()?.div(pt(total_max(large.hi(), small.hi()).map_err(num)?)?)?;
        let room = far.sub(pt(d.mag())?)?.sub(pt(t.mag())?)?;
        if room.lo() <= 0.0 {
            return Err(cb("beyond the centres of curvature"));
        }
        let room = pt(room.lo())?;
        let off = |x: Interval| Interval::new(-x.hi(), x.hi());
        let d = d.add(off(pt(t.mag())?.sqr()?.div(room)?)?)?;
        let lean = off(pt(t.mag())?.div(room)?)?;
        let n = [n[0].add(lean)?, n[1].add(lean)?];
        let foot = [at[0].sub(d.mul(n[0])?)?, at[1].sub(d.mul(n[1])?)?];
        Ok((
            d,
            [
                sn.mul(n[1])?.sub(cs.mul(n[0])?)?,
                sn.mul(n[0])?.add(cs.mul(n[1])?)?.neg(),
                n[0].mul(foot[1])?.sub(n[1].mul(foot[0])?)?.div(w)?,
                n[0].mul(foot[0])?.div(a)?.neg(),
                n[1].mul(foot[1])?.div(b)?.neg(),
                pt(0.0)?,
            ],
        ))
    }
}

impl Surface for Oval<'_> {
    fn params(&self) -> usize {
        5
    }

    fn points(&self) -> usize {
        self.q.len() / 3
    }

    fn at(&self, i: u32, x: &[f64]) -> Result<(f64, [f64; MAXQ]), CertError> {
        let m = self.oval(x)?;
        let [px, py] = self.local(i, &m)?;
        let ft = foot_point(m.a, m.b, px, py, FOOT_TOL).map_err(num)?;
        let (n, p) = (ft.normal, ft.point);
        Ok((
            ft.distance,
            [
                m.sn * n[1] - m.cs * n[0],
                -(m.sn * n[0] + m.cs * n[1]),
                (n[0] * p[1] - n[1] * p[0]) / m.w,
                -(n[0] * p[0]) / m.a,
                -(n[1] * p[1]) / m.b,
                0.0,
            ],
        ))
    }

    fn at_box(&self, i: u32, x: &[Interval]) -> Result<Interval, CertError> {
        Ok(self.boxed(i, x)?.0)
    }

    fn slope_box(&self, i: u32, x: &[Interval]) -> Result<Option<[Interval; MAXQ]>, CertError> {
        Ok(Some(self.boxed(i, x)?.1))
    }
}

/// Fits the minimum-zone ellipse. Read [`MzEllipse::local_optimum_only`]: the fit comes back with it.
///
/// # Errors
///
/// Those of [`ls_ell::fit_ellipse`], `InvalidParams` (`ellipse.starts`), and
/// [`FitError::InsufficientCoverage`].
pub fn fit_mz_ellipse(
    pts: &PointsView<'_>,
    params: &FitParams,
    options: &MzEllipseOptions,
    seed: Option<u64>,
) -> Result<MzEllipse, FitError> {
    if params.method != Method::MinimumZone {
        return Err(FitError::InvalidParams { field: "method" });
    }
    if options.starts > MAX_STARTS {
        return Err(FitError::InvalidParams { field: "ellipse.starts" });
    }
    let mut lp = params.clone();
    lp.method = Method::LeastSquares;
    let oval_options = EllipseOptions { ratio_tol: options.ratio_tol };
    let ls = *ls_ell::fit_ellipse(pts, &lp, &oval_options)?.ellipse();
    let plane = planar(Primitive::Ellipse, pts, &lp)?;
    let (q, map) = (plane.c.xyz(), plane.c.map());
    let [u, v, _] = map.forward([ls.centre()[0], ls.centre()[1], 0.0])?;
    let s = Oval {
        q,
        c: [u, v],
        sn: f::sin(ls.angle())?,
        cs: f::cos(ls.angle())?,
        a: map.forward_length(ls.a())?,
        b: map.forward_length(ls.b())?,
    };
    let zero = [0.0; 5];
    let n = u32::try_from(plane.c.len()).map_err(|_| failed("index"))?;
    let at = s.oval(&zero).map_err(cert_err)?;
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut angle, mut cell) = (Vec::with_capacity(plane.c.len()), Vec::with_capacity(plane.c.len()));
    for i in 0..n {
        let e = s.at(i, &zero).map_err(cert_err)?.0;
        (lo, hi) = (total_min(lo, e)?, total_max(hi, e)?);
        let [x, y] = s.local(i, &at).map_err(cert_err)?;
        let turn = f::atan2(y / s.b, x / s.a)? / core::f64::consts::TAU + 0.5;
        // The cast saturates.
        cell.push(((turn * SECTORS as f64) as usize).min(SECTORS - 1));
        angle.push(f::atan2(y, x)?);
    }
    let covered = coverage(angle, params.thresholds.min_coverage)?;
    let start_width = hi - lo;
    let found = if start_width <= FORM_FLOOR {
        None
    } else {
        let size = cheb::size(q)?;
        let seed = seed.unwrap_or(0);
        Some(
            Search { s: &s, cell: &cell, n_cells: SECTORS, size, starts: options.starts, seed, pts: *pts }
                .run(&zero)?,
        )
    };
    let x = found.as_ref().map_or(&zero[..], |f| &f.band.x);
    let mut m = s.oval(x).map_err(cert_err)?;
    if m.a < m.b {
        (m.a, m.b, m.sn, m.cs) = (m.b, m.a, m.cs, -m.sn);
    }
    let (mut residuals, mut most) = (Vec::with_capacity(plane.c.len()), 0.0);
    for i in 0..n {
        let [px, py] = s.local(i, &m).map_err(cert_err)?;
        let e = map.inverse_length(foot_point(m.a, m.b, px, py, FOOT_TOL)?.distance)?;
        most = total_max(most, e.abs())?;
        residuals.push(e);
    }
    let ratio = m.b / m.a;
    if (1.0 - ratio).is_nan() || 1.0 - ratio <= options.ratio_tol {
        return Err(FitError::IllConditionedMeasure { measure: "axis_ratio", value: ratio });
    }
    let angle = norm_angle(f::atan2(m.sn, m.cs)?)?;
    let centre = map.inverse2(m.c)?;
    let (c, normal, d) = in_space(&plane.frame, centre, angle)?;
    let (a, b) = (map.inverse_length(m.a)?, map.inverse_length(m.b)?);
    let (starts, agreed, iterations) = found.as_ref().map_or((0, 0, 0), |f| (f.ended, f.agreed, f.programs));
    let (critical_points, certified) = found.map_or((Vec::new(), None), |f| (f.band.contacts, f.band.certified));
    let local_optimum_only = agreed < starts;
    let mut certificate = certified.map(|c| c.into_certificate());
    if let Some(c) = certificate.as_mut().filter(|_| local_optimum_only) {
        c.set_local_optimum_only().map_err(|_| failed("cert_flag"))?;
    }
    Ok(MzEllipse {
        algorithm: algorithm(),
        feature: FittedFeature::Ellipse { c, n: normal, d, a, b }.canonical()?,
        centre,
        angle,
        a,
        b,
        width: 2.0 * most,
        stats: ResidualStats::of(&residuals)?,
        residuals,
        critical_points,
        certificate,
        starts,
        agreed,
        local_optimum_only,
        coverage: covered,
        start_width: map.inverse_length(start_width)?,
        iterations,
    })
}

impl Fit for EllipseMz {
    fn algorithm_id(&self) -> AlgorithmId {
        algorithm()
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, seed: Option<u64>) -> Result<FitResult, FitError> {
        to_fit_result(fit_mz_ellipse(pts, params, &MzEllipseOptions::default(), seed)?)
    }

    fn fit_flagged(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        seed: Option<u64>,
    ) -> Result<(FitResult, bool), FitError> {
        with_flag(fit_mz_ellipse(pts, params, &MzEllipseOptions::default(), seed)?)
    }
}

/// The contract's result. The gap of its certificate is the whole width: no narrower zone is ruled out. A
/// perfect ellipse has no certificate.
///
/// # Errors
///
/// [`FitError::FlaggedFit`] for a fit marked `local_optimum_only`, and the contract's own checks.
pub fn to_fit_result(m: MzEllipse) -> Result<FitResult, FitError> {
    match with_flag(m)? {
        (r, false) => Ok(r),
        (_, true) => Err(FitError::FlaggedFit { local_optimum_only: true, suspect_axis: false, rms_ratio: 1.0 }),
    }
}

/// The same for a fit whatever its mark, with the mark.
///
/// # Errors
///
/// The contract's own checks.
pub fn with_flag(m: MzEllipse) -> Result<(FitResult, bool), FitError> {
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
    let diagnostics = FitDiagnostics { grad_norm: 0.0, rank: 6, cond, iterations: m.iterations as usize, stop };
    Ok((FitResult::assemble(&m.feature, m.residuals, diagnostics, certificate, m.algorithm)?, flag))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The gradient and the bounds of the certificate.
    #[test]
    fn bounds() {
        let mut q = Vec::new();
        for k in 0..60 {
            let t = 0.105 * f64::from(k);
            q.extend([0.9 * t.cos() + 0.05 * (3.0 * t).sin(), 0.5 * t.sin(), 0.0]);
        }
        for (a, b) in [(0.9, 0.5), (0.6, 0.7)] {
            crate::cheb::check_bounds(&Oval { q: &q, c: [0.01, 0.02], sn: 0.6, cs: 0.8, a, b }, 0);
        }
        let round = Oval { q: &q, c: [0.01, 0.02], sn: 0.0, cs: 1.0, a: 0.91, b: 0.5 };
        crate::cheb::check_bounds(&round, 60);
    }
}
