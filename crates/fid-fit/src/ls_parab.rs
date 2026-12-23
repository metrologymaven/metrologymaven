//! `fit.paraboloid.ls@1.0.0`: the least-squares paraboloid of revolution (spec node `KRN.LSQ.CURVE.PARAB`):
//! antenna reflectors and mirrors.
//!
//! # Steps
//!
//! 1. **Checks.** The method is `ls`, the weights are uniform and there is no contract constraint; a given
//!    focal length or axis is one of the [`ParabOptions`]. At least 7 points of rank 3. The fit runs on the
//!    centred, scaled data.
//! 2. **Starts.** For each of [`DIRECTIONS`] directions over half the sphere a linear fit of
//!    `z = c0 + c1 x + c2 y + c3 (x^2 + y^2)` to at most [`SCAN_POINTS`] points. The sum of squares over the
//!    directions has several hollows, above all for a patch beside the vertex: the direction goes down in the best
//!    [`BASINS`] of them, each is solved, and the best end is the start (a given axis is the only direction).
//!    `fid_solv::mstart` runs it with seeded tilts and shifts of it. Of more than [`START_POINTS`] points at
//!    most that many take part, one of each of so many runs, and all are fitted once from the best outcome.
//! 3. **Model.** The axis `d = (A + a E1 + b E2) / n` and the vertex `V = P0 + u E1 + v E2 + w A` about a frame,
//!    and `k = 1 / (4 f)`: the surface is `z = k rho^2`, with `z = (q - V) . d` and `rho` the distance from the
//!    axis. `k` is 0 for a plane and passes through it without a jump, the focal length does not. The tilts `a` and
//!    `b` turn the dish about its centre of curvature, so that they are not nearly a shift of a shallow one.
//! 4. **Distance.** The nearest point of the surface is that of the meridian through the point, at the one
//!    root `t >= 0` of `2 k^2 t^3 + (1 - 2 k z) t - rho`, which is convex there: Newton steps from above, at
//!    most [`FOOT_STEPS`]. The residual is the distance from it, positive on the convex side.
//! 5. **Solve.** `fid_solv::nlls` under `params.nlls`, again about the axis found until a round takes no step,
//!    at most [`REPARAM_ROUNDS`] rounds. `local_optimum_only` when a start ends elsewhere, beyond the
//!    tolerances of `KRN.LSQ.INIT`, or a hollow does, with a root mean square of at most [`RIVAL`] times the least one.
//! 6. **Noise.** [`ParabFit::uncertainty`] has the noise of the points propagated through the linearised fit.
//!    A relative standard uncertainty of the focal length above [`ParabOptions::focal_cond_limit`] is refused
//!    (`ill_conditioned`, measure `focal_length`): the points could as well lie on a plane, or on a dish that
//!    is twice as deep. Above [`ParabOptions::max_axis_u_rad`] for the axis the fit is marked `weak_axis`; the
//!    [`Fit`] trait refuses it, and a fit that is marked `local_optimum_only`.
//!    Where no start ends, the same of the bowl over the plane of the points says whether that is why.
//! 7. **Plausible.** A paraboloid that explains the points no better than a plane is refused
//!    ([`FitError::ImplausibleFit`]).
//!
//! D0 for a seed.

use core::cmp::Ordering;

use fid_kci::AlgorithmId;
use fid_num::la::{lstsq, qr, solve_upper, Mat};
use fid_num::{f, red, NumError};
use fid_solv::mstart::{self, MultiStartError, StartError, StartOrigin, StartSpec, StartSummary};
use fid_solv::nlls::{self, NllsConfig, NllsProblem, NllsResult};
use fid_types::Determinism;

use crate::contract::{
    algorithm_id, check_points, command_row, data_shape, unit_direction, Centred, CommandRow, Field, Fit,
    FitDiagnostics, FitError, FitParams, FitResult, FittedFeature, Method, PointsView, Primitive, ValueType, Weights,
    DEFAULT_RANK_TOL, V3,
};
use crate::init::{self, AxisFrame};
use crate::ls_cyl::CERT_MARGIN;

/// Version of `fit.paraboloid.ls`.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// The seed when the caller gives none.
pub const DEFAULT_SEED: u64 = 0;
/// Most points of the multi-start ([`init::some_of`]); more are fitted once, from its best outcome.
pub const START_POINTS: usize = 4096;
/// Most points of the search for the direction.
pub const SCAN_POINTS: usize = 256;
/// Directions over half the sphere that it starts from.
pub const DIRECTIONS: usize = 300;
/// Most of the hollows it finds that are solved.
pub const BASINS: usize = 6;
/// About the angle between two neighbouring ones, radians.
const SPACING: f64 = 0.15;
/// Most moves of a direction down its hollow; the solver goes on from there.
const MOVES: usize = 60;
/// `pi (3 - sqrt 5)`: the turn from one direction to the next.
const GOLDEN_ANGLE: f64 = 2.399_963_229_728_653;
/// Most solve rounds per start.
pub const REPARAM_ROUNDS: usize = 8;
/// Most Newton steps to a foot point.
pub const FOOT_STEPS: usize = 50;
/// A start whose root mean square is within this factor of the least one is another answer when it ends
/// elsewhere \[unverified\].
pub const RIVAL: f64 = 2.0;
/// The stream of the starts, which no other fit has.
pub const STREAM: u64 = 20;
/// Largest standard uncertainty of the axis through the [`Fit`] trait, radians \[unverified\]. Wider than for a
/// cone: the axis of a shallow dish is hardly seen, because a tilt with a shift of the vertex moves the surface
/// only in the third order.
pub const DEFAULT_MAX_AXIS_U_RAD: f64 = 5e-3;
/// Largest relative standard uncertainty of the focal length of a call that names none \[unverified\].
pub const DEFAULT_FOCAL_COND_LIMIT: f64 = 0.05;

const OP: &str = "fit.ls_paraboloid";
/// Most parameters: `a, b, u, v, w, k`.
const NP: usize = 6;
const NAMES: [&str; NP] = ["a", "b", "u", "v", "w", "focal"];

/// The least-squares paraboloid with the default options.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ParaboloidLs;

/// The paraboloid's own options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParabOptions {
    /// The focal length when it is not to be fitted, metres.
    pub focal: Option<f64>,
    /// The direction of the axis when it is not to be fitted; its sign does not count.
    pub axis: Option<V3>,
    /// Largest relative standard uncertainty of a fitted focal length.
    pub focal_cond_limit: f64,
    /// Largest standard uncertainty of the axis direction of a fit that is not marked `weak_axis`, radians.
    pub max_axis_u_rad: f64,
}

impl Default for ParabOptions {
    fn default() -> Self {
        ParabOptions {
            focal: None,
            axis: None,
            focal_cond_limit: DEFAULT_FOCAL_COND_LIMIT,
            max_axis_u_rad: DEFAULT_MAX_AXIS_U_RAD,
        }
    }
}

impl ParabOptions {
    /// `InvalidParams` `paraboloid.focal` unless finite and positive, `paraboloid.axis` for no direction,
    /// `paraboloid.focal_cond_limit` and `paraboloid.max_axis_u_rad` unless positive.
    pub fn validate(&self) -> Result<(), FitError> {
        let bad = |field| Err(FitError::InvalidParams { field });
        if !self.focal.is_none_or(|x| x.is_finite() && x > 0.0) {
            return bad("paraboloid.focal");
        }
        if self.axis.is_some_and(|d| unit_direction(d).is_err()) {
            return bad("paraboloid.axis");
        }
        if self.focal_cond_limit.is_nan() || self.focal_cond_limit <= 0.0 {
            return bad("paraboloid.focal_cond_limit");
        }
        if self.max_axis_u_rad.is_nan() || self.max_axis_u_rad <= 0.0 {
            return bad("paraboloid.max_axis_u_rad");
        }
        Ok(())
    }
}

/// Standard uncertainties `sigma sqrt(diag((J^T J)^-1))` about the final paraboloid, `sigma^2` the residual
/// variance: the noise of the points through the linearised fit, not the uncertainty of the measurement.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParabUncertainty {
    /// Residual standard deviation, metres.
    pub sigma_m: f64,
    /// The direction of the axis, radians; 0 for a given one.
    pub axis_rad: f64,
    /// The vertex across the axis (the root of the sum of squares) and along it, metres.
    pub vertex_m: [f64; 2],
    /// The focal length relative to itself; `None` for a given one.
    pub focal_rel: Option<f64>,
}

/// A fitted paraboloid with its record.
#[derive(Debug, Clone, PartialEq)]
pub struct ParabFit {
    pub result: FitResult,
    /// The vertex (metres), the unit axis from it into the dish, and the focal length (metres).
    pub vertex: V3,
    pub axis: V3,
    pub focal: f64,
    pub options: ParabOptions,
    /// The frame that starts and outcomes refer to (metres), and the names of their parameters.
    pub frame: AxisFrame,
    pub param_names: Vec<&'static str>,
    pub starts: Vec<Vec<f64>>,
    /// One for each start, in order: the objective and the parameters, or its error.
    pub per_start: Vec<StartSummary<FitError>>,
    pub best_index: u32,
    /// A start ended elsewhere, beyond the tolerances, and nearly as well (step 5).
    pub local_optimum_only: bool,
    pub origin: StartOrigin,
    /// Root mean square distance of the points from their least-squares plane, metres.
    pub plane_rms: f64,
    pub uncertainty: ParabUncertainty,
    /// `uncertainty.axis_rad` is above the limit of the options.
    pub weak_axis: bool,
}

fn dom(detail: &'static str) -> NumError {
    NumError::Domain { op: OP, detail }
}

fn id() -> AlgorithmId {
    // Least squares is defined for every primitive, so this cannot fail.
    algorithm_id(Primitive::Paraboloid, Method::LeastSquares, VERSION).unwrap_or_else(|_| AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Paraboloid.slug().to_string(),
        method: Method::LeastSquares.slug().to_string(),
        version: VERSION,
    })
}

/// The command data row of `fit.ls_paraboloid@1` (W2, dry run R1, D0 per seed).
pub fn paraboloid_command_row() -> Result<CommandRow, FitError> {
    const L: Option<(&str, &str)> = Some(("length", "m"));
    const A: Option<(&str, &str)> = Some(("angle", "rad"));
    const C: Option<(&str, &str)> = Some(("count", "1"));
    const D: Option<(&str, &str)> = Some(("dimensionless", "1"));
    let fld = |name, ty, quantity| Field { name, ty, quantity, required: false };
    let mut row = command_row(Primitive::Paraboloid, Method::LeastSquares, VERSION, Determinism::D0)?;
    row.params.extend([
        fld("paraboloid.focal", ValueType::Number, L),
        fld("paraboloid.axis", ValueType::NumberArray, D),
        fld("paraboloid.focal_cond_limit", ValueType::Number, D),
        fld("paraboloid.max_axis_u_rad", ValueType::Number, A),
    ]);
    row.result.extend([
        fld("paraboloid.u_axis", ValueType::Number, A),
        fld("paraboloid.u_vertex", ValueType::NumberArray, L),
        fld("paraboloid.u_focal_rel", ValueType::Number, D),
        fld("paraboloid.weak_axis", ValueType::Boolean, None),
        fld("multistart.best_index", ValueType::Integer, C),
        fld("multistart.start_count", ValueType::Integer, C),
        fld("multistart.local_optimum_only", ValueType::Boolean, None),
        fld("check.plane_rms", ValueType::Number, L),
    ]);
    Ok(row)
}

/// Which parameters are free: a given axis, which is that of every frame, and a given `k` in scaled units.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Layout {
    axis: bool,
    k: Option<f64>,
}

impl Layout {
    fn is_free(&self, i: usize) -> bool {
        match i {
            0 | 1 => !self.axis,
            5 => self.k.is_none(),
            _ => true,
        }
    }

    fn n(&self) -> usize {
        (0..NP).filter(|i| self.is_free(*i)).count()
    }

    fn free<T: Copy>(&self, p: [T; NP]) -> Vec<T> {
        p.iter().enumerate().filter(|(i, _)| self.is_free(*i)).map(|(_, x)| *x).collect()
    }

    /// All six, with `k` for a given one.
    fn full(&self, x: &[f64], k: f64) -> Result<[f64; NP], NumError> {
        let mut it = x.iter().copied();
        let mut out = [0.0; NP];
        for (i, o) in out.iter_mut().enumerate() {
            *o = if self.is_free(i) {
                it.next().ok_or(dom("param_count"))?
            } else if i == 5 {
                k
            } else {
                0.0
            };
        }
        if it.next().is_some() {
            return Err(dom("param_count"));
        }
        Ok(out)
    }

    fn scaled(&self, x: &[f64]) -> Result<[f64; NP], NumError> {
        self.full(x, self.k.unwrap_or(0.0))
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
    /// Vertex, unit axis and the length of the axis before.
    ///
    /// A tilt turns the dish about the point that lies `pivot` along the axis from the vertex.
    fn axis(&self, p: &[f64; NP], pivot: f64) -> Result<(V3, V3, f64), NumError> {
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
        let d = d.map(|x| x / n);
        for k in 0..3 {
            c[k] += pivot * (self.a[k] - d[k]);
        }
        Ok((c, d, n))
    }
}

struct Problem<'a> {
    q: &'a [f64],
    fr: Frame,
    /// Where on the axis the tilts turn the dish ([`Frame::axis`]). About the centre of curvature a tilt hardly moves a
    /// shallow dish, while about the vertex it does nearly what a shift does.
    pivot: f64,
    layout: Layout,
}

/// The radius of the nearest point of `z = k rho^2` to the point `(rho, z)` of the meridian, `rho >= 0`.
fn foot(rho: f64, z: f64, k: f64) -> Result<f64, NumError> {
    let (c3, c1) = (2.0 * (k * k), 1.0 - 2.0 * (k * z));
    let g = |t: f64| (c3 * (t * t) + c1) * t - rho;
    // Above the root: at `rho` if the point is not beyond the centre of curvature, or else further out.
    let mut t = rho;
    if c1 < 0.0 && c3 > 0.0 {
        let s = f::sqrt(-c1 / c3)?;
        if s > t {
            t = s;
        }
    }
    for _ in 0..64 {
        if g(t) >= 0.0 {
            break;
        }
        t *= 2.0;
    }
    for _ in 0..FOOT_STEPS {
        let slope = 3.0 * (c3 * (t * t)) + c1;
        if slope.is_nan() || slope <= 0.0 {
            break;
        }
        let next = t - g(t) / slope;
        // Newton falls to the root of a convex function from above, until rounding stops it.
        if next.is_nan() || next >= t {
            break;
        }
        t = if next > 0.0 { next } else { 0.0 };
    }
    if t.is_finite() {
        Ok(t)
    } else {
        Err(dom("foot_point"))
    }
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
        let p = self.layout.scaled(x)?;
        let (c, d, n) = self.fr.axis(&p, self.pivot)?;
        let k = p[5];
        let shift = [self.fr.e1, self.fr.e2, self.fr.a];
        let mut along = [0.0; 3];
        for (a, e) in along.iter_mut().zip(&shift) {
            *a = red::dot(e, &d)?;
        }
        let np = self.layout.n();
        for ((q, r), row) in self.q.chunks_exact(3).zip(r).zip(j.chunks_exact_mut(np)) {
            let (z, rho, across) = place(q, c, d)?;
            let t = foot(rho, z, k)?;
            let steep = 2.0 * (k * t);
            let m = f::hypot(1.0, steep)?;
            // The unit normal of the convex side at the foot, in the meridian.
            let (nr, nz) = (steep / m, -1.0 / m);
            *r = nr * (rho - t) + nz * (z - k * (t * t));
            let mut out = [0.0; NP];
            for (i, e) in shift.iter().enumerate() {
                let g = if rho > 0.0 { red::dot(&across, e)? / rho } else { 0.0 };
                if let Some(o) = out.get_mut(2 + i) {
                    *o = -(nr * g) - nz * along[i];
                }
                if i < 2 {
                    out[i] = g * (nz * rho + nr * (self.pivot - z)) / n;
                }
            }
            out[5] = (t * t) / m;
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
    k: f64,
    last: NllsResult,
    iterations: usize,
}

/// Step 5 for one start.
fn rounds(q: &[f64], fr: Frame, layout: Layout, x: Vec<f64>, cfg: &NllsConfig) -> Result<Outcome, FitError> {
    let p = layout.scaled(&x)?;
    let (mut c, mut d, _) = fr.axis(&p, 0.0)?;
    let mut k = p[5];
    let mut iterations = 0usize;
    let mut done: Option<Outcome> = None;
    for _ in 0..REPARAM_ROUNDS {
        let (e1, e2) = init::basis(d)?;
        let fr = Frame { p0: c, a: d, e1, e2 };
        let pivot = if k == 0.0 || layout.axis { 0.0 } else { 0.5 / k };
        let x = layout.free([0.0, 0.0, 0.0, 0.0, 0.0, k]);
        let res = match nlls::solve(&Problem { q, fr, pivot, layout }, &x, cfg) {
            Ok(r) => r,
            Err(e) => {
                let numeric = matches!(e, nlls::SolverError::Numeric { .. } | nlls::SolverError::NonFinite { .. });
                let weak =
                    matches!(e, nlls::SolverError::IllConditioned { .. } | nlls::SolverError::RankDeficient { .. });
                // An earlier round stands, unless this one shows that its paraboloid is not determined.
                if done.is_some() && !numeric && !weak {
                    break;
                }
                return Err(FitError::from_solver(e, cfg));
            }
        };
        iterations = iterations.saturating_add(res.iterations);
        let p = layout.scaled(&res.p)?;
        (c, d, _) = fr.axis(&p, pivot)?;
        k = p[5];
        let stop = res.iterations == 0;
        done = Some(Outcome { c, d, k, last: res, iterations });
        if stop {
            break;
        }
    }
    let mut out = done.ok_or(FitError::Num(dom("rounds")))?;
    out.iterations = iterations;
    if out.k == 0.0 {
        return Err(FitError::Num(dom("plane")));
    }
    if out.k < 0.0 {
        // The dish opens the other way. A given focal length does not get here: it is positive.
        out.k = -out.k;
        out.d = out.d.map(|x| -x);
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
    // Dishes that open to opposite sides differ, though their axes are one line.
    let focal = len(0.25 / o.k)? * if along < 0.0 { -1.0 } else { 1.0 };
    Ok(layout.free([
        red::dot(&o.d, &fr.e1)? / along,
        red::dot(&o.d, &fr.e2)? / along,
        len(red::dot(&w, &fr.e1)?)?,
        len(red::dot(&w, &fr.e2)?)?,
        len(red::dot(&w, &fr.a)?)?,
        focal,
    ]))
}

fn check(pts: &PointsView<'_>, params: &FitParams, options: &ParabOptions) -> Result<(), FitError> {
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

/// At most `most` of the points ([`init::some_of`]).
fn thinned(q: &[f64], most: usize) -> Result<Vec<f64>, FitError> {
    let ids = init::some_of(q.len() / 3, most)?;
    Ok(ids.iter().flat_map(|i| q[3 * i..3 * i + 3].iter().copied()).collect())
}

/// The bowl `z = c0 + c1 x + c2 y + k (x^2 + y^2)` along the direction `d` with the least squares of the heights,
/// or of `c0`, `c1`, `c2` for a given `k`: its `(c0, c1, c2, k)`, with `d` turned round if `k` is negative, and the
/// mean square distance of the points from it, to the first order. `None` where the points do not hold one.
fn bowl(q: &[f64], d: V3, k: Option<f64>) -> Result<Option<Bowl>, FitError> {
    let (e1, e2) = init::basis(d)?;
    let n = q.len() / 3;
    let dot = |p: &[f64], e: &V3| (p[0] * e[0] + p[1] * e[1]) + p[2] * e[2];
    // The columns 1, x, y, x^2 + y^2 and the height. Many directions are tried, so this is plain arithmetic.
    let mut cols = [(); 5].map(|()| Vec::with_capacity(n));
    for p in q.chunks_exact(3) {
        let (x, y) = (dot(p, &e1), dot(p, &e2));
        let round = x * x + y * y;
        for (c, v) in cols.iter_mut().zip([1.0, x, y, round, dot(p, &d) - k.map_or(0.0, |k| k * round)]) {
            c.push(v);
        }
    }
    let [one, x, y, round, z] = &cols;
    let free: &[&Vec<f64>] = if k.is_some() { &[one, x, y] } else { &[one, x, y, round] };
    // Points on one line or one circle about this direction do not hold the bowl.
    let Some(c) = least_squares(free, z)? else { return Ok(None) };
    let (c0, c1, c2, kf) = (c[0], c[1], c[2], k.unwrap_or(c[3]));
    if kf.is_nan() || kf == 0.0 {
        return Ok(None);
    }
    // Heights overstate the distance from a steep surface.
    let mut cost = 0.0;
    for i in 0..n {
        let (x, y) = (x[i], y[i]);
        let bent = if k.is_none() { kf * round[i] } else { 0.0 };
        let h = ((c0 + c1 * x) + (c2 * y + bent)) - z[i];
        let (sx, sy) = (c1 + 2.0 * (kf * x), c2 + 2.0 * (kf * y));
        cost += (h * h) / ((1.0 + sx * sx) + sy * sy);
    }
    let cost = cost / n as f64;
    if !cost.is_finite() {
        return Ok(None);
    }
    let (u, v) = (-c1 / (2.0 * kf), -c2 / (2.0 * kf));
    let w = c0 - kf * (u * u + v * v);
    let p0 = [0, 1, 2].map(|i| (u * e1[i] + v * e2[i]) + w * d[i]);
    if p0.iter().any(|x| !x.is_finite()) {
        return Ok(None);
    }
    // Without a given focal length the opposite direction has the bowl with the other sign.
    let d = if kf < 0.0 { d.map(|x| -x) } else { d };
    Ok(Some(Bowl { cost, d, p0, k: kf.abs() }))
}

/// The coefficients of at most four columns with the least squares of what is left of `z`, by the modified Gram-Schmidt
/// process; `None` if a column is a sum of those before it but for a billionth.
fn least_squares(cols: &[&Vec<f64>], z: &[f64]) -> Result<Option<[f64; 4]>, NumError> {
    let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| a * b).sum::<f64>();
    let mut q: Vec<Vec<f64>> = Vec::with_capacity(cols.len());
    let mut r = [[0.0; 4]; 4];
    let mut rest = z.to_vec();
    let mut right = [0.0; 4];
    for (j, c) in cols.iter().enumerate() {
        let mut v = c.to_vec();
        let whole = dot(&v, &v);
        for (i, q) in q.iter().enumerate() {
            r[i][j] = dot(q, &v);
            v.iter_mut().zip(q).for_each(|(v, q)| *v -= r[i][j] * q);
        }
        let left = dot(&v, &v);
        if left.is_nan() || left <= 1e-18 * whole {
            return Ok(None);
        }
        let l = f::sqrt(left)?;
        v.iter_mut().for_each(|v| *v /= l);
        r[j][j] = l;
        right[j] = dot(&v, &rest);
        rest.iter_mut().zip(&v).for_each(|(z, v)| *z -= right[j] * v);
        q.push(v);
    }
    let mut x = [0.0; 4];
    for j in (0..cols.len()).rev() {
        let known: f64 = (j + 1..cols.len()).map(|k| r[j][k] * x[k]).sum();
        x[j] = (right[j] - known) / r[j][j];
    }
    Ok(Some(x))
}

struct Bowl {
    cost: f64,
    d: V3,
    p0: V3,
    k: f64,
}

/// Step 2: the bowls of the least cost over the directions, the best one first. Each is refined by moves of its
/// direction, and those that end at one are one.
fn bowls(q: &[f64], axis: Option<V3>, k: Option<f64>) -> Result<Vec<Bowl>, FitError> {
    let mut out: Vec<Bowl> = Vec::new();
    if let Some(d) = axis {
        out.extend(bowl(q, d, k)?);
        // With a given focal length the dish opens to one of the two sides.
        if k.is_some() {
            out.extend(bowl(q, d.map(|x| -x), k)?);
        }
        out.sort_by(|a, b| a.cost.total_cmp(&b.cost));
        return Ok(out);
    }
    let few = thinned(q, SCAN_POINTS)?;
    // Directions spread evenly over half the sphere, or over all of it where the two sides differ.
    let count = if k.is_some() { 2 * DIRECTIONS } else { DIRECTIONS };
    let mut all = Vec::with_capacity(count);
    for i in 0..count {
        let t = (i as f64 + 0.5) / DIRECTIONS as f64;
        let z = 1.0 - t;
        let a = i as f64 * GOLDEN_ANGLE;
        let r = f::sqrt(1.0 - z * z)?;
        all.extend(bowl(&few, [r * f::cos(a)?, r * f::sin(a)?, z], k)?);
    }
    all.sort_by(|a, b| a.cost.total_cmp(&b.cost));
    for b in all {
        if out.len() >= BASINS {
            break;
        }
        // One that is beside a better one belongs to its hollow.
        if out.iter().any(|o| near(o.d, b.d, 2.0 * SPACING)) {
            continue;
        }
        let mut b = b;
        let (mut step, mut moves) = (SPACING, 0);
        while step > 1e-4 && moves < MOVES {
            moves += 1;
            let (e1, e2) = init::basis(b.d)?;
            let mut better = None;
            for (e, s) in [(e1, step), (e1, -step), (e2, step), (e2, -step)] {
                let d = unit_direction([0, 1, 2].map(|i| b.d[i] + s * e[i]))?;
                if let Some(n) = bowl(&few, d, k)? {
                    let least = better.as_ref().map_or(b.cost, |m: &Bowl| m.cost);
                    if n.cost < least {
                        better = Some(n);
                    }
                }
            }
            match better {
                Some(n) => b = n,
                None => step *= 0.5,
            }
        }
        if !out.iter().any(|o| near(o.d, b.d, 0.02)) {
            out.push(b);
        }
    }
    out.sort_by(|a, b| a.cost.total_cmp(&b.cost));
    Ok(out)
}

/// Whether two directions are closer than the angle `a`, which is small.
fn near(d: V3, e: V3, a: f64) -> bool {
    let w = [d[0] - e[0], d[1] - e[1], d[2] - e[2]];
    (w[0] * w[0] + w[1] * w[1]) + w[2] * w[2] < a * a
}

/// The relative standard uncertainty of the curvature of the bowl `z = c0 + c1 x + c2 y + c3 (x^2 + y^2)` over
/// the plane of the points: that of `c3` is the residual standard deviation over the norm of the part of
/// `x^2 + y^2` that the other three columns do not explain.
fn bowl_doubt(c: &Centred, q: &[f64]) -> Result<f64, FitError> {
    let d = data_shape(c)?.axes[2];
    let (e1, e2) = init::basis(d)?;
    let (mut flat, mut bowl, mut z) = (Vec::new(), Vec::new(), Vec::new());
    for p in q.chunks_exact(3) {
        let (x, y) = (red::dot(p, &e1)?, red::dot(p, &e2)?);
        flat.push(vec![1.0, x, y]);
        bowl.push(x * x + y * y);
        z.push(red::dot(p, &d)?);
    }
    let flat = Mat::from_rows(&flat)?;
    let left = |b: &[f64]| -> Result<Vec<f64>, FitError> {
        let s = lstsq(&flat, b, DEFAULT_RANK_TOL)?;
        let mut out = b.to_vec();
        for (o, row) in out.iter_mut().zip(0..) {
            *o -= red::dot(flat.row(row)?, &s.x)?;
        }
        Ok(out)
    };
    let (bowl, z) = (left(&bowl)?, left(&z)?);
    let size = red::sum_sq(&bowl)?;
    if size.is_nan() || size <= 0.0 {
        return Ok(f64::INFINITY);
    }
    let c3 = red::dot(&bowl, &z)? / size;
    let rest = z.iter().zip(&bowl).map(|(z, b)| z - c3 * b).collect::<Vec<_>>();
    let sigma = f::sqrt(red::sum_sq(&rest)? / (rest.len() as f64 - 4.0))?;
    Ok(sigma / (f::sqrt(size)? * c3.abs()))
}

/// Fits the paraboloid. Read [`ParabFit::local_optimum_only`] and [`ParabFit::weak_axis`]: the fit comes back
/// with them.
///
/// # Errors
///
/// The contract's checks, [`FitError::MultiStartFailed`], [`FitError::IllConditionedMeasure`]
/// (`focal_length`), [`FitError::IllConditioned`] and [`FitError::ImplausibleFit`].
pub fn fit_paraboloid(
    pts: &PointsView<'_>,
    params: &FitParams,
    options: &ParabOptions,
    seed: Option<u64>,
) -> Result<ParabFit, FitError> {
    check(pts, params, options)?;
    let (c, _) = check_points(Primitive::Paraboloid, pts, &params.thresholds)?;
    let (q, map) = (c.xyz(), *c.map());
    let k = options.focal.map(|x| map.forward_length(x)).transpose()?.map(|x| 0.25 / x);
    let axis = options.axis.map(unit_direction).transpose()?;
    let layout = Layout { axis: axis.is_some(), k };
    let some = thinned(q, START_POINTS)?;
    // Each hollow of the search is solved, and the starts are about the best end.
    let mut hollows = Vec::new();
    let found = bowls(&some, axis, k)?;
    for b in &found {
        pts.go_on()?;
        let (e1, e2) = init::basis(b.d)?;
        let x = layout.free([0.0, 0.0, 0.0, 0.0, 0.0, b.k]);
        hollows.extend(rounds(&some, Frame { p0: b.p0, a: b.d, e1, e2 }, layout, x, &params.nlls).ok());
    }
    hollows.sort_by(|a, b| a.last.cost.total_cmp(&b.last.cost));
    let (p0, a, near_k) = match (hollows.first(), found.first()) {
        (Some(o), _) => (o.c, o.d, o.k),
        (None, Some(b)) => (b.p0, b.d, b.k),
        (None, None) => return Err(FitError::IllConditioned { cond: None }),
    };
    let (e1, e2) = init::basis(a)?;
    let fr = Frame { p0, a, e1, e2 };
    // The radius of the points about the axis.
    let size = some.chunks_exact(3).map(|p| Ok(place(p, p0, a)?.1)).collect::<Result<Vec<_>, NumError>>()?;
    let size = map.inverse_length(red::norm2(&size)? / f::sqrt(size.len() as f64)?)?;
    let primary = [0.0, 0.0, 0.0, 0.0, 0.0, map.inverse_length(0.25 / near_k)?];
    let tilt = f::tan(core::f64::consts::PI / 12.0)?;
    let tol = init::AGREEMENT_TOL;
    // The axis of a shallow dish goes with its vertex, a focal length away.
    let reach = if primary[5] > size { primary[5] } else { size };
    let spec = StartSpec {
        primary: layout.free(primary),
        half_widths: layout.free([tilt, tilt, init::POSITION_BOX * size, init::POSITION_BOX * size, 0.0, 0.0]),
        count: init::DEFAULT_COUNT,
        seed: seed.unwrap_or(DEFAULT_SEED),
        stream: STREAM,
        tolerances: layout.free([tol, tol, tol * reach, tol * reach, tol * reach, tol * reach]),
    };
    let solve = |s: &[f64]| -> mstart::SolveResult<Outcome, FitError> {
        pts.go_on()?;
        let mut p = layout.full(s, 0.0)?;
        for x in p.iter_mut().skip(2) {
            *x = map.forward_length(*x)?;
        }
        p[5] = k.unwrap_or(0.25 / p[5]);
        let o = rounds(&some, fr, layout, layout.free(p), &params.nlls)?;
        let at = comparable(&o, &fr, layout, &c)?;
        let cost = o.last.cost;
        Ok((o, cost, at))
    };
    let out = mstart::run(&spec, solve);
    pts.go_on()?;
    let out = match out {
        Ok(o) => o,
        Err(e) => {
            // Points that say little of the focal length are the usual reason, and a bowl over their plane shows it.
            if layout.k.is_none() {
                let value = bowl_doubt(&c, &some)?;
                if f::total_cmp(value, options.focal_cond_limit)? == Ordering::Greater {
                    return Err(FitError::IllConditionedMeasure { measure: "focal_length", value });
                }
            }
            return Err(failed(e));
        }
    };
    // All points, from where the best start of the thinned ones ended.
    let whole = if some.len() < q.len() {
        let b = &out.best;
        let (e1, e2) = init::basis(b.d)?;
        let fr = Frame { p0: b.c, a: b.d, e1, e2 };
        pts.go_on()?;
        Some(rounds(q, fr, layout, layout.free([0.0, 0.0, 0.0, 0.0, 0.0, b.k]), &params.nlls)?)
    } else {
        None
    };
    let best = whole.as_ref().unwrap_or(&out.best);
    let focal_scaled = 0.25 / best.k;
    let cond = best.last.cond;
    if !cond.is_finite() || f::total_cmp(cond, params.thresholds.cond_max)? == Ordering::Greater {
        return Err(FitError::IllConditioned { cond: if cond.is_finite() { Some(cond) } else { None } });
    }
    // A given axis stays, bit for bit, on the side to which the dish opens.
    let axis = match axis {
        Some(d) if red::dot(&d, &best.d)? < 0.0 => d.map(|x| 0.0 - x),
        Some(d) => d,
        None => unit_direction(best.d)?,
    };
    let vertex = map.inverse(best.c)?;
    let focal = options.focal.map_or_else(|| map.inverse_length(focal_scaled), Ok)?;
    let feature = FittedFeature::Paraboloid { apex: vertex, d: axis, focal };
    // A round that turned the axis round has the signs of the other side.
    let residuals = signed(q, best)?.iter().map(|r| map.inverse_length(*r)).collect::<Result<Vec<_>, _>>()?;
    let mut diagnostics = FitDiagnostics::from_nlls(&best.last);
    diagnostics.iterations = best.iterations;
    let result = FitResult::assemble(&feature, residuals, diagnostics, None, id())?;
    // The one of the feature, which has been normalised once more: up to the last bit that of a given axis.
    let axis = match result.feature {
        FittedFeature::Paraboloid { d, .. } => d,
        _ => axis,
    };

    let normal = data_shape(&c)?.axes[2];
    let flat = q.chunks_exact(3).map(|p| red::dot(p, &normal)).collect::<Result<Vec<_>, _>>()?;
    let plane_rms = map.inverse_length(red::norm2(&flat)? / f::sqrt(c.len() as f64)?)?;
    let uncertainty = uncertainty(&c, layout, (best.c, best.d, best.k))?;
    if let Some(value) = uncertainty.focal_rel {
        if f::total_cmp(value, options.focal_cond_limit)? == Ordering::Greater {
            return Err(FitError::IllConditionedMeasure { measure: "focal_length", value });
        }
    }
    if f::total_cmp(result.stats.rms, (1.0 + CERT_MARGIN) * plane_rms)? != Ordering::Less {
        return Err(FitError::ImplausibleFit { rms: result.stats.rms, bound: plane_rms });
    }
    let mut local_optimum_only = out.local_optimum_only && rival(&out.per_start, out.best_index, &spec.tolerances)?;
    // So does a hollow that ends elsewhere and nearly as well.
    let at_best = comparable(&out.best, &fr, layout, &c)?;
    for o in hollows.iter().filter(|o| o.last.cost <= RIVAL * RIVAL * out.best.last.cost) {
        let other = match comparable(o, &fr, layout, &c) {
            Ok(x) => x.iter().zip(&at_best).zip(&spec.tolerances).any(|((a, b), tol)| (a - b).abs() > *tol),
            // Square to the best one's axis.
            Err(_) => true,
        };
        local_optimum_only = local_optimum_only || other;
    }
    let weak_axis = f::total_cmp(uncertainty.axis_rad, options.max_axis_u_rad)? == Ordering::Greater;
    let frame = AxisFrame { point: map.inverse(fr.p0)?, axis: fr.a, e1: fr.e1, e2: fr.e2 };
    Ok(ParabFit {
        result,
        vertex,
        axis,
        focal,
        options: *options,
        frame,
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

/// The residuals and the Jacobian at an outcome, about its own axis.
fn at(q: &[f64], layout: Layout, (c, d, k): (V3, V3, f64)) -> Result<(Vec<f64>, Vec<f64>), FitError> {
    let (e1, e2) = init::basis(d)?;
    let prob = Problem { q, fr: Frame { p0: c, a: d, e1, e2 }, pivot: 0.0, layout };
    let (m, n) = (prob.n_resid(), prob.n_params());
    let (mut r, mut j) = (vec![0.0; m], vec![0.0; m * n]);
    prob.eval(&layout.free([0.0, 0.0, 0.0, 0.0, 0.0, k]), &mut r, &mut j)?;
    Ok((r, j))
}

fn signed(q: &[f64], o: &Outcome) -> Result<Vec<f64>, FitError> {
    Ok(at(q, Layout { axis: true, k: Some(o.k) }, (o.c, o.d, o.k))?.0)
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

/// Rows of the Jacobian that are factored together.
const QR_ROWS: usize = 250;

/// Step 6: the inverse of `J^T J` at the paraboloid in its own frame.
fn uncertainty(c: &Centred, layout: Layout, dish: (V3, V3, f64)) -> Result<ParabUncertainty, FitError> {
    let (r, j) = at(c.xyz(), layout, dish)?;
    let (m, n) = (r.len(), layout.n());
    if m <= n {
        return Err(FitError::TooFewPoints { n: m, need: n + 1 });
    }
    let sigma = f::sqrt(red::sum_sq(&r)? / (m - n) as f64)?;
    // `J = Q R`, so the inverse of `J^T J` has the squared lengths of the rows of `R^-1` on its diagonal. By columns
    // of length 1, and not by `J^T J`, whose condition is the square of that of `J`.
    let mut size = vec![0.0; n];
    for (k, s) in size.iter_mut().enumerate() {
        *s = red::norm2(&j.iter().skip(k).step_by(n).copied().collect::<Vec<_>>())?;
        if s.is_nan() || *s <= 0.0 {
            return Err(FitError::IllConditioned { cond: None });
        }
    }
    // Block by block: the factor of the rows so far stands above the next ones.
    let mut rows: Vec<Vec<f64>> = Vec::with_capacity(QR_ROWS + n);
    let mut factor = None;
    let mut left = m;
    for row in j.chunks_exact(n) {
        rows.push(row.iter().zip(&size).map(|(x, s)| x / s).collect());
        left -= 1;
        if left == 0 || rows.len() >= QR_ROWS + n {
            let r = qr(&Mat::from_rows(&rows)?, DEFAULT_RANK_TOL)?.r()?;
            rows.clear();
            for k in 0..r.rows() {
                rows.push(r.row(k)?.to_vec());
            }
            factor = Some(r);
        }
    }
    let factor = factor.ok_or(FitError::IllConditioned { cond: None })?;
    let mut squares = vec![vec![0.0; n]; n];
    for k in 0..n {
        let mut e = vec![0.0; n];
        e[k] = 1.0;
        let x = solve_upper(&factor, &e, 1e-13).map_err(|_| FitError::IllConditioned { cond: None })?;
        for (row, x) in squares.iter_mut().zip(x) {
            row[k] = x;
        }
    }
    let mut u = Vec::with_capacity(n);
    for (row, s) in squares.iter().zip(&size) {
        u.push(sigma * (red::norm2(row)? / s));
    }
    let u = layout.full(&u, 0.0)?;
    let len = |x: f64| c.map().inverse_length(x);
    Ok(ParabUncertainty {
        sigma_m: len(sigma)?,
        axis_rad: f::hypot(u[0], u[1])?,
        vertex_m: [len(f::hypot(u[2], u[3])?)?, len(u[4])?],
        // f = 1 / (4 k), so both have the same relative uncertainty.
        focal_rel: if layout.k.is_none() { Some(u[5] / dish.2) } else { None },
    })
}

impl Fit for ParaboloidLs {
    fn algorithm_id(&self) -> AlgorithmId {
        id()
    }

    /// With [`ParabOptions::default`]. [`FitError::FlaggedFit`] for a fit that is marked
    /// `local_optimum_only`, and [`FitError::IllConditionedMeasure`] (`u_axis_rad`) for one with a weak axis.
    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, seed: Option<u64>) -> Result<FitResult, FitError> {
        to_fit_result(fit_paraboloid(pts, params, &ParabOptions::default(), seed)?)
    }

    /// The same with its mark `local_optimum_only` instead of a refusal.
    fn fit_flagged(
        &self,
        pts: &PointsView<'_>,
        params: &FitParams,
        seed: Option<u64>,
    ) -> Result<(FitResult, bool), FitError> {
        with_flag(fit_paraboloid(pts, params, &ParabOptions::default(), seed)?)
    }
}

/// The contract's result of a fit without marks.
///
/// # Errors
///
/// As [`ParaboloidLs`]' `fit`.
pub fn to_fit_result(m: ParabFit) -> Result<FitResult, FitError> {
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
pub fn with_flag(m: ParabFit) -> Result<(FitResult, bool), FitError> {
    if m.weak_axis {
        return Err(FitError::IllConditionedMeasure { measure: "u_axis_rad", value: m.uncertainty.axis_rad });
    }
    Ok((m.result, m.local_optimum_only))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// The foot is where the distance is least: against a fine scan of the meridian.
    #[test]
    fn feet_are_the_nearest_points() {
        for k in [0.0, 1e-6, 0.3, 2.0, -0.7] {
            for rho in [0.0, 1e-9, 0.01, 0.5, 2.0] {
                for z in [-3.0, -0.2, 0.0, 0.01, 0.25, 1.0, 4.0] {
                    let t = foot(rho, z, k).unwrap();
                    let far = |t: f64| (rho - t).hypot(z - k * t * t);
                    let least = (0..=40_000).map(|i| far(f64::from(i) * 1e-4)).fold(f64::INFINITY, f64::min);
                    assert!(far(t) <= least + 1e-14, "{k} {rho} {z}: {t} {} {least}", far(t));
                    // Along the tangent nothing is left.
                    let s = 2.0 * k * t;
                    let left = ((rho - t) + s * (z - k * t * t)) / 1f64.hypot(s);
                    assert!(left.abs() < 1e-14 * (1.0 + z.abs()), "{k} {rho} {z}: {left}");
                }
            }
        }
    }

    #[test]
    fn the_jacobian_is_the_derivative() {
        let q: Vec<f64> = (0..60)
            .flat_map(|i| {
                let (a, r) = (f64::from(i) * 0.7, 0.2 + 0.013 * f64::from(i));
                [r * a.cos(), r * a.sin(), 0.4 * r * r + 0.05 * (a * 3.0).sin()]
            })
            .collect();
        let d = unit_direction([0.1, -0.2, 1.0]).unwrap();
        let (e1, e2) = init::basis(d).unwrap();
        let fr = Frame { p0: [0.1, 0.2, -0.1], a: d, e1, e2 };
        let (all, some) = (Layout { axis: false, k: None }, Layout { axis: true, k: Some(0.5) });
        for (layout, pivot) in [(all, 0.0), (all, 1.3), (all, -0.8), (some, 0.0)] {
            let p = Problem { q: &q, fr, pivot, layout };
            let n = p.n_params();
            let x = layout.free([0.05, -0.03, 0.02, 0.04, -0.06, 0.45]);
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
