//! Maximum inscribed cylinder. Spec node `KRN.ENV.MIC.CYL`.
//!
//! The largest cylinder that holds no point, with its axis near the least-squares axis: the mating
//! envelope of a bore. [`fit_mic_cylinder`] returns the whole [`MicCylinder`]; [`MicCylinderFit`] is
//! `fit.cylinder.mi@1.0.0` as a [`Fit`]. The ID uses the shared contract's slug `mi`, as
//! `mic_cirsph`; the leaf's text says `mic`.
//!
//! # Pinned procedure
//!
//! 1. **Parameters.** [`FitParams::validate`]; method [`Method::MaximumInscribed`], uniform weights, at
//!    most a fixed axis direction (`InvalidParams` `method` / `weights` / `constraints`);
//!    [`MicParams::check`] (`tr_fraction` is required).
//! 2. **Fixed direction** (REQ-004). The points are projected along it and
//!    `mic_cirsph::fit_mic_circle2d` gives the circle; the cylinder along the direction through its
//!    centre is the result, with the circle's proof. Rules 3 to 9 are for a free axis.
//! 3. **Start.** `contract::check_points`, then the least-squares cylinder of `ls_cyl::fit_cylinder`
//!    with the seed; its errors pass through. A flagged one flags this fit.
//! 4. **Frame and region.** `mic_tr::TrustRegion` of the least-squares cylinder, on the centred, scaled
//!    points. Its prism of 32 facets about the axis holds the axis **where it crosses the planes
//!    through the first and the last point along the start axis**, so the axis stays in the region
//!    over the whole length of the points, which bounds its tilt too. The leaf asks for the axis
//!    point; at mid-length it then lies in the region as well, since the region is convex. A half
//!    length below [`MIN_ASPECT`] of the radius is `IllConditionedMeasure{measure: "length_over_radius"}`:
//!    no tilt could be told from a shift.
//! 5. **Solve** (`problem`). The crossings and the radius are the parameters, which are the leaf's
//!    two tangents and two offsets in other units. LP steps of `fid_solv::seq` with
//!    `CertKind::Envelope` from `starts` seeded starts, each crossing moved by at most half the
//!    region's inradius (stream [`STREAM`]), the radius that of the nearest point.
//! 6. **Working set.** Up to [`WORKING_ALL`] points all own rows; a larger cloud starts with an even
//!    stride and the [`WORKING_ADD`] nearest points of every start, and takes in the nearest
//!    points inside a converged start's cylinder until there is none, as `mz_sph` does.
//! 7. **Boundary** (REQ-003). A facet in the selected certificate's active set, or a crossing that
//!    fails `TrustRegion::check_boundary`, is [`FitError::UnboundedEnvelope`].
//! 8. **Result** (REQ-002). The contacts are the points of the active set, five of them; the radius is
//!    recomputed as their least distance from the certified axis; a point inside by more than
//!    [`INSIDE_TOL`] is `SideViolation`. When no start is certified, or the vertex leaves a point inside, as with form below a millionth of the
//!    size or with even or symmetric points, the axis is that of `radial`: there is no certificate, the
//!    contacts are at most 16 of the points at the radius, and the fit stands only if rule 9 proves
//!    it (else `SeqFailed`).
//! 9. **Global proof** (`global`). `passed` when no axis in the region has an empty cylinder larger by
//!    more than `CROSS_TOL` times the radius plus the certificate's bound; where that takes too long,
//!    by more than [`FORM_TOL`] of the form. The tolerance used is the `gap` of the result. A better axis joins the
//!    starts and rules 5 to 9 run again, at most [`MAX_RESCUES`] times. Unless it passed,
//!    `local_optimum_only` is set.
//! 10. **Trait.** [`Fit::fit`] refuses a flagged fit ([`FitError::FlaggedFit`]).
//!
//! D0 for a seed, KNP-1: single thread, no FMA, no `f64::min`/`max`, no hashing.

mod global;
mod problem;

pub use crate::mcc_cyl::{CrossOutcome, Optimality};
pub use crate::mic_cirsph::{MicParams, INSIDE_TOL};

use core::cmp::Ordering;

use fid_kci::AlgorithmId;
use fid_num::{f, NumError};
use fid_solv::cert::{CertError, Certificate, Certified};
use fid_solv::mstart::{self, MultiStartError, StartError, StartSpec, StartSummary};
use fid_solv::seq::{self, SolverError};
use fid_types::Determinism;

use crate::contract::{
    self, check_points, command_row, foot_of_perpendicular, Centred, CommandRow, Constraint, Fit, FitDiagnostics,
    FitError, FitParams, FitResult, FittedFeature, Method, PointsView, Primitive, Stop, StopReason, Weights, V3,
};
use crate::ls_lin::projection_frame;
use crate::mic_cirsph::{self, CROSS_TOL, MAX_RESCUES};
use crate::mic_tr::TrustRegion;
use crate::radial::{AxisFrame, Cloud, Found, Goal, Radial, Region, Shape};
use crate::{ls_cyl, mic_tr};
use problem::{split, MicCyl, NP};

/// Algorithm version of `fit.cylinder.mi`.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// Seed when `seed` is `None`.
pub const DEFAULT_SEED: u64 = 0;
/// `fid_num::rng` stream of the starts.
pub const STREAM: u64 = 7;
/// Agreement of the certified starts, times the radius \[unverified\].
pub const AGREE_TOL: f64 = 1e-9;
/// Least half length of the points, in radii (rule 4) \[unverified\].
pub const MIN_ASPECT: f64 = 0.05;
/// Clouds of at most this many points are solved whole (rule 6).
pub const WORKING_ALL: usize = 512;
/// Points per start that join the working set at a time (rule 6).
pub const WORKING_ADD: usize = 64;
/// Largest working set.
pub const WORKING_CAP: usize = 16_384;
/// The wider tolerance of rule 9, as a fraction of the form: the spread of the distances.
pub const FORM_TOL: f64 = 0.01;
/// Most rounds (rule 6).
pub const MAX_ROUNDS: usize = 64;

const OP: &str = "fit.mic_cyl";

/// `fit.cylinder.mi@1.0.0` through the [`Fit`] trait.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MicCylinderFit {
    pub mic: MicParams,
}

/// The global proof (rule 9).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CrossCheck {
    pub outcome: CrossOutcome,
    /// Cubes examined and distances computed.
    pub cells: u32,
    pub work: u64,
}

/// A maximum inscribed cylinder with its record.
#[derive(Debug, Clone, PartialEq)]
pub struct MicCylinder {
    pub algorithm: AlgorithmId,
    /// The axis through the foot of the perpendicular from the centroid, metres.
    pub feature: FittedFeature,
    /// `rho_i - r` per point, metres (not below `-INSIDE_TOL`).
    pub residuals: Vec<f64>,
    /// Point indices of the contacts, ascending.
    pub contacts: Vec<u32>,
    /// `max(0, -min_i residual)`, metres.
    pub max_violation: f64,
    /// The certificate of the vertex; `None` when the contacts are not one (rule 8).
    pub certificate: Option<Certificate>,
    /// How far the radius can be from the largest one in the region, metres: the tolerance with which
    /// rule 9 proved it, and `max_violation`, by which the axis falls short of the radius of its contacts. Without a
    /// proof it is the radius of the trust region.
    pub gap: f64,
    pub optimality: Optimality,
    /// The certified starts agree within [`AGREE_TOL`].
    pub agreement: bool,
    /// The optimum over the region is not proven, or the start was flagged.
    pub local_optimum_only: bool,
    pub cross_check: CrossCheck,
    /// Starts added from better axes (rule 9).
    pub rescue_starts: u32,
    /// The region of record, metres, and the least distance of the axis from its boundary.
    pub trust_region: TrustRegion,
    pub boundary_distance_m: f64,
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

/// `fit.cylinder.mi@1.0.0`.
pub fn algorithm() -> AlgorithmId {
    AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Cylinder.slug().to_string(),
        method: Method::MaximumInscribed.slug().to_string(),
        version: VERSION,
    }
}

/// The command data row `fit.mi_cylinder@1` (W2, dry run R1, D0 for a seed).
pub fn mic_command_row() -> Result<CommandRow, FitError> {
    command_row(Primitive::Cylinder, Method::MaximumInscribed, VERSION, Determinism::D0)
}

/// Rule 1.
fn check_params(pts: &PointsView<'_>, params: &FitParams, mic: &MicParams) -> Result<(), FitError> {
    params.validate(pts)?;
    if params.method != Method::MaximumInscribed {
        return Err(FitError::InvalidParams { field: "method" });
    }
    if params.weights != Weights::Uniform {
        return Err(FitError::InvalidParams { field: "weights" });
    }
    if !params
        .constraints
        .iter()
        .all(|c| matches!(c, Constraint::FixedAxisDirection(_) | Constraint::NearAxisDirection(_)))
    {
        return Err(FitError::InvalidParams { field: "constraints" });
    }
    mic.check()
}

/// The maximum inscribed cylinder with its record.
///
/// # Errors
///
/// `InvalidParams` (rule 1, and `boundary_tol` below the region's rounding floor), the errors of the
/// checks and of the least-squares start, `IllConditionedMeasure` (rule 4), [`FitError::SeqFailed`]
/// when no start is certified, [`FitError::UnboundedEnvelope`] (rule 7),
/// [`FitError::SideViolation`] (rule 8) and `Num`.
pub fn fit_mic_cylinder(
    pts: &PointsView<'_>,
    params: &FitParams,
    mic: &MicParams,
    seed: Option<u64>,
) -> Result<MicCylinder, FitError> {
    fit(pts, params, (mic, false), None, seed)
}

/// [`fit_mic_cylinder`] for whoever takes an answer with its words: a fit without a certificate and a proof is given with
/// its flag and not refused.
///
/// # Errors
///
/// As [`fit_mic_cylinder`], and [`FitError::AxisAmbiguous`].
pub fn fit_mic_cylinder_flagged(
    pts: &PointsView<'_>,
    params: &FitParams,
    mic: &MicParams,
    seed: Option<u64>,
) -> Result<MicCylinder, FitError> {
    let (mut m, doubt) = ls_cyl::of_one_axis(pts, params, axis, |near| fit(pts, params, (mic, true), near, seed))?;
    m.local_optimum_only |= doubt.is_some();
    Ok(m)
}

/// [`fit_mic_cylinder`] of a feature whose direction `near` is known, for example from the CAD model: the trust region
/// is about the least-squares axis near it. With few points another cylinder can lie across the feature and fit
/// as well. The caller looks at how far the axis is from `near`.
///
/// # Errors
///
/// As [`fit_mic_cylinder`].
pub fn fit_mic_cylinder_near(
    pts: &PointsView<'_>,
    params: &FitParams,
    mic: &MicParams,
    near: V3,
    seed: Option<u64>,
) -> Result<MicCylinder, FitError> {
    fit(pts, params, (mic, false), Some(near), seed)
}

fn axis(m: &MicCylinder) -> Option<V3> {
    match m.feature {
        FittedFeature::Cylinder { d, .. } => Some(d),
        _ => None,
    }
}

/// [`fit_mic_cylinder`]; if `open`, a fit that has neither a certificate nor a proof is given with its flag.
fn fit(
    pts: &PointsView<'_>,
    params: &FitParams,
    (mic, open): (&MicParams, bool),
    near: Option<V3>,
    seed: Option<u64>,
) -> Result<MicCylinder, FitError> {
    check_params(pts, params, mic)?;
    let (c, _) = check_points(Primitive::Cylinder, pts, &params.thresholds)?;
    match params.fixed_axis_direction() {
        Some(d) => fixed(pts, &c, params, (mic, open), d, seed),
        None => free(pts, &c, params, (mic, open), near, seed.unwrap_or(DEFAULT_SEED)),
    }
}

/// Rule 2.
fn fixed(
    pts: &PointsView<'_>,
    c: &Centred,
    params: &FitParams,
    (mic, open): (&MicParams, bool),
    d: V3,
    seed: Option<u64>,
) -> Result<MicCylinder, FitError> {
    let centroid = c.map().centroid();
    let mut p = params.clone();
    p.constraints = vec![Constraint::ProjectionPlane { p: centroid, n: d }];
    let m = mic_cirsph::circle(pts, &p, mic, seed, open)?;
    let FittedFeature::Circle2 { c: [u, v], r } = m.feature else { return Err(num("circle")) };
    let (o, e1, e2) = projection_frame(&p)?;
    let at = [0, 1, 2].map(|k| o[k] + (u * e1[k] + v * e2[k]));
    let feature = FittedFeature::Cylinder { p: at, d, r }.canonical()?;
    let failed = failures(&m.per_start);
    Ok(MicCylinder {
        algorithm: algorithm(),
        feature,
        residuals: m.residuals,
        contacts: m.contacts,
        max_violation: m.max_violation,
        certificate: m.certificate,
        gap: m.gap,
        optimality: m.optimality,
        agreement: m.agreement,
        local_optimum_only: m.local_optimum_only,
        cross_check: CrossCheck {
            outcome: m.cross_check.outcome,
            cells: m.cross_check.cells,
            work: m.cross_check.work,
        },
        rescue_starts: m.rescue_starts,
        trust_region: m.trust_region,
        boundary_distance_m: m.boundary_distance_m,
        starts: mic.starts,
        failed_starts: failed,
    })
}

fn failures<E>(per_start: &[StartSummary<E>]) -> u32 {
    per_start.iter().filter(|s| matches!(s, StartSummary::Failed(_))).count() as u32
}

/// Rule 4: the points in the frame of the region's axis.
fn local<'a>(q: &[f64], tr: &TrustRegion, stop: Stop<'a>) -> Result<(AxisFrame, Cloud<'a>), FitError> {
    let (Some(a), rows) = (tr.axis(), tr.rows()?) else { return Err(num("region_axis")) };
    // Facet k has the normal cos(k pi / 16) e1 + sin(k pi / 16) e2.
    let (Some(&e1), Some(&e2)) = (rows.a.first(), rows.a.get(8)) else { return Err(num("region_rows")) };
    Cloud::about(q, (tr.centre(), a), (e1, e2), stop)
}

/// The at most [`WORKING_ADD`] points nearest to the axis `x` within `lim`, but not those of `known`.
fn nearest(d: &[f64], lim: f64, known: &[u32], into: &mut Vec<u32>) {
    let mut found: Vec<(f64, u32)> = d.iter().zip(0u32..).filter(|(d, _)| **d < lim).map(|(d, i)| (*d, i)).collect();
    found.retain(|(_, i)| known.binary_search(i).is_err());
    found.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    into.extend(found.iter().take(WORKING_ADD).map(|&(_, i)| i));
}

/// A vertex, or an axis that needs the proof.
enum Best {
    Certified(Box<Certified>),
    Found(Box<Found>, &'static str),
}

struct Solved {
    best: Best,
    agreement: bool,
    failed: u32,
}

/// Rules 5 and 6 from the start axes `at`.
fn solve(prob: &mut MicCyl<'_>, at: &[[f64; 4]], mic: &MicParams) -> Result<Solved, FitError> {
    let n = prob.cloud.n();
    let mut starts = alloc(at.len())?;
    for x in at {
        prob.cloud.stop.go_on()?;
        starts.push(vec![x[0], x[1], x[2], x[3], prob.nearest(x).map_err(cert_err)?]);
    }
    let r0 = prob.start.last().copied().ok_or(num("start"))?;
    let tolerances = [AGREE_TOL * r0; NP];
    for _ in 0..MAX_ROUNDS {
        prob.idx.sort_unstable();
        prob.idx.dedup();
        if prob.idx.len() > WORKING_CAP {
            break;
        }
        let out = match mstart::run_listed(&starts, &tolerances, |start| {
            let o = seq::solve(&*prob, start, &mic.seq)?;
            let (value, params) = (o.certified.value(), o.certified.params().to_vec());
            Ok((o.certified, value, params))
        }) {
            Ok(o) => o,
            Err(MultiStartError::AllFailed(errs)) => {
                prob.cloud.stop.go_on()?;
                let cause = errs.first().map_or("no_starts", seq_cause);
                let Some(best) = found(prob, at, mic.starts)? else {
                    return Err(FitError::SeqFailed { cause, starts: starts.len() as u32 });
                };
                let best = Best::Found(Box::new(best), cause);
                return Ok(Solved { best, agreement: false, failed: starts.len() as u32 });
            }
            Err(MultiStartError::InvalidSpec(_)) => return Err(FitError::InvalidParams { field: "start_spec" }),
        };
        prob.cloud.stop.go_on()?;
        let mut added = Vec::new();
        if prob.idx.len() < n {
            for s in &out.per_start {
                let StartSummary::Converged { params, .. } = s else { continue };
                prob.cloud.stop.go_on()?;
                let (x, r) = split(params).map_err(cert_err)?;
                nearest(&prob.cloud.distances(&x)?, r, &prob.idx, &mut added);
            }
        }
        if added.is_empty() {
            return Ok(Solved {
                best: Best::Certified(Box::new(out.best)),
                agreement: out.agreement,
                failed: failures(&out.per_start),
            });
        }
        prob.idx.extend(added);
    }
    Err(num("working_set_limit"))
}

fn seq_cause(e: &StartError<SolverError>) -> &'static str {
    match e {
        StartError::Solver(s) => s.cause.code(),
        StartError::Numeric(_) => "numeric",
        StartError::ParamLength { .. } => "param_length",
    }
}

/// The axis of `radial` from the first start and from those that rule 9 added; the others are of no use
/// without a vertex.
fn found(prob: &MicCyl<'_>, at: &[[f64; 4]], starts: u32) -> Result<Option<Found>, FitError> {
    let region = Some(Region { centre: [0.0; 3], inradius: prob.inradius });
    let fit = Radial { shape: Shape::Axis(prob.cloud), goal: Goal::Inner, region, stop: prob.cloud.stop };
    let mut best: Option<Found> = None;
    for (_, x) in at.iter().enumerate().filter(|(i, _)| *i == 0 || *i >= starts as usize) {
        let f = fit.best(x)?;
        if best.as_ref().is_none_or(|b| f.span.lo > b.span.lo) {
            best = Some(f);
        }
    }
    Ok(best)
}

/// Rules 3 to 9.
fn free(
    pts: &PointsView<'_>,
    c: &Centred,
    params: &FitParams,
    (mic, open): (&MicParams, bool),
    near: Option<V3>,
    seed: u64,
) -> Result<MicCylinder, FitError> {
    let mut lp = FitParams::new(Method::LeastSquares);
    lp.thresholds = params.thresholds;
    lp.nlls = params.nlls;
    let any = ls_cyl::fit_any_cylinder(pts, &lp, Some(seed));
    let ls = match near.or(params.near_axis_direction()) {
        // The best of all is taken as it is where it is the one that is meant.
        Some(d) if !any.as_ref().is_ok_and(|ls| ls_cyl::is_near(ls, d)) => {
            ls_cyl::fit_cylinder_near(pts, &lp, d, Some(seed))?
        }
        _ => any?,
    };
    let ls_flagged = ls.local_optimum_only || ls.suspect_axis;
    let FittedFeature::Cylinder { p, d, r } = ls.result.feature else { return Err(num("start_feature")) };
    let tr = TrustRegion::from_feature(&FittedFeature::Cylinder { p, d, r }, mic.tr_fraction)?;
    if mic.boundary_tol < tr.boundary_tol_floor()? {
        return Err(FitError::InvalidParams { field: "boundary_tol" });
    }
    let map = *c.map();
    let scaled = FittedFeature::Cylinder { p: map.forward(p)?, d, r: map.forward_length(r)? };
    let tr_s = TrustRegion::from_feature(&scaled, mic.tr_fraction)?;
    let (frame, cloud) = local(c.xyz(), &tr_s, pts.stop())?;
    let aspect = cloud.h / map.forward_length(r)?;
    if f::total_cmp(aspect, MIN_ASPECT)? == Ordering::Less {
        return Err(FitError::IllConditionedMeasure { measure: "length_over_radius", value: aspect });
    }

    let mut data_scale = 0.0_f64;
    for x in &cloud.l {
        data_scale = f::total_max(data_scale, x.abs())?;
    }
    let half = 0.5 * tr_s.inradius_m();
    let mut prob = MicCyl {
        cloud: &cloud,
        idx: Vec::new(),
        inradius: tr_s.inradius_m(),
        len_scale: tr_s.radius_m(),
        data_scale,
        start: Vec::new(),
    };
    prob.start = vec![0.0, 0.0, 0.0, 0.0, prob.nearest(&[0.0; 4]).map_err(cert_err)?];
    let spec = StartSpec {
        primary: prob.start.clone(),
        half_widths: vec![half, half, half, half, 0.0],
        count: mic.starts,
        seed,
        stream: STREAM,
        tolerances: vec![1.0; NP],
    };
    let mut at = alloc(mic.starts as usize)?;
    for s in mstart::generate_starts(&spec).map_err(|_| FitError::InvalidParams { field: "start_spec" })? {
        at.push(split(&s).map_err(cert_err)?.0);
    }
    let n = cloud.n();
    if n <= WORKING_ALL {
        prob.idx.extend(0..n as u32);
    } else {
        prob.idx.extend((0..n).step_by(n.div_ceil(WORKING_ALL)).map(|i| i as u32));
        for x in &at {
            pts.go_on()?;
            nearest(&cloud.distances(x)?, f64::INFINITY, &[], &mut prob.idx);
        }
    }

    let mut rescues = 0;
    let mut vertex = true;
    loop {
        let s = if vertex {
            solve(&mut prob, &at, mic)?
        } else {
            let f = found(&prob, &at, mic.starts)?.ok_or(num("no_starts"))?;
            Solved { best: Best::Found(Box::new(f), "side_violation"), agreement: false, failed: 0 }
        };
        let (x, mut contacts, on_facet, bound) = match &s.best {
            Best::Certified(b) => {
                let active = b.certificate().active_set();
                let points: Vec<u32> = active.iter().filter(|l| l.side == 0).map(|l| l.point).collect();
                let on_facet = points.len() < active.len();
                (split(b.params()).map_err(cert_err)?.0, points, on_facet, b.certificate().value_bound())
            }
            Best::Found(f, _) => {
                let x = <[f64; 4]>::try_from(f.x.as_slice()).map_err(|_| num("param_count"))?;
                (x, f.inner.clone(), false, 0.0)
            }
        };
        contacts.sort_unstable();

        // Rule 7.
        let mut boundary = f64::INFINITY;
        let ends = [frame.out(x[0], x[1], -cloud.h), frame.out(x[2], x[3], cloud.h)];
        for e in ends {
            boundary = f::total_min(boundary, tr.boundary_distance(map.inverse(e)?)?)?;
        }
        if on_facet || boundary <= mic.boundary_tol {
            return Err(FitError::UnboundedEnvelope { boundary_distance_m: boundary });
        }

        // Rule 8.
        let dist = cloud.distances(&x)?;
        let mut rad = f64::INFINITY;
        for &i in &contacts {
            rad = f::total_min(rad, *dist.get(i as usize).ok_or(num("contact"))?)?;
        }
        let mut residuals = alloc(n)?;
        let mut worst = (0, 0.0);
        for (i, &d) in dist.iter().enumerate() {
            let e = map.inverse_length(d - rad)?;
            if f::total_cmp(-e, worst.1)? == Ordering::Greater {
                worst = (i, -e);
            }
            residuals.push(e);
        }
        if f::total_cmp(worst.1, INSIDE_TOL)? == Ordering::Greater {
            if vertex {
                vertex = false;
                continue;
            }
            return Err(FitError::SideViolation { index: worst.0, violation: worst.1 });
        }

        // Rule 9.
        let mut far = 0.0;
        for &d in &dist {
            far = f::total_max(far, d)?;
        }
        let claim = |tol: f64, cells: u32| global::Claim {
            cloud: &cloud,
            x,
            r: rad,
            contacts: &contacts,
            radius: tr_s.radius_m(),
            inradius: tr_s.inradius_m(),
            tol,
            cells,
        };
        let (mut tol, mut proof) = (CROSS_TOL * rad + bound, None);
        let form = FORM_TOL * (far - rad);
        for (t, cells) in [(tol, global::FIRST_CELLS), (f::total_max(tol, form)?, global::MAX_CELLS)] {
            let p = global::search(&claim(t, cells))?;
            let open = p.outcome == CrossOutcome::Inconclusive;
            (tol, proof) = (t, Some(p));
            if !open {
                break;
            }
        }
        let Some(proof) = proof else { return Err(num("proof")) };
        if let Some(better) = proof.better.filter(|_| rescues < MAX_RESCUES) {
            rescues += 1;
            at.push(better);
            continue;
        }
        let passed = proof.outcome == CrossOutcome::Passed;
        let flagged = !passed || ls_flagged;
        let (mut certificate, gap) = match s.best {
            // Without a proof a better one can have its axis anywhere in the region, whatever the certificate says of
            // the nearest ones.
            Best::Certified(b) => (Some(b.into_certificate()), if passed { tol } else { tr_s.radius_m() }),
            Best::Found(_, cause) if !passed && !open => {
                return Err(FitError::SeqFailed { cause, starts: at.len() as u32 })
            }
            Best::Found(..) => (None, if passed { tol } else { tr_s.radius_m() }),
        };
        if let Some(c) = certificate.as_mut().filter(|c| flagged && !c.flags().local_optimum_only) {
            c.set_local_optimum_only().map_err(|_| num("cert_flag"))?;
        }
        let axis = [ends[1][0] - ends[0][0], ends[1][1] - ends[0][1], ends[1][2] - ends[0][2]];
        let foot = foot_of_perpendicular([0.0; 3], ends[0], axis)?;
        return Ok(MicCylinder {
            algorithm: algorithm(),
            feature: map.inverse_feature(&FittedFeature::Cylinder { p: foot, d: axis, r: rad })?.canonical()?,
            residuals,
            contacts,
            max_violation: worst.1,
            gap: map.inverse_length(gap)? + worst.1,
            certificate,
            optimality: if passed { Optimality::Global } else { Optimality::StrictLocal },
            agreement: s.agreement,
            local_optimum_only: flagged,
            cross_check: CrossCheck { outcome: proof.outcome, cells: proof.cells, work: proof.work },
            rescue_starts: rescues,
            trust_region: tr,
            boundary_distance_m: boundary,
            starts: at.len() as u32,
            failed_starts: s.failed,
        });
    }
}

/// The contract summary, refusing a flagged fit (rule 10).
pub fn to_fit_result(m: MicCylinder) -> Result<FitResult, FitError> {
    if m.local_optimum_only {
        return Err(FitError::FlaggedFit { local_optimum_only: true, suspect_axis: false, rms_ratio: 0.0 });
    }
    assemble(m)
}

/// The contract summary of `m` with its flag.
///
/// # Errors
///
/// The contract's assembly errors.
pub fn with_flag(m: MicCylinder) -> Result<(FitResult, bool), FitError> {
    let flag = m.local_optimum_only;
    assemble(m).map(|r| (r, flag))
}

fn assemble(m: MicCylinder) -> Result<FitResult, FitError> {
    let diagnostics = FitDiagnostics {
        grad_norm: 0.0,
        rank: NP,
        cond: m.certificate.as_ref().map_or(0.0, Certificate::cond),
        iterations: 0,
        stop: StopReason::Exchange,
    };
    let support = m.contacts.iter().map(|&i| i as usize).collect();
    let cert = contract::Certificate { support, gap: m.gap };
    FitResult::assemble(&m.feature, m.residuals, diagnostics, Some(cert), m.algorithm)
}

impl Fit for MicCylinderFit {
    fn algorithm_id(&self) -> AlgorithmId {
        algorithm()
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, seed: Option<u64>) -> Result<FitResult, FitError> {
        let one = |near| fit(pts, params, (&self.mic, false), near, seed);
        match ls_cyl::of_one_axis(pts, params, axis, one)? {
            (_, Some(doubt)) => Err(doubt),
            (m, None) => to_fit_result(m),
        }
    }

    /// An answer without a proof is given with its flag.
    fn fit_flagged(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        seed: Option<u64>,
    ) -> Result<(FitResult, bool), FitError> {
        with_flag(fit_mic_cylinder_flagged(pts, params, &self.mic, seed)?)
    }
}

const _: () = assert!(mic_tr::FACETS_2D == 32);
