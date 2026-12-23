//! Minimum-zone sphere (sphericity). Spec node `KRN.MZ.RND.SPH`.
//!
//! Two concentric spheres with every point between them and the smallest difference of radii.
//! [`fit_mz_sphere`] returns the whole [`MzSphere`]; [`SphereMz`] is `fit.sphere.mz@1.0.0` as a
//! [`Fit`].
//!
//! # Pinned procedure
//!
//! 1. **Parameters.** [`FitParams::validate`]; the method must be [`Method::MinimumZone`], the weights
//!    uniform, no constraint (`InvalidParams` `method` / `weights` / `constraints`); `starts` from 1
//!    to `mstart::MAX_STARTS`.
//! 2. **Checks and start.** `contract::check_points` (`TooFewPoints`, `Collinear`, `Coplanar`), then
//!    the least-squares sphere (`ls_rnd::SphereLs`) with the caller's thresholds, `min_coverage` 0; its
//!    errors pass through.
//! 3. **Coverage** (REQ-002, `coverage`). `pi` less the half-angle of the largest empty cap of the
//!    directions from the least-squares centre. Below `thresholds.min_coverage` it is
//!    `InsufficientCoverage`; the size in the error is found to about a tenth of a degree.
//! 4. **Exact spheres.** With fewer than 5 points, or a spread of radii about the least-squares
//!    centre of at most [`EXACT_REL`] of the radius, there is no zone beyond rounding: that sphere
//!    is the result, `width` its spread, without a certificate.
//! 5. **Solve.** Parameters `(c, r_outer, r_inner)` on the centred, scaled points (`problem`), LP
//!    steps of `fid_solv::seq` with `CertKind::Zone`, from `starts` seeded starts about the
//!    least-squares centre (half width the larger of the spread and `1e-4` of the radius, stream
//!    [`STREAM`]), each lifted to the radii that hold every point.
//! 6. **Working set.** Up to [`WORKING_ALL`] points all own rows. A larger cloud starts with an even
//!    stride and, for every start, its [`WORKING_ADD`] nearest and farthest points; after each round
//!    the points that lie outside a converged start's zone join, the [`WORKING_ADD`] worst per start
//!    and side, until none does. A vertex certified on the working set with every other point inside
//!    is one of the whole problem. More than [`MAX_ROUNDS`] rounds or [`WORKING_CAP`] points is
//!    `Num` `working_set_limit`.
//! 7. **Result** (REQ-003). Centre, radii and width of the certificate's recomputed vertex, the mean
//!    sphere as the feature, residuals `rho_i - r_mid`. A point outside the zone by more than
//!    [`SIDE_TOL`] is `SideViolation`.
//! 8. **Global proof** (`global`). A search over the centres within a radius of the least-squares one,
//!    along each axis, and over no others,
//!    for a zone narrower by more than [`GAP`] of the width (at least [`GAP_FLOOR`] of the radius), which is
//!    the `gap` of the result. Agreement
//!    of the starts would be evidence only. `local_optimum_only` is set when the search finds a better
//!    centre that rule 9 cannot use, or ends at its limits; the [`Fit`] trait refuses such a fit
//!    ([`FitError::FlaggedFit`]).
//! 9. **Without a vertex.** Form below about a millionth of the radius, or even and symmetric points, give
//!    no certified start, or one that leaves a point outside. The zone is then that of `radial` from
//!    the least-squares centre, without a certificate, on the proof of rule 8 alone. A better centre
//!    found there starts it again, at most [`MAX_RESCUES`] times.
//!
//! D0 for a seed, KNP-1: single thread, no FMA, no `f64::min`/`max`, no hashing.

mod coverage;
mod global;
mod problem;

use core::cmp::Ordering;

use fid_kci::AlgorithmId;
use fid_num::{f, red, NumError};
use fid_solv::cert::{CertError, CertKind, Certificate, Certified, RowLabel};
use fid_solv::mstart::{self, MultiStartError, StartSpec, StartSummary, MAX_STARTS};
use fid_solv::seq::{self, SeqConfig};
use fid_types::Determinism;

use crate::contract::{
    self, check_points, CommandRow, Field, Fit, FitDiagnostics, FitError, FitParams, FitResult, FittedFeature, Method,
    PointsView, Primitive, Stop, StopReason, ValueType, Weights, V3,
};
use crate::ls_rnd::SphereLs;
use crate::mcc_cyl::CrossOutcome;
use crate::radial::{Goal, Radial, Shape, Span};
use problem::MzSphereProblem;

/// Algorithm version of `fit.sphere.mz`.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// Seed when `seed` is `None`.
pub const DEFAULT_SEED: u64 = 0;
/// Start count (the primary included).
pub const DEFAULT_STARTS: u32 = 4;
/// `fid_num::rng` stream of the starts.
pub const STREAM: u64 = 6;
/// Agreement of the certified starts, times the radius \[unverified\].
pub const AGREE_TOL: f64 = 1e-9;
/// Largest accepted excess of a point outside the zone, metres.
pub const SIDE_TOL: f64 = 1e-11;
/// Relative spread of radii that is rounding only (rule 4).
pub const EXACT_REL: f64 = 256.0 * f64::EPSILON;
/// Clouds of at most this many points are solved whole (rule 6).
pub const WORKING_ALL: usize = 1024;
/// Points per start and side that join the working set at a time (rule 6).
pub const WORKING_ADD: usize = 64;
/// Largest working set: the conic solver takes 20 000 columns, two rows per point.
pub const WORKING_CAP: usize = 8192;
/// The `gap` that rule 8 proves, as a fraction of the width.
pub const GAP: f64 = 1e-6;
/// The smallest `gap` that rule 8 asks for, as a fraction of the radius: the rounding of the
/// distances and that by which `radial` takes a point as deciding, on both sides.
pub const GAP_FLOOR: f64 = 256.0 * f64::EPSILON;
/// Most better centres that are followed (rule 9).
pub const MAX_RESCUES: usize = 8;
/// Most rounds (rule 6).
pub const MAX_ROUNDS: usize = 64;

const OP: &str = "fit.mz_sph";

/// `fit.sphere.mz@1.0.0` through the [`Fit`] trait, with [`DEFAULT_STARTS`] starts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SphereMz;

/// Settings beside [`FitParams`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MzSphereParams {
    /// Number of starts, the primary included.
    pub starts: u32,
    /// Constants of the sequential solver (kind `Zone`).
    pub seq: SeqConfig,
}

impl Default for MzSphereParams {
    fn default() -> Self {
        Self { starts: DEFAULT_STARTS, seq: SeqConfig::new(CertKind::Zone) }
    }
}

/// A minimum-zone sphere with its record.
#[derive(Debug, Clone, PartialEq)]
pub struct MzSphere {
    pub algorithm: AlgorithmId,
    /// The mean sphere, metres.
    pub feature: FittedFeature,
    /// `r_outer - r_inner`, metres.
    pub width: f64,
    pub r_inner: f64,
    pub r_outer: f64,
    /// `|p_i - c| - r_mid` per point, metres.
    pub residuals: Vec<f64>,
    /// The certified active set: point and side (0 outer, 1 inner), ascending; empty for an exact
    /// sphere.
    pub critical_points: Vec<RowLabel>,
    /// `None` for an exact sphere (rule 4) and for a zone of rule 9.
    pub certificate: Option<Certificate>,
    /// How far the width can be above the smallest one near this centre, metres (rule 8); 0 for an exact
    /// sphere, and no bound of a flagged fit.
    pub gap: f64,
    pub local_optimum_only: bool,
    /// Starts run and starts that gave no certified result.
    pub starts: u32,
    pub failed_starts: u32,
}

fn num(detail: &'static str) -> FitError {
    FitError::Num(NumError::Domain { op: OP, detail })
}

fn alloc<T>(n: usize) -> Result<Vec<T>, FitError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| num("allocation_failed"))?;
    Ok(v)
}

fn cert_err(e: CertError) -> FitError {
    match e {
        CertError::Numeric(n) => FitError::Num(n),
        _ => num("problem"),
    }
}

/// `fit.sphere.mz@1.0.0`.
pub fn algorithm() -> AlgorithmId {
    AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Sphere.slug().to_string(),
        method: Method::MinimumZone.slug().to_string(),
        version: VERSION,
    }
}

fn check_params(pts: &PointsView<'_>, params: &FitParams, extra: &MzSphereParams) -> Result<(), FitError> {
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
    if extra.starts == 0 || extra.starts > MAX_STARTS {
        return bad("starts");
    }
    if extra.seq.kind != CertKind::Zone || extra.seq.check().is_err() {
        return bad("seq");
    }
    Ok(())
}

/// The distances of the points from `c`, the largest and the smallest.
fn radii(q: &[f64], c: V3) -> Result<(Vec<f64>, f64, f64), FitError> {
    let (mut hi, mut lo) = (0.0_f64, f64::INFINITY);
    let mut out = alloc(q.len() / 3)?;
    for p in q.chunks_exact(3) {
        let r = red::norm2(&[p[0] - c[0], p[1] - c[1], p[2] - c[2]])?;
        hi = f::total_max(hi, r)?;
        lo = f::total_min(lo, r)?;
        out.push(r);
    }
    Ok((out, hi, lo))
}

/// Rule 3, about the centre `c`.
fn check_coverage(q: &[f64], c: V3, min: f64) -> Result<(), FitError> {
    let n = q.len() / 3;
    let mut u: Vec<V3> = alloc(n)?;
    for p in q.chunks_exact(3) {
        let d = [p[0] - c[0], p[1] - c[1], p[2] - c[2]];
        let r = red::norm2(&d)?;
        // A point on the centre has no direction; it covers nothing.
        if r > 0.0 {
            u.push([d[0] / r, d[1] / r, d[2] / r]);
        }
    }
    match coverage::below(&u, min)? {
        Some(coverage) => Err(FitError::InsufficientCoverage { n, coverage, need: min }),
        None => Ok(()),
    }
}

/// The at most [`WORKING_ADD`] points with the largest `key` above `floor`, ties by index.
fn worst(key: impl Iterator<Item = f64>, floor: f64, into: &mut Vec<u32>) {
    let mut found: Vec<(f64, u32)> = key.enumerate().filter(|(_, k)| *k > floor).map(|(i, k)| (k, i as u32)).collect();
    found.sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    into.extend(found.iter().take(WORKING_ADD).map(|&(_, i)| i));
}

fn centre_of(p: &[f64]) -> Result<V3, FitError> {
    match p {
        [x, y, z, ..] => Ok([*x, *y, *z]),
        _ => Err(num("param_count")),
    }
}

/// A zone: its centre and radii in scaled units, its deciding points, and what stands for it.
struct Zone {
    c: V3,
    ro: f64,
    ri: f64,
    width: f64,
    outer: Vec<u32>,
    inner: Vec<u32>,
    certified: Option<Box<Certified>>,
    failed: u32,
}

/// Rule 9 from the centre `from`.
fn uncertified((q, stop): (&[f64], Stop<'_>), from: V3, failed: u32) -> Result<Zone, FitError> {
    let fit = Radial { shape: Shape::Ball { q, dim: 3 }, goal: Goal::Zone, region: None, stop };
    let b = fit.best(&from)?;
    let Span { hi, lo } = b.span;
    let (c, width) = (centre_of(&b.x)?, hi - lo);
    Ok(Zone { c, ro: hi, ri: lo, width, outer: b.outer, inner: b.inner, certified: None, failed })
}

/// Rules 5 and 6.
fn solve(
    (q, stop): (&[f64], Stop<'_>),
    c0: V3,
    r_ls: f64,
    spread: (f64, f64),
    seed: u64,
    extra: &MzSphereParams,
) -> Result<Zone, FitError> {
    let n = q.len() / 3;
    let (hi, lo) = spread;
    let mut data_scale = hi;
    for x in q {
        data_scale = f::total_max(data_scale, x.abs())?;
    }
    let half = f::total_max(hi - lo, 1e-4 * r_ls)?;
    let len_scale = f::total_max(hi - lo, 0.05 * r_ls)?;
    let start0 = [c0[0], c0[1], c0[2], hi, lo];
    let spec = StartSpec {
        primary: start0.to_vec(),
        half_widths: vec![half, half, half, 0.0, 0.0],
        count: extra.starts,
        seed,
        stream: STREAM,
        tolerances: vec![AGREE_TOL * r_ls; 5],
    };
    let bad_spec = || FitError::InvalidParams { field: "start_spec" };
    let centres = mstart::generate_starts(&spec).map_err(|_| bad_spec())?;

    let mut idx: Vec<u32> = alloc(n)?;
    if n <= WORKING_ALL {
        idx.extend(0..n as u32);
    } else {
        idx.extend((0..n).step_by(n.div_ceil(WORKING_ALL)).map(|i| i as u32));
        for s in &centres {
            stop.go_on()?;
            let (r, _, _) = radii(q, centre_of(s)?)?;
            worst(r.iter().copied(), f64::NEG_INFINITY, &mut idx);
            worst(r.iter().map(|x| -x), f64::NEG_INFINITY, &mut idx);
        }
    }
    for _ in 0..MAX_ROUNDS {
        idx.sort_unstable();
        idx.dedup();
        if idx.len() > WORKING_CAP {
            break;
        }
        let prob = MzSphereProblem::new(q, idx.clone(), start0, len_scale, data_scale)?;
        stop.go_on()?;
        let mut starts = alloc(centres.len())?;
        for s in &centres {
            starts.push(prob.lift(centre_of(s)?).map_err(cert_err)?);
        }
        let out = match mstart::run_listed::<_, seq::SolverError, _>(&starts, &spec.tolerances, |start| {
            let o = seq::solve(&prob, start, &extra.seq)?;
            let (value, params) = (o.certified.value(), o.certified.params().to_vec());
            Ok((o.certified, value, params))
        }) {
            Ok(o) => o,
            Err(MultiStartError::AllFailed(_)) => return uncertified((q, stop), c0, extra.starts),
            Err(MultiStartError::InvalidSpec(_)) => return Err(bad_spec()),
        };
        let before = idx.len();
        if before < n {
            let inside = idx.clone();
            for s in &out.per_start {
                let StartSummary::Converged { params, .. } = s else { continue };
                stop.go_on()?;
                let &[.., ro, ri] = params.as_slice() else { return Err(num("param_count")) };
                let (r, _, _) = radii(q, centre_of(params)?)?;
                let free = |(i, x): (usize, f64)| if inside.binary_search(&(i as u32)).is_ok() { 0.0 } else { x };
                worst(r.iter().map(|x| x - ro).enumerate().map(free), 0.0, &mut idx);
                worst(r.iter().map(|x| ri - x).enumerate().map(free), 0.0, &mut idx);
            }
        }
        if idx.len() > before {
            continue;
        }
        let failed = out.per_start.iter().filter(|s| matches!(s, StartSummary::Failed(_))).count() as u32;
        let &[x, y, z, ro, ri] = out.best.params() else { return Err(num("param_count")) };
        let (r, _, _) = radii(q, [x, y, z])?;
        let mut outside = 0.0;
        for x in r {
            outside = f::total_max(outside, f::total_max(x - ro, ri - x)?)?;
        }
        if outside > 64.0 * f64::EPSILON * ro {
            return uncertified((q, stop), [x, y, z], failed);
        }
        let of = |side| {
            let active = out.best.certificate().active_set();
            active.iter().filter(move |l| l.side == side).map(|l| l.point).collect()
        };
        let (outer, inner) = (of(0), of(1));
        let width = out.best.value();
        return Ok(Zone { c: [x, y, z], ro, ri, width, outer, inner, certified: Some(Box::new(out.best)), failed });
    }
    Err(num("working_set_limit"))
}

/// The minimum-zone sphere with its record.
///
/// # Errors
///
/// `InvalidParams` (rule 1), the errors of the checks and of the least-squares sphere,
/// `InsufficientCoverage` (rule 3), [`FitError::SeqFailed`] when no start is certified,
/// [`FitError::SideViolation`] (rule 7) and `Num`.
pub fn fit_mz_sphere(
    pts: &PointsView<'_>,
    params: &FitParams,
    extra: &MzSphereParams,
    seed: Option<u64>,
) -> Result<MzSphere, FitError> {
    check_params(pts, params, extra)?;
    let (c, _) = check_points(Primitive::Sphere, pts, &params.thresholds)?;
    let mut lp = FitParams::new(Method::LeastSquares);
    lp.thresholds = params.thresholds;
    // Its own coverage is that of a circle seen along the axis of the data; rule 3 follows.
    lp.thresholds.min_coverage = 0.0;
    lp.nlls = params.nlls;
    let FittedFeature::Sphere { c: ls_c, r: ls_r } = SphereLs.fit(pts, &lp, None)?.feature else {
        return Err(num("start_feature"));
    };
    let (map, q) = (*c.map(), c.xyz());
    let (c0, r_ls) = (map.forward(ls_c)?, map.forward_length(ls_r)?);
    check_coverage(q, c0, params.thresholds.min_coverage)?;
    let (_, hi, lo) = radii(q, c0)?;

    let exact = c.len() < 5 || hi - lo <= EXACT_REL * r_ls;
    let mut zone = Zone {
        c: c0,
        ro: hi,
        ri: lo,
        width: hi - lo,
        outer: Vec::new(),
        inner: Vec::new(),
        certified: None,
        failed: 0,
    };
    let (mut flag, mut tol) = (false, 0.0);
    if !exact {
        zone = solve((q, pts.stop()), c0, r_ls, (hi, lo), seed.unwrap_or(DEFAULT_SEED), extra)?;
        // Rule 8, and rule 9 from every better centre.
        for _ in 0..=MAX_RESCUES {
            tol = f::total_max(GAP * zone.width, GAP_FLOOR * zone.ro)?;
            let s = global::search(&global::Claim {
                q,
                c: zone.c,
                outer: &zone.outer,
                inner: &zone.inner,
                width: zone.width,
                tol,
                start: c0,
                reach: r_ls,
                stop: pts.stop(),
            })?;
            flag = s.outcome != CrossOutcome::Passed;
            let Some(better) = s.better else { break };
            let next = uncertified((q, pts.stop()), better, zone.failed)?;
            if next.width >= zone.width {
                break;
            }
            zone = next;
        }
    }
    let Zone { c: centre, ro, ri, width: value, outer, inner, certified, failed: failed_starts } = zone;
    let mid = 0.5 * (ro + ri);
    let (r, _, _) = radii(q, centre)?;
    let mut residuals = alloc(r.len())?;
    for (index, &x) in r.iter().enumerate() {
        let violation = map.inverse_length(f::total_max(x - ro, ri - x)?)?;
        if f::total_cmp(violation, SIDE_TOL)? == Ordering::Greater {
            return Err(FitError::SideViolation { index, violation });
        }
        residuals.push(map.inverse_length(x - mid)?);
    }
    let mut certificate = certified.map(|c| c.into_certificate());
    if let Some(cert) = certificate.as_mut().filter(|c| flag && !c.flags().local_optimum_only) {
        cert.set_local_optimum_only().map_err(|_| num("cert_flag"))?;
    }
    let row = |side| move |&point: &u32| RowLabel { point, side };
    let mut critical_points: Vec<RowLabel> = outer.iter().map(row(0)).chain(inner.iter().map(row(1))).collect();
    critical_points.sort_unstable();
    Ok(MzSphere {
        algorithm: algorithm(),
        feature: map.inverse_feature(&FittedFeature::Sphere { c: centre, r: mid })?.canonical()?,
        width: map.inverse_length(value)?,
        r_inner: map.inverse_length(ri)?,
        r_outer: map.inverse_length(ro)?,
        residuals,
        critical_points,
        certificate,
        gap: map.inverse_length(tol)?,
        local_optimum_only: flag,
        starts: if exact { 0 } else { extra.starts },
        failed_starts,
    })
}

/// The contract summary, refusing a flagged fit (rule 8).
pub fn to_fit_result(m: MzSphere) -> Result<FitResult, FitError> {
    if m.local_optimum_only {
        return Err(FitError::FlaggedFit { local_optimum_only: true, suspect_axis: false, rms_ratio: 0.0 });
    }
    let cond = m.certificate.as_ref().map_or(0.0, Certificate::cond);
    let exact = m.critical_points.is_empty();
    let stop = if exact { StopReason::ClosedForm } else { StopReason::Exchange };
    let diagnostics = FitDiagnostics { grad_norm: 0.0, rank: 5, cond, iterations: 0, stop };
    let cert = (!exact).then(|| {
        let mut support: Vec<usize> = m.critical_points.iter().map(|l| l.point as usize).collect();
        support.sort_unstable();
        support.dedup();
        contract::Certificate { support, gap: m.gap }
    });
    FitResult::assemble(&m.feature, m.residuals, diagnostics, cert, m.algorithm)
}

impl Fit for SphereMz {
    fn algorithm_id(&self) -> AlgorithmId {
        algorithm()
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, seed: Option<u64>) -> Result<FitResult, FitError> {
        to_fit_result(fit_mz_sphere(pts, params, &MzSphereParams::default(), seed)?)
    }
}

/// The command data row `fit.mz_sphere@1` (W2, dry run R1, D0 for a seed).
pub fn command_row() -> Result<CommandRow, FitError> {
    let mut row = contract::command_row(Primitive::Sphere, Method::MinimumZone, VERSION, Determinism::D0)?;
    let count = Some(("count", "1"));
    let length = Some(("length", "m"));
    let field = |name, ty, quantity| Field { name, ty, quantity, required: true };
    row.params.push(field("starts", ValueType::Integer, count));
    row.result.extend([
        field("zone_width", ValueType::Number, length),
        field("r_inner", ValueType::Number, length),
        field("r_outer", ValueType::Number, length),
        field("local_optimum_only", ValueType::Boolean, None),
    ]);
    Ok(row)
}

const _: () = assert!(WORKING_ALL < WORKING_CAP);
