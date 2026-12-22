//! `fit.torus.ls@1.0.0`: the least-squares torus (spec node `KRN.LSQ.AXIS.TORUS`): fillets around a shaft,
//! grooves of O-rings, toroidal seats.
//!
//! # Steps
//!
//! 1. **Checks.** The method is `ls`, the weights are uniform and there is no contract constraint; a given
//!    major or minor radius is one of the [`TorusOptions`]. At least 7 points of rank 3. The fit runs on the
//!    centred, scaled data.
//! 2. **Starts.** [`init::torus_start`] of at most [`START_POINTS`] points with the caller's seed, run by `fid_solv::mstart`. Its six
//!    parameters get a seventh, the shift along the axis, which starts at 0. A given radius is left out.
//! 3. **Model.** For parameters `(a, b, u, v, w, R, r)` about a frame `(P0, A, E1, E2)`: the axis
//!    `d = (A + a E1 + b E2) / n`, the centre `P = P0 + u E1 + v E2 + w A`; for a point `t = (q - P) . d`,
//!    `rho` its distance from the axis and `s = rho - R`. The residual is `hypot(s, t) - r`, the distance
//!    from the circle of tube centres less the minor radius: positive outside the tube.
//! 4. **Solve.** `fid_solv::nlls` under `params.nlls`, again about the axis found until a round takes no step,
//!    at most [`REPARAM_ROUNDS`] rounds. The outcomes of the starts are compared in the frame of the start
//!    with the tolerances of `KRN.LSQ.INIT`. `local_optimum_only` when a start ends elsewhere with a root
//!    mean square of at most [`RIVAL`] times the least one. Starts that are tilted by up to 15 degrees often
//!    end in a dent many times worse when the tube is seen from one side only: that is no other answer.
//! 5. **Refusals.** The points must cover at least `thresholds.min_coverage` of the tube's section, seen
//!    from the circle of tube centres (`insufficient_coverage`): of a flatter arc the minor radius is noise.
//!    The minor radius must be less than the major one (`ill_conditioned`, measure `r_over_R`). A
//!    condition estimate above `thresholds.cond_max` is `ill_conditioned`. Where no start ends, the coverage
//!    about the start itself says whether that is why.
//! 6. **Plausible.** A torus that explains the points no better than a plane is refused
//!    ([`FitError::ImplausibleFit`]).
//! 7. **Weak axis.** [`TorusFit::uncertainty`] has the noise of the points propagated through the linearised
//!    fit. Above [`TorusOptions::max_axis_u_rad`] for the axis the fit is marked `weak_axis`. The [`Fit`]
//!    trait refuses it, and a fit that is marked `local_optimum_only`.
//!
//! D0 for a seed.

use core::cmp::Ordering;

use fid_kci::AlgorithmId;
use fid_num::la::{lstsq, Mat};
use fid_num::{f, red, NumError};
use fid_solv::mstart::{self, MultiStartError, StartError, StartOrigin, StartSpec, StartSummary};
use fid_solv::nlls::{self, NllsConfig, NllsProblem, NllsResult};
use fid_types::Determinism;

use crate::contract::{
    algorithm_id, check_points, command_row, data_shape, normalize_direction, Centred, CommandRow, Field, Fit,
    FitDiagnostics, FitError, FitParams, FitResult, FittedFeature, Method, PointsView, Primitive, ValueType, Weights,
    DEFAULT_RANK_TOL, V3,
};
use crate::init::{self, AxialStart, AxisFrame};
use crate::ls_cyl::CERT_MARGIN;
use crate::mz_cyl::coverage;

/// Version of `fit.torus.ls`.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// The seed when the caller gives none.
pub const DEFAULT_SEED: u64 = 0;
/// Points from which the start is made, an even stride: it costs some 10^5 distances for each of them.
pub const START_POINTS: usize = 256;
/// Most solve rounds per start.
pub const REPARAM_ROUNDS: usize = 8;
/// A start whose root mean square is within this factor of the least one is another answer when it ends
/// elsewhere \[unverified\].
pub const RIVAL: f64 = 2.0;
/// Largest standard uncertainty of the axis through the [`Fit`] trait, radians, as for the cone
/// \[unverified\].
pub const DEFAULT_MAX_AXIS_U_RAD: f64 = 1e-3;

const OP: &str = "fit.ls_torus";
/// Most parameters: `a, b, u, v, w, R, r`.
const NP: usize = 7;
const NAMES: [&str; NP] = ["a", "b", "u", "v", "w", "major_r", "minor_r"];

/// The least-squares torus with the default options.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TorusLs;

/// The torus' own options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TorusOptions {
    /// The major radius when it is not to be fitted, metres.
    pub major_r: Option<f64>,
    /// The minor radius when it is not to be fitted, metres.
    pub minor_r: Option<f64>,
    /// Largest standard uncertainty of the axis direction of a fit that is not marked `weak_axis`, radians.
    pub max_axis_u_rad: f64,
}

impl Default for TorusOptions {
    fn default() -> Self {
        TorusOptions { major_r: None, minor_r: None, max_axis_u_rad: DEFAULT_MAX_AXIS_U_RAD }
    }
}

impl TorusOptions {
    /// `InvalidParams` `torus.major_r` or `torus.minor_r` unless finite and positive, `torus.radii` when both
    /// are given and the minor one is not the smaller, `torus.max_axis_u_rad` unless positive.
    pub fn validate(&self) -> Result<(), FitError> {
        let bad = |field| Err(FitError::InvalidParams { field });
        let ok = |r: Option<f64>| r.is_none_or(|r| r.is_finite() && r > 0.0);
        if !ok(self.major_r) {
            return bad("torus.major_r");
        }
        if !ok(self.minor_r) {
            return bad("torus.minor_r");
        }
        if matches!((self.major_r, self.minor_r), (Some(a), Some(b)) if a <= b) {
            return bad("torus.radii");
        }
        if self.max_axis_u_rad.is_nan() || self.max_axis_u_rad <= 0.0 {
            return bad("torus.max_axis_u_rad");
        }
        Ok(())
    }
}

/// Standard uncertainties `sigma sqrt(diag((J^T J)^-1))` about the final torus, `sigma^2` the residual
/// variance: the noise of the points through the linearised fit, not the uncertainty of the measurement.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TorusUncertainty {
    /// Residual standard deviation, metres.
    pub sigma_m: f64,
    /// The direction of the axis, radians.
    pub axis_rad: f64,
    /// The centre across the axis (the root of the sum of squares) and along it, metres.
    pub centre_m: [f64; 2],
    /// The radii, metres; `None` for a given one.
    pub major_m: Option<f64>,
    pub minor_m: Option<f64>,
}

/// A fitted torus with its record.
#[derive(Debug, Clone, PartialEq)]
pub struct TorusFit {
    pub result: FitResult,
    /// The centre (metres), the unit axis and the radii (metres).
    pub centre: V3,
    pub axis: V3,
    pub major_r: f64,
    pub minor_r: f64,
    pub options: TorusOptions,
    /// Angle of the tube's section that the points cover, and of the sweep about the axis, radians.
    pub tube_coverage: f64,
    pub sweep_coverage: f64,
    /// The frame that starts and outcomes refer to (metres), and the names of their parameters.
    pub frame: AxisFrame,
    pub param_names: Vec<&'static str>,
    pub starts: Vec<Vec<f64>>,
    /// One for each start, in order: the objective and the parameters, or its error.
    pub per_start: Vec<StartSummary<FitError>>,
    pub best_index: u32,
    /// A start ended elsewhere, beyond the tolerances, and nearly as well (step 4).
    pub local_optimum_only: bool,
    pub origin: StartOrigin,
    /// Root mean square distance of the points from their least-squares plane, metres.
    pub plane_rms: f64,
    pub uncertainty: TorusUncertainty,
    /// `uncertainty.axis_rad` is above the limit of the options.
    pub weak_axis: bool,
}

fn dom(detail: &'static str) -> NumError {
    NumError::Domain { op: OP, detail }
}

fn id() -> AlgorithmId {
    // Least squares is defined for every primitive, so this cannot fail.
    algorithm_id(Primitive::Torus, Method::LeastSquares, VERSION).unwrap_or_else(|_| AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Torus.slug().to_string(),
        method: Method::LeastSquares.slug().to_string(),
        version: VERSION,
    })
}

/// The command data row of `fit.ls_torus@1` (W2, dry run R1, D0 per seed).
pub fn torus_command_row() -> Result<CommandRow, FitError> {
    const L: Option<(&str, &str)> = Some(("length", "m"));
    const A: Option<(&str, &str)> = Some(("angle", "rad"));
    const C: Option<(&str, &str)> = Some(("count", "1"));
    let fld = |name, ty, quantity| Field { name, ty, quantity, required: false };
    let mut row = command_row(Primitive::Torus, Method::LeastSquares, VERSION, Determinism::D0)?;
    row.params.extend([
        fld("torus.major_r", ValueType::Number, L),
        fld("torus.minor_r", ValueType::Number, L),
        fld("torus.max_axis_u_rad", ValueType::Number, A),
    ]);
    row.result.extend([
        fld("torus.tube_coverage", ValueType::Number, A),
        fld("torus.sweep_coverage", ValueType::Number, A),
        fld("torus.u_axis", ValueType::Number, A),
        fld("torus.u_centre", ValueType::NumberArray, L),
        fld("torus.u_major_r", ValueType::Number, L),
        fld("torus.u_minor_r", ValueType::Number, L),
        fld("torus.weak_axis", ValueType::Boolean, None),
        fld("multistart.best_index", ValueType::Integer, C),
        fld("multistart.start_count", ValueType::Integer, C),
        fld("multistart.local_optimum_only", ValueType::Boolean, None),
        fld("check.plane_rms", ValueType::Number, L),
    ]);
    Ok(row)
}

/// Which parameters are free: given radii, in scaled units.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    major: Option<f64>,
    minor: Option<f64>,
}

impl Layout {
    fn n(&self) -> usize {
        5 + usize::from(self.major.is_none()) + usize::from(self.minor.is_none())
    }

    fn free<T: Copy>(&self, p: [T; NP]) -> Vec<T> {
        let keep = |k: usize| k < 5 || k == 5 && self.major.is_none() || k == 6 && self.minor.is_none();
        p.iter().enumerate().filter(|(k, _)| keep(*k)).map(|(_, x)| *x).collect()
    }

    fn full(&self, x: &[f64]) -> Result<[f64; NP], NumError> {
        let mut it = x.iter().copied();
        let mut out = [0.0; NP];
        for (k, o) in out.iter_mut().enumerate() {
            let given = match k {
                5 => self.major,
                6 => self.minor,
                _ => None,
            };
            *o = match given {
                Some(r) => r,
                None => it.next().ok_or(dom("param_count"))?,
            };
        }
        if it.next().is_some() {
            return Err(dom("param_count"));
        }
        Ok(out)
    }
}

/// A frame in scaled units.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Frame {
    p0: V3,
    a: V3,
    e1: V3,
    e2: V3,
}

impl Frame {
    /// Centre, unit axis and the length of the axis before.
    fn axis(&self, p: &[f64; NP]) -> Result<(V3, V3, f64), NumError> {
        let mut d = [0.0; 3];
        let mut c = [0.0; 3];
        for k in 0..3 {
            d[k] = (self.a[k] + p[0] * self.e1[k]) + p[1] * self.e2[k];
            c[k] = ((self.p0[k] + p[2] * self.e1[k]) + p[3] * self.e2[k]) + p[4] * self.a[k];
        }
        let n = red::norm2(&d)?;
        if n.is_nan() || n <= 0.0 {
            return Err(dom("zero_direction"));
        }
        Ok((c, d.map(|x| x / n), n))
    }
}

struct Problem<'a> {
    q: &'a [f64],
    fr: Frame,
    layout: Layout,
}

/// The place of a point about the axis `(c, d)`: along it, away from it, and the part across.
fn place(q: &[f64], c: V3, d: V3) -> Result<(f64, f64, V3), NumError> {
    let &[x, y, z] = q else { return Err(dom("point_len")) };
    let w = [x - c[0], y - c[1], z - c[2]];
    let t = red::dot(&w, &d)?;
    let across = [w[0] - t * d[0], w[1] - t * d[1], w[2] - t * d[2]];
    Ok((t, red::norm2(&across)?, across))
}

impl NllsProblem for Problem<'_> {
    fn n_params(&self) -> usize {
        self.layout.n()
    }

    fn n_resid(&self) -> usize {
        self.q.len() / 3
    }

    fn eval(&self, x: &[f64], r: &mut [f64], j: &mut [f64]) -> Result<(), NumError> {
        let p = self.layout.full(x)?;
        let (c, d, n) = self.fr.axis(&p)?;
        let (major, minor) = (p[5], p[6]);
        let shift = [self.fr.e1, self.fr.e2, self.fr.a];
        let mut along = [0.0; 3];
        for (a, e) in along.iter_mut().zip(&shift) {
            *a = red::dot(e, &d)?;
        }
        let np = self.layout.n();
        for ((q, r), row) in self.q.chunks_exact(3).zip(r).zip(j.chunks_exact_mut(np)) {
            let (t, rho, across) = place(q, c, d)?;
            let s = rho - major;
            let g = f::hypot(s, t)?;
            *r = g - minor;
            // On the circle of tube centres, and on the axis, the distance has no gradient.
            let (cs, sn) = if g > 0.0 { (s / g, t / g) } else { (0.0, 0.0) };
            let mut out = [0.0; NP];
            for (k, e) in shift.iter().enumerate() {
                let g = if rho > 0.0 { red::dot(&across, e)? / rho } else { 0.0 };
                if let Some(o) = out.get_mut(2 + k) {
                    *o = -(cs * g) - sn * along[k];
                }
                if k < 2 {
                    out[k] = g * (sn * rho - cs * t) / n;
                }
            }
            (out[5], out[6]) = (-cs, -1.0);
            for (a, b) in row.iter_mut().zip(self.layout.free(out)) {
                *a = b;
            }
        }
        Ok(())
    }
}

/// What a start ended with, in scaled units.
#[derive(Debug, Clone, PartialEq)]
struct Outcome {
    c: V3,
    d: V3,
    major: f64,
    minor: f64,
    last: NllsResult,
    iterations: usize,
}

/// Step 4 for one start.
fn rounds(q: &[f64], fr: Frame, layout: Layout, x: Vec<f64>, cfg: &NllsConfig) -> Result<Outcome, FitError> {
    let (mut fr, mut x) = (fr, x);
    let mut iterations = 0usize;
    let mut done: Option<Outcome> = None;
    for _ in 0..REPARAM_ROUNDS {
        let res = match nlls::solve(&Problem { q, fr, layout }, &x, cfg) {
            Ok(r) => r,
            Err(e) => {
                let numeric = matches!(e, nlls::SolverError::Numeric { .. } | nlls::SolverError::NonFinite { .. });
                let weak =
                    matches!(e, nlls::SolverError::IllConditioned { .. } | nlls::SolverError::RankDeficient { .. });
                // An earlier round stands, unless this one shows that its torus is not determined.
                if done.is_some() && !numeric && !weak {
                    break;
                }
                return Err(FitError::from_solver(e, cfg));
            }
        };
        iterations = iterations.saturating_add(res.iterations);
        let p = layout.full(&res.p)?;
        let (c, d, _) = fr.axis(&p)?;
        let stop = res.iterations == 0;
        done = Some(Outcome { c, d, major: p[5], minor: p[6], last: res, iterations });
        if stop {
            break;
        }
        let (e1, e2) = init::basis(d)?;
        fr = Frame { p0: c, a: d, e1, e2 };
        x = layout.free([0.0, 0.0, 0.0, 0.0, 0.0, p[5], p[6]]);
    }
    let mut out = done.ok_or(FitError::Num(dom("rounds")))?;
    out.iterations = iterations;
    // A tube of negative radius, or about a circle of negative radius, is not the one that was asked for.
    if !(out.major > 0.0 && out.minor > 0.0) {
        return Err(FitError::Num(dom("negative_radius")));
    }
    Ok(out)
}

/// The outcome as parameters in the frame of the start, metres.
fn comparable(o: &Outcome, fr: &Frame, layout: Layout, c: &Centred) -> Result<Vec<f64>, FitError> {
    let along = red::dot(&o.d, &fr.a)?;
    if along.is_nan() || along == 0.0 {
        return Err(FitError::Num(dom("axis_perpendicular_to_start")));
    }
    let w = [o.c[0] - fr.p0[0], o.c[1] - fr.p0[1], o.c[2] - fr.p0[2]];
    let m = c.map();
    let len = |x: f64| m.inverse_length(x);
    Ok(layout.free([
        red::dot(&o.d, &fr.e1)? / along,
        red::dot(&o.d, &fr.e2)? / along,
        len(red::dot(&w, &fr.e1)?)?,
        len(red::dot(&w, &fr.e2)?)?,
        len(red::dot(&w, &fr.a)?)?,
        len(o.major)?,
        len(o.minor)?,
    ]))
}

/// The coverage of the tube's section and of the sweep about the axis; the first must reach `need`.
fn covered(q: &[f64], c: V3, d: V3, major: f64, need: f64) -> Result<(f64, f64), FitError> {
    let (e1, e2) = init::basis(d)?;
    let n = q.len() / 3;
    let (mut tube, mut sweep) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for p in q.chunks_exact(3) {
        let (t, rho, across) = place(p, c, d)?;
        tube.push(f::atan2(t, rho - major)?);
        sweep.push(f::atan2(red::dot(&across, &e2)?, red::dot(&across, &e1)?)?);
    }
    Ok((coverage(tube, need)?, coverage(sweep, 0.0)?))
}

fn check(pts: &PointsView<'_>, params: &FitParams, options: &TorusOptions) -> Result<(), FitError> {
    params.validate(pts)?;
    let bad = |field| Err(FitError::InvalidParams { field });
    if params.method != Method::LeastSquares {
        return bad("method");
    }
    if params.weights != Weights::Uniform {
        return bad("weights");
    }
    if !params.constraints.is_empty() {
        return bad("constraints");
    }
    options.validate()
}

/// Fits the torus. Read [`TorusFit::local_optimum_only`] and [`TorusFit::weak_axis`]: the fit comes back with
/// them.
///
/// # Errors
///
/// The contract's checks, those of [`init::torus_start`], [`FitError::MultiStartFailed`],
/// [`FitError::InsufficientCoverage`], [`FitError::IllConditionedMeasure`] (`r_over_R`),
/// [`FitError::IllConditioned`] and [`FitError::ImplausibleFit`].
pub fn fit_torus(
    pts: &PointsView<'_>,
    params: &FitParams,
    options: &TorusOptions,
    seed: Option<u64>,
) -> Result<TorusFit, FitError> {
    check(pts, params, options)?;
    let (c, _) = check_points(Primitive::Torus, pts, &params.thresholds)?;
    let (q, map, need) = (c.xyz(), *c.map(), params.thresholds.min_coverage);
    let st = start(pts, seed.unwrap_or(DEFAULT_SEED))?;
    let given = |r: Option<f64>| r.map(|r| map.forward_length(r)).transpose();
    let layout = Layout { major: given(options.major_r)?, minor: given(options.minor_r)? };
    let fr = Frame { p0: map.forward(st.frame.point)?, a: st.frame.axis, e1: st.frame.e1, e2: st.frame.e2 };
    let spec = spec_for(&st, layout)?;
    let solve = |s: &[f64]| -> mstart::SolveResult<Outcome, FitError> {
        pts.go_on()?;
        // The spec leaves out what is given, so `full` puts it back in scaled units.
        let mut p = layout.full(s)?;
        for (k, x) in p.iter_mut().enumerate().skip(2) {
            if k < 5 || k == 5 && layout.major.is_none() || k == 6 && layout.minor.is_none() {
                *x = map.forward_length(*x)?;
            }
        }
        let o = rounds(q, fr, layout, layout.free(p), &params.nlls)?;
        let at = comparable(&o, &fr, layout, &c)?;
        let cost = o.last.cost;
        Ok((o, cost, at))
    };
    let out = mstart::run(&spec, solve);
    pts.go_on()?;
    let out = match out {
        Ok(o) => o,
        Err(e) => {
            // Points that say little of the tube are the usual reason, and the start shows it.
            let &[_, _, _, _, major, _] = st.spec.primary.as_slice() else { return Err(FitError::Num(dom("start"))) };
            covered(q, fr.p0, fr.a, map.forward_length(options.major_r.unwrap_or(major))?, need)?;
            return Err(failed(e));
        }
    };
    let best = &out.best;
    let (tube_coverage, sweep_coverage) = covered(q, best.c, best.d, best.major, need)?;
    if best.minor >= best.major {
        return Err(FitError::IllConditionedMeasure { measure: "r_over_R", value: best.minor / best.major });
    }
    let cond = best.last.cond;
    if !cond.is_finite() || f::total_cmp(cond, params.thresholds.cond_max)? == Ordering::Greater {
        return Err(FitError::IllConditioned { cond: if cond.is_finite() { Some(cond) } else { None } });
    }
    let (centre, axis) = (map.inverse(best.c)?, normalize_direction(best.d)?);
    let major_r = options.major_r.map_or_else(|| map.inverse_length(best.major), Ok)?;
    let minor_r = options.minor_r.map_or_else(|| map.inverse_length(best.minor), Ok)?;
    let feature = FittedFeature::Torus { c: centre, n: axis, major_r, minor_r };
    let residuals = best.last.residuals.iter().map(|r| map.inverse_length(*r)).collect::<Result<Vec<_>, _>>()?;
    let mut diagnostics = FitDiagnostics::from_nlls(&best.last);
    diagnostics.iterations = best.iterations;
    let result = FitResult::assemble(&feature, residuals, diagnostics, None, id())?;

    let normal = data_shape(&c)?.axes[2];
    let flat = q.chunks_exact(3).map(|p| red::dot(p, &normal)).collect::<Result<Vec<_>, _>>()?;
    let plane_rms = map.inverse_length(red::norm2(&flat)? / f::sqrt(c.len() as f64)?)?;
    if f::total_cmp(result.stats.rms, (1.0 + CERT_MARGIN) * plane_rms)? != Ordering::Less {
        return Err(FitError::ImplausibleFit { rms: result.stats.rms, bound: plane_rms });
    }
    let uncertainty = uncertainty(&c, layout, best)?;
    let local_optimum_only = out.local_optimum_only && rival(&out.per_start, out.best_index, &spec.tolerances)?;
    let weak_axis = f::total_cmp(uncertainty.axis_rad, options.max_axis_u_rad)? == Ordering::Greater;
    Ok(TorusFit {
        result,
        centre,
        axis,
        major_r,
        minor_r,
        options: *options,
        tube_coverage,
        sweep_coverage,
        frame: st.frame,
        param_names: layout.free(NAMES),
        starts: out.starts,
        per_start: out.per_start,
        best_index: out.best_index,
        local_optimum_only,
        origin: out.origin,
        plane_rms,
        uncertainty,
        weak_axis,
    })
}

/// Whether a start ended elsewhere than the best one and nearly as well.
fn rival(all: &[StartSummary<FitError>], best: u32, tolerances: &[f64]) -> Result<bool, FitError> {
    let Some(StartSummary::Converged { objective: least, params: at }) = all.get(best as usize) else {
        return Err(FitError::Num(dom("best_start")));
    };
    Ok(all.iter().any(|s| match s {
        // The objective is a sum of squares.
        StartSummary::Converged { objective, params } if *objective <= RIVAL * RIVAL * least => {
            params.iter().zip(at).zip(tolerances).any(|((a, b), tol)| (a - b).abs() > *tol)
        }
        _ => false,
    }))
}

/// Step 2: the start of at most [`START_POINTS`] points, or of all of them where those will not do.
fn start(pts: &PointsView<'_>, seed: u64) -> Result<AxialStart, FitError> {
    let n = pts.xyz().len() / 3;
    if n > START_POINTS {
        let all = pts.xyz();
        let ids = init::some_of(n, START_POINTS)?;
        let some: Vec<f64> = ids.iter().flat_map(|i| all[3 * i..3 * i + 3].iter().copied()).collect();
        if let Ok(s) = init::torus_start(&PointsView::new(&some, None)?, seed) {
            return Ok(s);
        }
    }
    init::torus_start(pts, seed)
}

/// The starts of `KRN.LSQ.INIT` with the shift along the axis, and without what is given.
fn spec_for(st: &AxialStart, layout: Layout) -> Result<StartSpec, FitError> {
    let pick = |v: &[f64], w: f64| match *v {
        [a, b, u, v, major, minor] => Ok(layout.free([a, b, u, v, w, major, minor])),
        _ => Err(FitError::Num(dom("start"))),
    };
    let s = &st.spec;
    let length = *s.tolerances.get(2).ok_or(FitError::Num(dom("start")))?;
    Ok(StartSpec {
        primary: pick(&s.primary, 0.0)?,
        half_widths: pick(&s.half_widths, 0.0)?,
        count: s.count,
        seed: s.seed,
        stream: s.stream,
        tolerances: pick(&s.tolerances, length)?,
    })
}

fn failed(e: MultiStartError<FitError>) -> FitError {
    match e {
        MultiStartError::InvalidSpec(_) => FitError::InvalidParams { field: "start_spec" },
        MultiStartError::AllFailed(all) => {
            let first = match all.first() {
                Some(StartError::Solver(e)) => e.code(),
                Some(StartError::Numeric(_)) => "numeric",
                Some(StartError::ParamLength { .. }) => "param_length",
                None => "none",
            };
            // Never more than `mstart::MAX_STARTS`.
            FitError::MultiStartFailed { starts: u32::try_from(all.len()).unwrap_or(u32::MAX), first }
        }
    }
}

/// Step 7: the inverse of `J^T J` at the torus in its own frame.
fn uncertainty(c: &Centred, layout: Layout, o: &Outcome) -> Result<TorusUncertainty, FitError> {
    let (e1, e2) = init::basis(o.d)?;
    let fr = Frame { p0: o.c, a: o.d, e1, e2 };
    let prob = Problem { q: c.xyz(), fr, layout };
    let (m, n) = (prob.n_resid(), prob.n_params());
    if m <= n {
        return Err(FitError::TooFewPoints { n: m, need: n + 1 });
    }
    let x = layout.free([0.0, 0.0, 0.0, 0.0, 0.0, o.major, o.minor]);
    let (mut r, mut j) = (vec![0.0; m], vec![0.0; m * n]);
    prob.eval(&x, &mut r, &mut j)?;
    let sigma = f::sqrt(red::sum_sq(&r)? / (m - n) as f64)?;
    let cols: Vec<Vec<f64>> = (0..n).map(|k| j.iter().skip(k).step_by(n).copied().collect()).collect();
    let mut rows = Vec::with_capacity(n);
    for a in &cols {
        rows.push(cols.iter().map(|b| red::dot(a, b)).collect::<Result<Vec<_>, _>>()?);
    }
    let gram = Mat::from_rows(&rows)?;
    let mut u = Vec::with_capacity(n);
    for k in 0..n {
        let mut e = vec![0.0; n];
        if let Some(x) = e.get_mut(k) {
            *x = 1.0;
        }
        let s = lstsq(&gram, &e, DEFAULT_RANK_TOL)?;
        match s.x.get(k) {
            Some(x) if s.diag.rank == n && *x >= 0.0 => u.push(sigma * f::sqrt(*x)?),
            _ => return Err(FitError::IllConditioned { cond: None }),
        }
    }
    let u = Layout { major: layout.major.map(|_| 0.0), minor: layout.minor.map(|_| 0.0) }.full(&u)?;
    let len = |x: f64| c.map().inverse_length(x);
    Ok(TorusUncertainty {
        sigma_m: len(sigma)?,
        axis_rad: f::hypot(u[0], u[1])?,
        centre_m: [len(f::hypot(u[2], u[3])?)?, len(u[4])?],
        major_m: if layout.major.is_none() { Some(len(u[5])?) } else { None },
        minor_m: if layout.minor.is_none() { Some(len(u[6])?) } else { None },
    })
}

impl Fit for TorusLs {
    fn algorithm_id(&self) -> AlgorithmId {
        id()
    }

    /// With [`TorusOptions::default`]. [`FitError::FlaggedFit`] for a fit that is marked
    /// `local_optimum_only`, and [`FitError::IllConditionedMeasure`] (`u_axis_rad`) for one with a weak axis.
    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, seed: Option<u64>) -> Result<FitResult, FitError> {
        to_fit_result(fit_torus(pts, params, &TorusOptions::default(), seed)?)
    }

    /// The same with its mark `local_optimum_only` instead of a refusal.
    fn fit_flagged(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        seed: Option<u64>,
    ) -> Result<(FitResult, bool), FitError> {
        with_flag(fit_torus(pts, params, &TorusOptions::default(), seed)?)
    }
}

/// The contract's result of a fit without marks.
///
/// # Errors
///
/// As [`TorusLs`]' `fit`.
pub fn to_fit_result(m: TorusFit) -> Result<FitResult, FitError> {
    let rms_ratio = m.result.stats.rms / m.plane_rms;
    match with_flag(m)? {
        (r, false) => Ok(r),
        _ => Err(FitError::FlaggedFit { local_optimum_only: true, suspect_axis: false, rms_ratio }),
    }
}

/// The contract's result, and whether the fit is marked `local_optimum_only`.
///
/// # Errors
///
/// [`FitError::IllConditionedMeasure`] (`u_axis_rad`) for a weak axis.
pub fn with_flag(m: TorusFit) -> Result<(FitResult, bool), FitError> {
    if m.weak_axis {
        return Err(FitError::IllConditionedMeasure { measure: "u_axis_rad", value: m.uncertainty.axis_rad });
    }
    Ok((m.result, m.local_optimum_only))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_jacobian_is_the_derivative() {
        let q: Vec<f64> = (0..60)
            .flat_map(|i| {
                let (a, b) = (0.7 * f64::from(i), 1.9 * f64::from(i));
                let rho = 0.8 + 0.3 * b.cos();
                [rho * a.cos() + 0.05, rho * a.sin(), 0.28 * b.sin() - 0.03]
            })
            .collect();
        let (e1, e2) = init::basis([0.0, 0.6, 0.8]).unwrap();
        let fr = Frame { p0: [0.01, 0.02, 0.03], a: [0.0, 0.6, 0.8], e1, e2 };
        for layout in [Layout { major: None, minor: None }, Layout { major: Some(0.8), minor: Some(0.25) }] {
            let p = Problem { q: &q, fr, layout };
            let n = p.n_params();
            let x = layout.free([0.05, -0.03, 0.02, 0.04, -0.06, 0.75, 0.28]);
            let eval = |x: &[f64]| {
                let (mut r, mut j) = (vec![0.0; 60], vec![0.0; 60 * n]);
                p.eval(x, &mut r, &mut j).unwrap();
                (r, j)
            };
            let j = eval(&x).1;
            for k in 0..n {
                let (mut up, mut down) = (x.clone(), x.clone());
                up[k] += 1e-6;
                down[k] -= 1e-6;
                let (up, down) = (eval(&up).0, eval(&down).0);
                for i in 0..60 {
                    let want = (up[i] - down[i]) / 2e-6;
                    assert!((j[i * n + k] - want).abs() < 1e-8, "{i} {k}: {} {want}", j[i * n + k]);
                }
            }
        }
    }
}
