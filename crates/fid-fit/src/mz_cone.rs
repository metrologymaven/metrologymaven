//! `fit.cone.mz@1.0.0`: the minimum-zone cone (spec node `KRN.MZ.EXT.CONE`), the cone with the least
//! maximum distance from the points. Two coaxial cones of its half-angle, half the zone width inside and
//! outside of it along the surface normal, have every point between them.
//!
//! # Steps
//!
//! 1. **Checks.** The method is `mz`, the weights are uniform and there is no contract constraint; a
//!    given half-angle is [`MzConeOptions::fixed_half_angle`]. The points are centred and scaled.
//! 2. **Start.** The least-squares cone with its own refusals: a half-angle near 0 or 90 degrees, an axis
//!    that the points do not hold, and a cone that explains them no better than a plane. The points must
//!    cover at least `thresholds.min_coverage` about its axis (`insufficient_coverage`). Points within
//!    [`FORM_FLOOR`] of it are a perfect cone for `f64`: the fit is that one.
//! 3. **Parameters.** Tilt `a`, `b` and offset `u`, `v` of the axis about the start, the distance `H`
//!    of the generator from the foot point `P` of the axis, and the half-angle. There is no apex. With
//!    the unit direction `d` of the axis, `z = (q - P) . d`, `rho` the distance of a point from the axis
//!    and `(C, S)` cosine and sine of the half-angle, the signed distance is `e = rho C - z S - H`. The
//!    half-angle enters by `y`: `(C, S)` is `(C0 - y S0, S0 + y C0)` over its length, so everything is
//!    rational but for square roots, which the certificate's bounds need.
//! 4. **Search** ([`crate::cheb`]) from there and from [`MzConeOptions::starts`] places about it.
//! 5. **Width.** Twice the largest distance over every point at the final parameters.
//! 6. **Apex.** `e` is the distance to the generator, and the generator ends at the apex. A cone that has
//!    a point beyond that end is refused (`ill_conditioned`, measure `apex`).
//!
//! # What is proven
//!
//! With a certificate, seven contacts (six for a given half-angle) prove that no cone near this one is
//! better. **Nothing proves that no other cone is.** Starts that end elsewhere set `local_optimum_only`.
//!
//! D0 for a seed.

use core::f64::consts::FRAC_PI_2;

use fid_kci::AlgorithmId;
use fid_num::f::{self, total_max, total_min};
use fid_num::red;
use fid_solv::cert::recomp::Interval;
use fid_solv::cert::{CertError, Certificate, RowLabel};
use fid_types::Determinism;

use crate::cheb::{self, cb, cert_err, dot, dot_box, failed, num, points_box, Search, Surface, MAXQ};
use crate::contract::{
    self, algorithm_id, check_points, foot_of_perpendicular, unit_direction, CommandRow, Field, Fit, FitDiagnostics,
    FitError, FitParams, FitResult, FittedFeature, Method, PointsView, Primitive, ResidualStats, StopReason, ValueType,
    Weights, V3,
};
use crate::init;
use crate::ls_cone::{self, ConeOptions};
use crate::mz_cyl::{cells, coverage, PARTS, SECTORS};

/// Version of `fit.cone.mz`.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// A spread about the least-squares cone up to this fraction of the size of the part counts as a perfect
/// cone.
pub const FORM_FLOOR: f64 = 1e-12;
/// Starts besides the least-squares cone.
pub const DEFAULT_STARTS: u32 = 7;
/// Most of them.
pub const MAX_STARTS: u32 = 255;

/// The trait implementation of `fit.cone.mz@1.0.0` with the default options.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ConeMz;

/// The cone's own options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MzConeOptions {
    /// The half-angle when it is not to be fitted, radians.
    pub fixed_half_angle: Option<f64>,
    /// Starts besides the least-squares cone, at most [`MAX_STARTS`].
    pub starts: u32,
}

impl Default for MzConeOptions {
    fn default() -> Self {
        MzConeOptions { fixed_half_angle: None, starts: DEFAULT_STARTS }
    }
}

/// A minimum-zone cone with its record.
#[derive(Debug, Clone, PartialEq)]
pub struct MzCone {
    pub algorithm: AlgorithmId,
    /// The cone halfway between the two (metres).
    pub feature: FittedFeature,
    /// The foot of the centroid on the axis and the radius there (metres).
    pub point: V3,
    pub radius: f64,
    /// From the apex into the cone.
    pub axis: V3,
    pub half_angle: f64,
    /// Distance between the two cones along the surface normal, over every point (metres).
    pub width: f64,
    /// Signed distance of each point from `feature`, positive outside (metres).
    pub residuals: Vec<f64>,
    pub stats: ResidualStats,
    /// The contacts, ascending: side 0 on the outer cone, side 1 on the inner one. Empty for a perfect
    /// cone.
    pub critical_points: Vec<RowLabel>,
    /// For contacts that prove a strict local minimum.
    pub certificate: Option<Certificate>,
    /// Starts that ended, and those with the width of the best one.
    pub starts: u32,
    pub agreed: u32,
    /// Some start ended with another width.
    pub local_optimum_only: bool,
    /// Angle about the axis that the points cover (radians).
    pub coverage: f64,
    /// Spread of the points about the least-squares cone (metres).
    pub start_width: f64,
    /// Linear programs solved.
    pub iterations: u32,
}

/// The algorithm ID.
pub fn algorithm() -> AlgorithmId {
    algorithm_id(Primitive::Cone, Method::MinimumZone, VERSION).unwrap_or_else(|_| AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Cone.slug().to_string(),
        method: Method::MinimumZone.slug().to_string(),
        version: VERSION,
    })
}

/// The command data row `fit.mz_cone@1` (W2, dry run R1, D0 per seed).
pub fn mz_cone_command_row() -> Result<CommandRow, FitError> {
    const L: Option<(&str, &str)> = Some(("length", "m"));
    const A: Option<(&str, &str)> = Some(("angle", "rad"));
    const C: Option<(&str, &str)> = Some(("count", "1"));
    let fld = |name, ty, quantity, required| Field { name, ty, quantity, required };
    let mut row = contract::command_row(Primitive::Cone, Method::MinimumZone, VERSION, Determinism::D0)?;
    row.params.extend([
        fld("cone.fixed_half_angle", ValueType::Number, A, false),
        fld("cone.starts", ValueType::Integer, C, false),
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

/// A cone in scaled units: the parameters of rule 3 are about it.
struct Cone<'a> {
    q: &'a [f64],
    p0: V3,
    a: V3,
    e1: V3,
    e2: V3,
    h0: f64,
    c0: f64,
    s0: f64,
    fixed: bool,
}

/// The cone at some parameters: axis point, direction and its length, `H` and cosine and sine.
struct At {
    p: V3,
    d: V3,
    n: f64,
    h: f64,
    c: f64,
    s: f64,
    w: f64,
}

impl Cone<'_> {
    fn point(&self, i: u32) -> Result<V3, CertError> {
        let i = i as usize;
        match self.q.get(3 * i..3 * i + 3) {
            Some(&[x, y, z]) => Ok([x, y, z]),
            _ => Err(cb("point index")),
        }
    }

    fn cone(&self, x: &[f64]) -> Result<At, CertError> {
        let (a, b, u, v, h, y) = match (self.fixed, x) {
            (true, &[a, b, u, v, h]) => (a, b, u, v, h, 0.0),
            (false, &[a, b, u, v, h, y]) => (a, b, u, v, h, y),
            _ => return Err(cb("parameters")),
        };
        let d: V3 = core::array::from_fn(|k| self.a[k] + (a * self.e1[k] + b * self.e2[k]));
        let n = red::norm2(&d).map_err(num)?;
        let w = 1.0 + y * y;
        let l = f::sqrt(w).map_err(num)?;
        Ok(At {
            p: core::array::from_fn(|k| self.p0[k] + (u * self.e1[k] + v * self.e2[k])),
            d: d.map(|x| x / n),
            n,
            h: self.h0 + h,
            c: (self.c0 - y * self.s0) / l,
            s: (self.s0 + y * self.c0) / l,
            w,
        })
    }

    /// `z`, `rho` and the part of `q - P` across the axis.
    fn place(&self, i: u32, m: &At) -> Result<(f64, f64, V3), CertError> {
        let q = self.point(i)?;
        let w: V3 = core::array::from_fn(|k| q[k] - m.p[k]);
        let z = dot(&w, &m.d)?;
        let across: V3 = core::array::from_fn(|k| w[k] - z * m.d[k]);
        Ok((z, red::norm2(&across).map_err(num)?, across))
    }
}

impl Surface for Cone<'_> {
    fn params(&self) -> usize {
        if self.fixed {
            5
        } else {
            6
        }
    }

    fn points(&self) -> usize {
        self.q.len() / 3
    }

    fn at(&self, i: u32, x: &[f64]) -> Result<(f64, [f64; MAXQ]), CertError> {
        let m = self.cone(x)?;
        let (z, rho, across) = self.place(i, &m)?;
        if rho.is_nan() || rho <= 0.0 {
            return Err(cb("point on the axis"));
        }
        let (g1, g2) = (dot(&across, &self.e1)? / rho, dot(&across, &self.e2)? / rho);
        let tilt = (z * m.c + rho * m.s) / m.n;
        let turn = if self.fixed { 0.0 } else { -(rho * m.s + z * m.c) / m.w };
        Ok((
            (rho * m.c - z * m.s) - m.h,
            [
                -(g1 * tilt),
                -(g2 * tilt),
                m.s * dot(&self.e1, &m.d)? - g1 * m.c,
                m.s * dot(&self.e2, &m.d)? - g2 * m.c,
                -1.0,
                turn,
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

impl Cone<'_> {
    fn boxed(&self, i: u32, x: &[Interval]) -> Result<(Interval, [Interval; MAXQ]), CertError> {
        let pt = Interval::point;
        let (zero, one) = (pt(0.0)?, pt(1.0)?);
        let (a, b, u, v, h, y) = match (self.fixed, x) {
            (true, &[a, b, u, v, h]) => (a, b, u, v, h, zero),
            (false, &[a, b, u, v, h, y]) => (a, b, u, v, h, y),
            _ => return Err(cb("parameters")),
        };
        let q = self.point(i)?;
        let (e1, e2) = (points_box(self.e1)?, points_box(self.e2)?);
        let (mut d, mut w) = ([zero; 3], [zero; 3]);
        for k in 0..3 {
            d[k] = pt(self.a[k])?.add(a.mul(e1[k])?.add(b.mul(e2[k])?)?)?;
            w[k] = pt(q[k])?.sub(pt(self.p0[k])?.add(u.mul(e1[k])?.add(v.mul(e2[k])?)?)?)?;
        }
        let dd = d[0].sqr()?.add(d[1].sqr()?)?.add(d[2].sqr()?)?;
        let n = dd.sqrt()?;
        let z = dot_box(&w, &d)?.div(n)?;
        // rho = |w x D| / |D|: no subtraction of nearly equal terms.
        let x = [
            w[1].mul(d[2])?.sub(w[2].mul(d[1])?)?,
            w[2].mul(d[0])?.sub(w[0].mul(d[2])?)?,
            w[0].mul(d[1])?.sub(w[1].mul(d[0])?)?,
        ];
        let rho = x[0].sqr()?.add(x[1].sqr()?)?.add(x[2].sqr()?)?.div(dd)?.sqrt()?;
        let along = z.div(n)?;
        let mut across = [zero; 3];
        for k in 0..3 {
            across[k] = w[k].sub(along.mul(d[k])?)?;
        }
        let (g1, g2) = (dot_box(&across, &e1)?.div(rho)?, dot_box(&across, &e2)?.div(rho)?);
        let yy = one.add(y.sqr()?)?;
        let l = yy.sqrt()?;
        let (c0, s0) = (pt(self.c0)?, pt(self.s0)?);
        let c = c0.sub(y.mul(s0)?)?.div(l)?;
        let s = s0.add(y.mul(c0)?)?.div(l)?;
        let e = rho.mul(c)?.sub(z.mul(s)?)?.sub(pt(self.h0)?.add(h)?)?;
        let lean = z.mul(c)?.add(rho.mul(s)?)?;
        let tilt = lean.div(n)?;
        let shift = |e: &[Interval; 3], g: Interval| s.mul(dot_box(e, &d)?.div(n)?)?.sub(g.mul(c)?);
        let turn = if self.fixed { zero } else { lean.neg().div(yy)? };
        Ok((e, [g1.mul(tilt)?.neg(), g2.mul(tilt)?.neg(), shift(&e1, g1)?, shift(&e2, g2)?, pt(-1.0)?, turn]))
    }
}

fn check_params(pts: &PointsView<'_>, params: &FitParams, options: &MzConeOptions) -> Result<(), FitError> {
    params.validate(pts)?;
    let bad = |field| Err(FitError::InvalidParams { field });
    if params.method != Method::MinimumZone {
        return bad("method");
    }
    if params.weights != Weights::Uniform {
        return bad("weights");
    }
    if !params.constraints.is_empty() {
        return bad("constraints");
    }
    if options.starts > MAX_STARTS {
        return bad("cone.starts");
    }
    Ok(())
}

/// Fits the minimum-zone cone. Read [`MzCone::local_optimum_only`]: the fit comes back with it.
///
/// # Errors
///
/// The contract's checks, those of the least-squares cone ([`FitError::IllPosedCone`],
/// [`FitError::ImplausibleFit`], [`FitError::FlaggedFit`] for a suspect axis),
/// [`FitError::InsufficientCoverage`] and [`FitError::IllConditionedMeasure`] (`apex`).
pub fn fit_mz_cone(
    pts: &PointsView<'_>,
    params: &FitParams,
    options: &MzConeOptions,
    seed: Option<u64>,
) -> Result<MzCone, FitError> {
    check_params(pts, params, options)?;
    let (c, _) = check_points(Primitive::Cone, pts, &params.thresholds)?;
    let (q, map) = (c.xyz(), *c.map());
    let seed = seed.unwrap_or(ls_cone::DEFAULT_SEED);

    let mut lp = FitParams::new(Method::LeastSquares);
    lp.thresholds = params.thresholds;
    lp.nlls = params.nlls;
    let ls_options = ConeOptions { fixed_half_angle: options.fixed_half_angle, ..ConeOptions::default() };
    let ls = ls_cone::fit_cone(pts, &lp, &ls_options, Some(seed))?;
    if ls.suspect_axis {
        return Err(FitError::FlaggedFit { local_optimum_only: false, suspect_axis: true, rms_ratio: ls.rms_ratio });
    }
    if ls.weak_axis {
        return Err(FitError::IllPosedCone { half_angle: ls.half_angle, cond: None });
    }
    let a = unit_direction(ls.axis)?;
    let (e1, e2) = init::basis(a)?;
    let (c0, s0) = (f::cos(ls.half_angle)?, f::sin(ls.half_angle)?);
    let p0 = map.forward(ls.point)?;
    let mut cone = Cone { q, p0, a, e1, e2, h0: 0.0, c0, s0, fixed: options.fixed_half_angle.is_some() };
    let zero = vec![0.0; cone.params()];
    // Halfway between the innermost and the outermost point.
    let n = u32::try_from(c.len()).map_err(|_| failed("index"))?;
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut angle, mut along) = (Vec::with_capacity(c.len()), Vec::with_capacity(c.len()));
    let at = cone.cone(&zero).map_err(cert_err)?;
    for i in 0..n {
        let (z, rho, across) = cone.place(i, &at).map_err(cert_err)?;
        let h = rho * c0 - z * s0;
        (lo, hi) = (total_min(lo, h)?, total_max(hi, h)?);
        angle.push(f::atan2(red::dot(&across, &e2)?, red::dot(&across, &e1)?)?);
        along.push(z);
    }
    cone.h0 = 0.5 * (lo + hi);
    let cell = cells(&angle, &along)?;
    let covered = coverage(angle, params.thresholds.min_coverage)?;
    let start_width = hi - lo;

    let found = if start_width <= FORM_FLOOR {
        None
    } else {
        let s = Search {
            s: &cone,
            cell: &cell,
            n_cells: SECTORS * PARTS,
            size: cheb::size(q)?,
            starts: options.starts,
            seed,
            pts: *pts,
        };
        Some(s.run(&zero)?)
    };
    let x = found.as_ref().map_or(&zero, |f| &f.band.x);
    let at = cone.cone(x).map_err(cert_err)?;
    let mut residuals = Vec::with_capacity(c.len());
    let mut most = 0.0;
    for i in 0..n {
        let (z, rho, _) = cone.place(i, &at).map_err(cert_err)?;
        let e = (rho * at.c - z * at.s) - at.h;
        // The radius of the foot of the point on the generator.
        if (rho - e * at.c).is_nan() || rho - e * at.c <= 0.0 {
            return Err(FitError::IllConditionedMeasure { measure: "apex", value: rho - e * at.c });
        }
        most = total_max(most, e.abs())?;
        residuals.push(map.inverse_length(e)?);
    }
    let half_angle = options.fixed_half_angle.unwrap_or(f::atan2(at.s, at.c)?);
    if !(half_angle > 0.0 && half_angle < FRAC_PI_2) {
        return Err(FitError::IllPosedCone { half_angle, cond: None });
    }
    // The foot of the centroid, which is the origin, and the radius there.
    let foot = foot_of_perpendicular([0.0; 3], at.p, at.d)?;
    let shift: V3 = core::array::from_fn(|k| foot[k] - at.p[k]);
    let r = (at.h + red::dot(&shift, &at.d)? * at.s) / at.c;
    let back = r * at.c / at.s;
    let apex: V3 = core::array::from_fn(|k| foot[k] - back * at.d[k]);
    let feature = FittedFeature::Cone { apex: map.inverse(apex)?, d: at.d, half_angle };
    let (starts, agreed, iterations) = found.as_ref().map_or((0, 0, 0), |f| (f.ended, f.agreed, f.programs));
    let (critical_points, certified) = found.map_or((Vec::new(), None), |f| (f.band.contacts, f.band.certified));
    let local_optimum_only = agreed < starts;
    let mut certificate = certified.map(|c| c.into_certificate());
    if let Some(c) = certificate.as_mut().filter(|_| local_optimum_only) {
        c.set_local_optimum_only().map_err(|_| failed("cert_flag"))?;
    }
    Ok(MzCone {
        algorithm: algorithm(),
        feature: feature.canonical()?,
        point: map.inverse(foot)?,
        radius: map.inverse_length(r)?,
        axis: at.d,
        half_angle,
        width: map.inverse_length(2.0 * most)?,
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

impl Fit for ConeMz {
    fn algorithm_id(&self) -> AlgorithmId {
        algorithm()
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, seed: Option<u64>) -> Result<FitResult, FitError> {
        to_fit_result(fit_mz_cone(pts, params, &MzConeOptions::default(), seed)?)
    }

    fn fit_flagged(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        seed: Option<u64>,
    ) -> Result<(FitResult, bool), FitError> {
        with_flag(fit_mz_cone(pts, params, &MzConeOptions::default(), seed)?)
    }
}

/// The contract's result. The gap of its certificate is the whole width: no narrower zone is ruled out. A
/// perfect cone has no certificate.
///
/// # Errors
///
/// [`FitError::FlaggedFit`] for a fit marked `local_optimum_only`, and the contract's own checks.
pub fn to_fit_result(m: MzCone) -> Result<FitResult, FitError> {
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
pub fn with_flag(m: MzCone) -> Result<(FitResult, bool), FitError> {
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
    let diagnostics = FitDiagnostics { grad_norm: 0.0, rank: 7, cond, iterations: m.iterations as usize, stop };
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
        for k in 0..40 {
            let (t, z) = (0.7 * f64::from(k), 0.02 * f64::from(k) - 0.4);
            let r = 0.5 + 0.6 * z + 1e-3 * (3.0 * t).sin();
            q.extend([r * t.cos() + 0.1, r * t.sin(), z]);
        }
        let a = unit_direction([0.1, -0.05, 1.0]).unwrap();
        let (e1, e2) = init::basis(a).unwrap();
        for fixed in [false, true] {
            let c = Cone { q: &q, p0: [0.08, 0.01, 0.0], a, e1, e2, h0: 0.4, c0: 0.8, s0: 0.6, fixed };
            crate::cheb::check_bounds(&c, 40);
        }
    }
}
