//! `fit.cylinder.mz@1.0.0`: the minimum-zone cylinder (spec node `KRN.MZ.RND.CYL`), the two
//! coaxial cylinders closest together that have every point between them.
//!
//! # Steps
//!
//! 1. **Checks.** The points are centred and scaled, and need rank 3. The method is `mz`, weights
//!    are uniform and no constraint is accepted.
//! 2. **Start.** The least-squares cylinder. The points must cover at least
//!    `thresholds.min_coverage` about its axis (`insufficient_coverage`) and reach along it at least
//!    [`MIN_ASPECT`] times the radius (`ill_conditioned`, measure `aspect`). Points within
//!    [`FORM_FLOOR`] of it are a perfect cylinder for `f64`: the fit is that one, without a
//!    certificate.
//! 3. **Local minimum.** Sequential linear programming ([`fid_solv::seq`]) in the tilt and the
//!    offset of the axis and the two radii, on a small subset of the points. The points furthest
//!    outside the zone found are added until none is outside. [`fid_solv::cert::certify_set`]
//!    certifies six contacts against every point. Where the points are symmetric, as with rings of
//!    evenly spaced points, fewer contacts carry the minimum and there is no certificate: the axis
//!    then follows from those contacts (`polish`), or stays where it was.
//! 4. **Width.** The spread of every point about that axis, so the zone holds them all.
//! 5. **Global check.** There can be more than one local minimum, so a branch and bound over every
//!    axis direction (`global` has the bounds) looks for a zone narrower by more than
//!    [`GLOBAL_REL_TOL`] of the width plus [`GLOBAL_ABS_TOL`] of the size of the part. Where it
//!    finds one, step 3 starts again from that axis, and after forty times the axis is
//!    taken as it is. Otherwise it gives a width that no cylinder can go below, even when its limits
//!    stop it early. It also stops early where a bound within half of [`MAX_GAP`] took long, or
//!    one within [`MAX_GAP`] took longer. The least width lies between that bound and the width of
//!    the fit. Where they differ by more than [`MAX_GAP`] of the width, the fit is
//!    marked `local_optimum_only`, and the [`Fit`] trait refuses it ([`FitError::FlaggedFit`]).
//!
//! # Determinism
//!
//! D0: one thread, no random numbers of its own (the seed goes to the least-squares start), no
//! FMA, no `f64::min` or `max`, no hash containers.

mod encode;
mod global;
mod polish;
mod problem;

pub use encode::{encode, output_digest};

use fid_kci::AlgorithmId;
use fid_num::f::{self, total_max, total_min};
use fid_num::{red, NumError};
use fid_solv::cert::{certify_set, CertKind, Certificate, Certified, RowLabel};
use fid_solv::seq::{self, SeqConfig};
use fid_types::Determinism;

use crate::contract::{
    self, algorithm_id, check_points, unit_direction, Centred, CommandRow, Constraint, Field, Fit, FitDiagnostics,
    FitError, FitParams, FitResult, FittedFeature, Method, PointsView, Primitive, ResidualStats, StopReason, ValueType,
    Weights, V3,
};
use crate::{init, ls_cyl};
use problem::{distances, Frame, MzCyl, NP};

/// Version of `fit.cylinder.mz`.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// Least length of the points along the axis, as a multiple of the radius \[unverified\].
pub const MIN_ASPECT: f64 = 0.01;
/// A spread about the least-squares cylinder up to this fraction of the size of the part counts
/// as a perfect cylinder.
pub const FORM_FLOOR: f64 = 1e-12;
/// The global check looks for a zone narrower by this fraction of the width plus
/// [`GLOBAL_ABS_TOL`].
pub const GLOBAL_REL_TOL: f64 = 1e-4;
/// The same, as a fraction of the size of the part.
pub const GLOBAL_ABS_TOL: f64 = 1e-12;
/// Largest distance between the width and its lower bound, as a fraction of the width, of a fit
/// that is not marked \[unverified\]. Form deviations are rarely measured to better than this.
pub const MAX_GAP: f64 = 0.01;
/// A bound this close to the width ends a search that takes long, and one that takes longer.
const ENOUGH_GAP: [f64; 2] = [0.5 * MAX_GAP, MAX_GAP];
/// Most distance of a point outside the zone, metres.
pub const SIDE_TOL: f64 = 1e-11;
/// Most times the fit starts again from a better axis.
const MAX_RESTARTS: u32 = 40;
/// Most times the subset is enlarged in one solve.
const MAX_SUBSET_ROUNDS: u32 = 64;
/// Points the global check starts with where there are no contacts, about.
const FIRST_POINTS: usize = 12;
/// Sectors about the axis and parts along it, each of which puts its extremes in the subset.
pub(crate) const SECTORS: usize = 16;
pub(crate) const PARTS: usize = 4;

const OP: &str = "fit.mz_cyl";

/// The trait implementation of `fit.cylinder.mz@1.0.0`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CylinderMz;

/// What the global check did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlobalCheck {
    /// Directions tested, passes over all points and deepest split.
    pub caps: u32,
    pub passes: u32,
    pub depth: u32,
    /// Times the fit started again from a better axis.
    pub restarts: u32,
}

/// A minimum-zone cylinder with its record.
#[derive(Debug, Clone, PartialEq)]
pub struct MzCylinder {
    pub algorithm: AlgorithmId,
    /// The cylinder halfway between the two, canonical (metres).
    pub feature: FittedFeature,
    /// Distance between the two cylinders (metres), measured over every point at the final axis.
    pub width: f64,
    /// No cylinder has a zone of the points narrower than this (metres).
    pub lower_bound: f64,
    pub r_inner: f64,
    pub r_outer: f64,
    /// Signed distance of each point from `feature` (metres).
    pub residuals: Vec<f64>,
    pub stats: ResidualStats,
    /// The contacts, ascending: side 0 on the outer cylinder, side 1 on the inner one. Empty for a
    /// perfect cylinder and where the solver found none.
    pub critical_points: Vec<RowLabel>,
    /// For six contacts that are a proven local minimum.
    pub certificate: Option<Certificate>,
    /// `width` and `lower_bound` differ by more than [`MAX_GAP`] of the width.
    pub local_optimum_only: bool,
    /// As [`ls_cyl::CylinderFit::doubt`]: the zone is what it is, but its middle can be another cylinder's.
    pub doubt: Option<[f64; 2]>,
    /// `None` for a perfect cylinder only.
    pub global: Option<GlobalCheck>,
    /// Angle about the axis the points cover (radians).
    pub coverage: f64,
    /// Spread of the points about the least-squares cylinder (metres).
    pub start_width: f64,
    /// Unit of the solver's lengths, in scaled units (a power of two).
    pub form_scale: f64,
    /// Linear programs solved; not part of the canonical bytes.
    pub iterations: u32,
}

fn num(detail: &'static str) -> FitError {
    FitError::Num(NumError::Domain { op: OP, detail })
}

fn alloc<T>(n: usize) -> Result<Vec<T>, FitError> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| num("allocation_failed"))?;
    Ok(v)
}

fn cert_err(e: fid_solv::cert::CertError) -> FitError {
    match e {
        fid_solv::cert::CertError::Numeric(n) => FitError::Num(n),
        _ => num("problem"),
    }
}

/// The algorithm ID.
pub fn algorithm() -> AlgorithmId {
    algorithm_id(Primitive::Cylinder, Method::MinimumZone, VERSION).unwrap_or_else(|_| AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Cylinder.slug().to_string(),
        method: Method::MinimumZone.slug().to_string(),
        version: VERSION,
    })
}

/// Default configuration of the sequential solver.
pub fn seq_config() -> SeqConfig {
    SeqConfig::new(CertKind::Zone)
}

const fn fld(name: &'static str, ty: ValueType, quantity: Option<(&'static str, &'static str)>, req: bool) -> Field {
    Field { name, ty, quantity, required: req }
}

/// Result fields after the contract's common ones.
pub const MZ_CYL_RESULT: [Field; 4] = [
    fld("zone_width", ValueType::Number, Some(("length", "m")), true),
    fld("zone_width_lower_bound", ValueType::Number, Some(("length", "m")), true),
    fld("local_optimum_only", ValueType::Boolean, None, true),
    fld("certificate.digest", ValueType::String, None, false),
];

/// The command data row `fit.mz_cylinder@1` (W2, dry run R1, D0).
pub fn mz_cylinder_command_row() -> Result<CommandRow, FitError> {
    let mut row = contract::command_row(Primitive::Cylinder, Method::MinimumZone, VERSION, Determinism::D0)?;
    row.result.try_reserve_exact(MZ_CYL_RESULT.len()).map_err(|_| num("allocation_failed"))?;
    row.result.extend_from_slice(&MZ_CYL_RESULT);
    Ok(row)
}

/// The largest power of two not above `x`; 1 for zero and subnormal values.
fn power_of_two(x: f64) -> f64 {
    if x.is_normal() && x > 0.0 {
        f64::from_bits(x.to_bits() & 0xFFF0_0000_0000_0000)
    } else {
        1.0
    }
}

fn range(x: &[f64]) -> Result<(f64, f64), FitError> {
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for &v in x {
        lo = total_min(lo, v)?;
        hi = total_max(hi, v)?;
    }
    Ok((lo, hi))
}

/// An axis with the points measured about it.
struct Axis {
    fr: Frame,
    /// Distance of each point.
    rho: Vec<f64>,
    lo: f64,
    hi: f64,
}

impl Axis {
    fn new(q: &[f64], p0: V3, d: V3) -> Result<Axis, FitError> {
        let a = unit_direction(d)?;
        let (e1, e2) = init::basis(a)?;
        let rho = distances(q, p0, a).map_err(cert_err)?;
        let (lo, hi) = range(&rho)?;
        Ok(Axis { fr: Frame { p0, a, e1, e2, r0: 0.5 * (lo + hi) }, rho, lo, hi })
    }

    fn spread(&self) -> f64 {
        self.hi - self.lo
    }

    /// The angle of each point about the axis and its place along it.
    fn places(&self, q: &[f64]) -> Result<(Vec<f64>, Vec<f64>), FitError> {
        let n = q.len() / 3;
        let (mut angle, mut along) = (alloc(n)?, alloc(n)?);
        for x in q.chunks_exact(3) {
            let w = [x[0] - self.fr.p0[0], x[1] - self.fr.p0[1], x[2] - self.fr.p0[2]];
            angle.push(f::atan2(red::dot(&w, &self.fr.e2)?, red::dot(&w, &self.fr.e1)?)?);
            along.push(red::dot(&w, &self.fr.a)?);
        }
        Ok((angle, along))
    }
}

/// The full turn less the largest gap between neighbouring angles, which must reach the least
/// coverage asked for.
pub(crate) fn coverage(mut angle: Vec<f64>, need: f64) -> Result<f64, FitError> {
    let n = angle.len();
    angle.sort_unstable_by(f64::total_cmp);
    let turn = core::f64::consts::TAU;
    let mut gap = match (angle.first(), angle.last()) {
        (Some(first), Some(last)) => (first + turn) - last,
        _ => turn,
    };
    for w in angle.windows(2) {
        gap = total_max(gap, w[1] - w[0])?;
    }
    let coverage = total_max(0.0, turn - gap)?;
    if coverage < need {
        return Err(FitError::InsufficientCoverage { n, coverage, need });
    }
    Ok(coverage)
}

/// The part of the surface each point lies on: a sector about the axis and a part along it.
pub(crate) fn cells(angle: &[f64], along: &[f64]) -> Result<Vec<usize>, FitError> {
    let (lo, hi) = range(along)?;
    let mut out = alloc(angle.len())?;
    for (a, t) in angle.iter().zip(along) {
        let turn = (a / core::f64::consts::TAU + 0.5) * SECTORS as f64;
        let part = if hi > lo { (t - lo) / (hi - lo) * PARTS as f64 } else { 0.0 };
        // The casts saturate.
        out.push((turn as usize).min(SECTORS - 1) * PARTS + (part as usize).min(PARTS - 1));
    }
    Ok(out)
}

/// The slabs of the global check for a part of inner radius `r`.
fn slabs(q: &[f64], angle: &[f64], along: &[f64], r: f64) -> Result<Vec<global::Slab>, FitError> {
    let turn = core::f64::consts::TAU;
    let mut sorted = angle.to_vec();
    sorted.sort_unstable_by(f64::total_cmp);
    // The points cover the angles from the end of the largest gap on.
    let (mut from, mut gap) = match (sorted.first(), sorted.last()) {
        (Some(&first), Some(&last)) => (first, (first + turn) - last),
        _ => return Ok(Vec::new()),
    };
    for w in sorted.windows(2) {
        if w[1] - w[0] > gap {
            (from, gap) = (w[1], w[1] - w[0]);
        }
    }
    let covered = turn - gap;
    let mut sector = alloc(angle.len())?;
    for a in angle {
        let past = if *a < from { a - from + turn } else { a - from };
        // The cast saturates.
        sector.push(((past / covered * global::SLAB_SECTORS as f64) as usize).min(global::SLAB_SECTORS - 1));
    }
    global::slabs(q, &sector, along, total_min(0.5, covered)? * r)
}

/// Of each cell, the lowest point below `lo` and the highest above `hi`.
fn extremes(value: &[f64], cell: &[usize], lo: f64, hi: f64) -> Result<Vec<u32>, FitError> {
    let mut low = vec![(lo, None); SECTORS * PARTS];
    let mut high = vec![(hi, None); SECTORS * PARTS];
    for (i, (&v, &c)) in value.iter().zip(cell).enumerate() {
        let i = u32::try_from(i).map_err(|_| num("index"))?;
        let (Some(l), Some(h)) = (low.get_mut(c), high.get_mut(c)) else {
            return Err(num("cell"));
        };
        if v < l.0 {
            *l = (v, Some(i));
        }
        if v > h.0 {
            *h = (v, Some(i));
        }
    }
    Ok(low.into_iter().chain(high).filter_map(|x| x.1).collect())
}

/// Adds `more` to the ascending list `subset`; whether anything was new.
fn grow(subset: &mut Vec<u32>, more: &[u32]) -> Result<bool, FitError> {
    let before = subset.len();
    subset.try_reserve(more.len()).map_err(|_| num("allocation_failed"))?;
    subset.extend_from_slice(more);
    subset.sort_unstable();
    subset.dedup();
    Ok(subset.len() > before)
}

/// A local minimum.
struct Local {
    /// A point on the axis and its direction.
    axis: (V3, V3),
    contacts: Vec<RowLabel>,
    /// Six contacts certified against every point.
    certified: Option<Certified>,
    /// Form unit of the certificate.
    k: f64,
    iterations: u32,
}

/// Step 3 from `axis`. `subset` keeps the points added.
fn solve_local(
    q: &[f64],
    axis: &Axis,
    cell: &[usize],
    subset: &mut Vec<u32>,
    cfg: &SeqConfig,
) -> Result<Local, FitError> {
    let k = power_of_two(axis.spread());
    let (mut size, mut iterations) = (0.0_f64, 0_u32);
    for x in q {
        size = total_max(size, x.abs())?;
    }
    // Distances carry a rounding of about 1e-16 of the size, which the solver sees over `k`.
    let data_scale = total_max(1.0, 1.5e-5 * size / k)?;
    let part = |idx: Vec<u32>| MzCyl { q, idx, fr: axis.fr, k, data_scale };
    grow(subset, &extremes(&axis.rho, cell, f64::INFINITY, f64::NEG_INFINITY)?)?;
    let mut x = [0.0; 4];
    for _ in 0..MAX_SUBSET_ROUNDS {
        let mut idx = alloc(subset.len())?;
        idx.extend_from_slice(subset);
        let prob = part(idx);
        let start = prob.lift(x).map_err(cert_err)?;
        let (set, mut certified, n) = match seq::solve(&prob, &start, cfg) {
            Ok(o) => (o.certified.certificate().active_set().to_vec(), Some(o.certified), o.iterations),
            Err(e) => {
                let c = certify_set(&prob, &e.active_set, cfg.kind, &cfg.cert).ok();
                (e.active_set, c, e.iterations)
            }
        };
        iterations = iterations.saturating_add(n);
        let start: [f64; NP] = start.try_into().map_err(|_| num("params"))?;
        let (p, set) = match &certified {
            Some(c) => (c.params().try_into().map_err(|_| num("params"))?, set),
            // Where the contacts lead to nothing narrower, the axis stays as it is.
            None => match polish::narrowest(&prob, &set)? {
                Some((p, set)) if p[4] - p[5] < start[4] - start[5] => (p, set),
                _ => (start, Vec::new()),
            },
        };
        x = [p[0], p[1], p[2], p[3]];
        let at = prob.axis(&p).map_err(cert_err)?;
        let mut h = distances(q, at.0, at.1).map_err(cert_err)?;
        for v in &mut h {
            *v = (*v - axis.fr.r0) / k;
        }
        if grow(subset, &extremes(&h, cell, p[5], p[4])?)? {
            continue;
        }
        if certified.is_some() {
            let mut all = alloc(q.len() / 3)?;
            all.extend(0..u32::try_from(q.len() / 3).map_err(|_| num("index"))?);
            certified = certify_set(&part(all), &set, cfg.kind, &cfg.cert).ok();
        }
        return Ok(Local { axis: at, contacts: set, certified, k, iterations });
    }
    Err(FitError::SeqFailed { cause: "subset_rounds", starts: 1 })
}

fn check_params(pts: &PointsView<'_>, params: &FitParams) -> Result<(), FitError> {
    params.validate(pts)?;
    if params.method != Method::MinimumZone {
        return Err(FitError::InvalidParams { field: "method" });
    }
    if params.weights != Weights::Uniform {
        return Err(FitError::InvalidParams { field: "weights" });
    }
    if !params.constraints.iter().all(|c| matches!(c, Constraint::NearAxisDirection(_))) {
        return Err(FitError::InvalidParams { field: "constraints" });
    }
    Ok(())
}

/// Step 2: the least-squares axis in scaled units, and the doubt about its radius.
fn start(
    pts: &PointsView<'_>,
    params: &FitParams,
    c: &Centred,
    seed: Option<u64>,
) -> Result<(Axis, Option<[f64; 2]>), FitError> {
    let mut lp = FitParams::new(Method::LeastSquares);
    lp.thresholds = params.thresholds;
    // About where the axis points, if the caller knows it: few points can lie on several cylinders.
    lp.constraints.clone_from(&params.constraints);
    let ls = ls_cyl::fit_cylinder(pts, &lp, Some(seed.unwrap_or(ls_cyl::DEFAULT_SEED)))?;
    match ls.result.feature {
        FittedFeature::Cylinder { p, d, .. } => Ok((Axis::new(c.xyz(), c.map().forward(p)?, d)?, ls.doubt)),
        _ => Err(FitError::InvalidParams { field: "start" }),
    }
}

/// The result for the axis `(p, d)` and the radii `lo` and `hi`, all in scaled units.
fn assemble(
    c: &Centred,
    (p, d): (V3, V3),
    (lo, hi): (f64, f64),
    width: f64,
    start_width: f64,
) -> Result<MzCylinder, FitError> {
    let map = c.map();
    let d = unit_direction(d)?;
    let r = 0.5 * (lo + hi);
    let rho = distances(c.xyz(), p, d).map_err(cert_err)?;
    let mut residuals = alloc(rho.len())?;
    for (index, &x) in rho.iter().enumerate() {
        let outside = map.inverse_length(total_max(x - hi, lo - x)?)?;
        if outside > SIDE_TOL {
            return Err(FitError::SideViolation { index, violation: outside });
        }
        residuals.push(map.inverse_length(x - r)?);
    }
    Ok(MzCylinder {
        algorithm: algorithm(),
        feature: map.inverse_feature(&FittedFeature::Cylinder { p, d, r })?.canonical()?,
        width: map.inverse_length(width)?,
        lower_bound: 0.0,
        r_inner: map.inverse_length(lo)?,
        r_outer: map.inverse_length(hi)?,
        stats: ResidualStats::of(&residuals)?,
        residuals,
        critical_points: Vec::new(),
        certificate: None,
        local_optimum_only: false,
        doubt: None,
        global: None,
        coverage: 0.0,
        start_width: map.inverse_length(start_width)?,
        form_scale: 1.0,
        iterations: 0,
    })
}

/// Whether the width, in scaled units, is more than [`MAX_GAP`] above its lower bound.
fn unproven(width: f64, lower: f64) -> bool {
    let gap = width - lower;
    gap.is_nan() || gap > MAX_GAP * width + 2.0 * GLOBAL_ABS_TOL
}

/// Fits the minimum-zone cylinder. A fit whose width is not proven to within [`MAX_GAP`] comes back
/// with `local_optimum_only` set.
///
/// # Errors
///
/// The contract's checks, the least-squares fit's errors, [`FitError::InsufficientCoverage`],
/// [`FitError::IllConditionedMeasure`] (`aspect`), [`FitError::SeqFailed`] when the subset of step 3
/// does not settle, and [`FitError::SideViolation`].
pub fn fit_mz_cylinder(
    pts: &PointsView<'_>,
    params: &FitParams,
    seed: Option<u64>,
    cfg: Option<&SeqConfig>,
) -> Result<MzCylinder, FitError> {
    fit_within(pts, params, seed, cfg, MAX_RESTARTS)
}

fn fit_within(
    pts: &PointsView<'_>,
    params: &FitParams,
    seed: Option<u64>,
    cfg: Option<&SeqConfig>,
    max_restarts: u32,
) -> Result<MzCylinder, FitError> {
    check_params(pts, params)?;
    let (c, _) = check_points(Primitive::Cylinder, pts, &params.thresholds)?;
    let (q, need) = (c.xyz(), params.thresholds.min_coverage);
    let (mut axis, doubt) = start(pts, params, &c, seed)?;
    let start_width = axis.spread();
    let (angle, along) = axis.places(q)?;
    let mut cell = cells(&angle, &along)?;
    let covered = coverage(angle, need)?;
    let (lo, hi) = range(&along)?;
    let aspect = (hi - lo) / axis.fr.r0;
    if aspect.is_nan() || aspect < MIN_ASPECT {
        return Err(FitError::IllConditionedMeasure { measure: "aspect", value: aspect });
    }
    if start_width <= FORM_FLOOR {
        let mut m = assemble(&c, (axis.fr.p0, axis.fr.a), (axis.lo, axis.hi), start_width, start_width)?;
        (m.coverage, m.doubt) = (covered, doubt);
        return Ok(m);
    }
    let default_cfg = seq_config();
    let cfg = cfg.unwrap_or(&default_cfg);
    let (mut subset, mut restarts, mut iterations) = (Vec::new(), 0, 0_u32);
    let mut check = global::Check::within(params.near_axis_direction().map(unit_direction).transpose()?)?;
    loop {
        pts.go_on()?;
        let mut local = solve_local(q, &axis, &cell, &mut subset, cfg)?;
        iterations = iterations.saturating_add(local.iterations);
        let mut fitted = Axis::new(q, local.axis.0, local.axis.1)?;
        // The measured width contains every point: an upper bound of the least one.
        let mut width = fitted.spread();
        let target = width - (GLOBAL_REL_TOL * width + GLOBAL_ABS_TOL);
        // The search adds what it needs to these points, and is faster the fewer they are.
        let first: Vec<u32> = if local.contacts.is_empty() {
            subset.iter().step_by(1 + subset.len() / FIRST_POINTS).copied().collect()
        } else {
            local.contacts.iter().map(|l| l.point).collect()
        };
        let (angle, along) = fitted.places(q)?;
        let slabs = slabs(q, &angle, &along, fitted.lo)?;
        let found = check.run(q, &first, &slabs, target, ENOUGH_GAP.map(|gap| width * (1.0 - gap)))?;
        if let Some((p, d)) = found.better {
            let better = Axis::new(q, p, d)?;
            if restarts < max_restarts {
                restarts += 1;
                axis = better;
                let (angle, along) = axis.places(q)?;
                cell = cells(&angle, &along)?;
                continue;
            }
            // No more starts: the better axis is the fit as it is, without contacts.
            if better.spread() < width {
                (width, fitted) = (better.spread(), better);
                local = Local { axis: (p, d), contacts: Vec::new(), certified: None, ..local };
            }
        }
        let flagged = unproven(width, found.lower);
        let mut m = assemble(&c, local.axis, (fitted.lo, fitted.hi), width, start_width)?;
        m.coverage = coverage(fitted.places(q)?.0, need)?;
        m.critical_points = local.contacts;
        (m.local_optimum_only, m.doubt) = (flagged, doubt);
        m.lower_bound = c.map().inverse_length(total_max(0.0, found.lower)?)?;
        m.global = Some(GlobalCheck { caps: check.caps, passes: check.passes, depth: check.depth, restarts });
        m.form_scale = local.k;
        m.iterations = iterations;
        if let Some(certified) = local.certified {
            let mut certificate = certified.into_certificate();
            if flagged && !certificate.flags().local_optimum_only {
                certificate.set_local_optimum_only().map_err(|_| num("cert_flag"))?;
            }
            m.certificate = Some(certificate);
        }
        return Ok(m);
    }
}

impl Fit for CylinderMz {
    fn algorithm_id(&self) -> AlgorithmId {
        algorithm()
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, seed: Option<u64>) -> Result<FitResult, FitError> {
        let m = fit_mz_cylinder(pts, params, seed, None)?;
        if m.doubt.is_some() {
            return Err(FitError::FlaggedFit { local_optimum_only: true, suspect_axis: true, rms_ratio: 1.0 });
        }
        to_fit_result(m)
    }

    /// [`Fit::fit`]; a radius that is somewhat in doubt is given with its flag.
    fn fit_flagged(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        seed: Option<u64>,
    ) -> Result<(FitResult, bool), FitError> {
        let m = fit_mz_cylinder(pts, params, seed, None)?;
        let flag = m.doubt.is_some();
        to_fit_result(m).map(|r| (r, flag))
    }
}

/// The contract's result. Its certificate has the contacts as support and the distance between the
/// width and its lower bound as gap; a perfect cylinder has none.
///
/// # Errors
///
/// [`FitError::FlaggedFit`] for a fit marked `local_optimum_only`, and the contract's own checks.
pub fn to_fit_result(m: MzCylinder) -> Result<FitResult, FitError> {
    if m.local_optimum_only {
        return Err(FitError::FlaggedFit { local_optimum_only: true, suspect_axis: false, rms_ratio: 1.0 });
    }
    let (stop, certificate) = match m.global {
        None => (StopReason::ClosedForm, None),
        Some(_) => {
            let mut support = alloc(m.critical_points.len())?;
            support.extend(m.critical_points.iter().map(|l| l.point as usize));
            support.sort_unstable();
            support.dedup();
            (StopReason::Exchange, Some(contract::Certificate { support, gap: m.width - m.lower_bound }))
        }
    };
    let cond = m.certificate.as_ref().map_or(0.0, Certificate::cond);
    let diagnostics = FitDiagnostics { grad_norm: 0.0, rank: NP, cond, iterations: m.iterations as usize, stop };
    FitResult::assemble(&m.feature, m.residuals, diagnostics, certificate, m.algorithm)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    /// Scattered points, for which the solver ends with six contacts and a certificate at a local
    /// minimum. With no start left the better axis that the search found is the fit, and has neither.
    #[test]
    fn the_last_better_axis_has_no_contacts() {
        let mut x = 5_u64;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 11) as f64 / (1_u64 << 53) as f64
        };
        let mut params = FitParams::new(Method::MinimumZone);
        // The points alone do not show the axis.
        params.constraints.push(Constraint::NearAxisDirection([0.0, 0.0, 1.0]));
        let mut seen = 0;
        for _ in 0..500 {
            if seen == 2 {
                break;
            }
            let mut p = Vec::new();
            for _ in 0..12 {
                let (t, r) = (core::f64::consts::TAU * next(), 1.0 + 0.2 * (next() - 0.5));
                p.extend([r * t.cos(), r * t.sin(), next() - 0.5]);
            }
            let pts = PointsView::new(&p, None).unwrap();
            let (c, _) = check_points(Primitive::Cylinder, &pts, &params.thresholds).unwrap();
            let q = c.xyz();
            // So rough a set can also lie on a cylinder across it.
            let Ok((axis, _)) = start(&pts, &params, &c, None) else { continue };
            let (angle, along) = axis.places(q).unwrap();
            let cell = cells(&angle, &along).unwrap();
            let Ok(local) = solve_local(q, &axis, &cell, &mut Vec::new(), &seq_config()) else { continue };
            let width = Axis::new(q, local.axis.0, local.axis.1).unwrap().spread();
            let width = c.map().inverse_length(width).unwrap();
            let m = fit_within(&pts, &params, None, None, 0).unwrap();
            if local.contacts.is_empty() || m.width == width {
                // One the search has proven, with the contacts it has.
                assert_eq!(m.critical_points.len(), local.contacts.len());
                continue;
            }
            assert!(m.width < width && m.critical_points.is_empty() && m.certificate.is_none());
            seen += 1;
        }
        assert_eq!(seen, 2, "sets where the search ends with a better axis");
    }

    /// A square tube, on which the solver ends at a local minimum: the better axis that the search finds
    /// is the fit where no start is left for it, without the contacts of the other one.
    #[test]
    fn the_last_better_axis_is_kept() {
        let (mut p, mut normals) = (Vec::new(), Vec::new());
        for i in 0..48 {
            let t = f64::from(i % 24) * core::f64::consts::TAU / 24.0 + 0.001;
            let r = 0.02 / t.cos().abs().max(t.sin().abs());
            // The points alone do not show the axis: as good a cylinder lies across the tube.
            normals.extend([t.cos(), t.sin(), 0.0]);
            p.extend([r * t.cos(), r * t.sin(), 0.05 * f64::from(i / 24)]);
        }
        let pts = PointsView::new(&p, Some(&normals)).unwrap();
        let params = FitParams::new(Method::MinimumZone);
        let fits = [0, 1, 2].map(|n| fit_within(&pts, &params, None, None, n).unwrap());
        for (n, m) in (0..).zip(&fits) {
            assert_eq!(m.global.unwrap().restarts, n);
            assert!(m.critical_points.is_empty() && m.certificate.is_none() && m.local_optimum_only);
            let (lo, hi) = m.residuals.iter().fold((0.0_f64, 0.0_f64), |(lo, hi), &r| (lo.min(r), hi.max(r)));
            assert!((hi - lo - m.width).abs() <= 1e-16, "{n}: {:e} {:e}", hi - lo, m.width);
        }
        // With all its starts the fit ends at 7.0162 mm.
        let best = 7.016_25e-3;
        assert!(fits[0].width > fits[1].width && fits[1].width > fits[2].width && fits[2].width > best);
        let refused = to_fit_result(fits[2].clone()).unwrap_err();
        assert!(matches!(refused, FitError::FlaggedFit { local_optimum_only: true, .. }), "{refused:?}");
        // Every bound holds for that one too.
        assert!(fits.iter().all(|m| m.lower_bound <= best));
    }

    #[test]
    fn one_percent_is_the_limit() {
        assert!(!unproven(1e-3, 0.9901e-3) && unproven(1e-3, 0.9899e-3));
        // Widths near the rounding of the coordinates.
        assert!(!unproven(1e-12, 0.0) && unproven(1e-11, 0.0));
        assert!(unproven(1e-3, f64::NEG_INFINITY) && unproven(1e-3, f64::NAN));
    }
}
