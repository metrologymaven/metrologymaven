//! Cutting plane, parameters, branches and errors of a section (spec node
//! `KRN.CONS.DERIV.SECT.MODEL`).
//!
//! # Canonical branches
//!
//! [`canonicalize_branches`] gives one order and direction to the same curves, however they were
//! found. `-0.0` becomes `+0.0` first. A closed branch runs counter-clockwise about the plane normal
//! and starts at its lexicographically smallest `(u, v)`; an open one starts at its smaller end.
//! Closed branches come first, then all follow the order of their points.
//!
//! The direction of a closed branch is the sign of its shoelace sum, taken from the smallest vertex.
//! If that sum is within 1e-12 of its terms, the exact turn at the smallest vertex decides, passing
//! over neighbours that coincide with it. That vertex is a corner of the hull, so the turn is straight
//! only if the curve folds back there; then the exact sum decides. A curve without area starts toward
//! the smaller of its two neighbours.
//!
//! # Encoding
//!
//! [`SectionResult::canonical_bytes`] is RFC 8785 JSON with every `f64` as 16 hexadecimal digits of its
//! bits and every integer as decimal digits, both in strings.

use core::cmp::Ordering;

use fid_fit::contract::{unit_direction, FitError, FittedFeature, V3};
use fid_fit::vor::orient2d;
use fid_geo_cad::{AdjError, PcurveError, TrimError};
use fid_geo_nurbs::{AnalyticError, EvalError, InvertError};
use fid_kci::kci::sha256_digest;
use fid_num::{check_finite, check_finite_slice, red, NumError};
use fid_types::Digest;

use crate::contract::json::{self, J};
use crate::contract::{Condition, ConstructError, ConstructParams, Measure, QuantityKind, UndefinedReason};

const OP: &str = "deriv_sect.model";

/// The format tag inside [`SectionResult::canonical_bytes`].
pub const RESULT_FORMAT: &str = "construct.section_result@1";

pub const DEFAULT_CHORD_TOL_M: f64 = 1e-6;
/// The smallest chord tolerance in metres, and relative to the size of the part.
pub const MIN_CHORD_TOL_M: f64 = 1e-10;
pub const MIN_CHORD_REL: f64 = 1e-11;
pub const DEFAULT_GRAZE_ANGLE_RAD: f64 = 1e-3;
pub const MIN_GRAZE_ANGLE_RAD: f64 = 1e-4;
pub const DEFAULT_DISTANCE_THRESHOLD_M: f64 = 1e-6;
pub const DEFAULT_MAX_BISECT_DEPTH: u32 = 30;
pub const MAX_BISECT_DEPTH: u32 = 30;

/// Work limits of every cut; exceeding one is `NumError::NoConvergence`.
pub const MAX_SEGMENTS_PER_FACE: usize = 65_536;
pub const MAX_NEWTON_ITERS: usize = 32;
pub const MAX_QUADTREE_DEPTH: usize = 8;
pub const MAX_QUADTREE_CELLS: usize = 4_096;
pub const MAX_MARCH_STEPS: usize = 65_536;

const PARAM_CHORD_TOL: &str = "chord_tol_m";
const PARAM_DEPTH: &str = "max_bisect_depth";

/// Below this share of its terms a shoelace sum has no reliable sign.
const AREA_REL: f64 = 1e-12;

// ------------------------------------------------------------------ the plane

/// An oriented cutting plane with a right-handed orthonormal frame `(u, v, n)`. The normal keeps the
/// direction the caller gave.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SectionPlane {
    origin: V3,
    normal: V3,
    u_axis: V3,
    v_axis: V3,
}

fn undefined(reason: UndefinedReason) -> ConstructError {
    ConstructError::Undefined { reason }
}

fn unit(v: V3, zero: UndefinedReason) -> Result<V3, ConstructError> {
    unit_direction(v).map_err(|e| match e {
        FitError::InvalidDirection => undefined(zero),
        e => fit_error(e, None),
    })
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// `d` without its part along the unit vector `n`.
fn across(d: V3, n: V3) -> Result<V3, ConstructError> {
    let along = red::dot(&d, &n)?;
    Ok([d[0] - along * n[0], d[1] - along * n[1], d[2] - along * n[2]])
}

impl SectionPlane {
    /// `normal` and `ref_dir` need not have unit length. The u axis is the part of `ref_dir` in the
    /// plane, or of the coordinate axis with the smallest normal component (ties: x before y before z).
    pub fn new(origin: V3, normal: V3, ref_dir: Option<V3>) -> Result<SectionPlane, ConstructError> {
        check_finite_slice(OP, &origin)?;
        check_finite_slice(OP, &normal)?;
        let n = unit(normal, UndefinedReason::ZeroLength)?;
        let toward = match ref_dir {
            Some(d) => {
                check_finite_slice(OP, &d)?;
                let d = unit(d, UndefinedReason::ZeroLength)?;
                // Parallel directions leave only what rounding left of them.
                if cross(d, n).iter().all(|x| x.abs() <= 4.0 * f64::EPSILON) {
                    return Err(undefined(UndefinedReason::Collinear));
                }
                d
            }
            None => {
                let mut k = 0;
                for i in 1..3 {
                    if n[i].abs() < n[k].abs() {
                        k = i;
                    }
                }
                let mut axis = [0.0; 3];
                axis[k] = 1.0;
                axis
            }
        };
        // Twice, so that a direction close to the normal ends up as square to it as any other.
        let once = unit(across(toward, n)?, UndefinedReason::Collinear)?;
        let u_axis = unit(across(once, n)?, UndefinedReason::Collinear)?;
        let v_axis = unit(cross(n, u_axis), UndefinedReason::Collinear)?;
        Ok(SectionPlane { origin: origin.map(|x| x + 0.0), normal: n, u_axis, v_axis })
    }

    pub fn origin(&self) -> V3 {
        self.origin
    }
    pub fn normal(&self) -> V3 {
        self.normal
    }
    pub fn u_axis(&self) -> V3 {
        self.u_axis
    }
    pub fn v_axis(&self) -> V3 {
        self.v_axis
    }

    /// The signed distance of `p` in metres, positive where the normal points.
    pub fn distance(&self, p: V3) -> Result<f64, ConstructError> {
        Ok(red::dot(&self.offset(p), &self.normal)?)
    }
    fn offset(&self, p: V3) -> V3 {
        [p[0] - self.origin[0], p[1] - self.origin[1], p[2] - self.origin[2]]
    }
    /// The plane coordinates of `p`.
    pub fn project_to_2d(&self, p: V3) -> Result<[f64; 2], ConstructError> {
        let d = self.offset(p);
        Ok([red::dot(&d, &self.u_axis)? + 0.0, red::dot(&d, &self.v_axis)? + 0.0])
    }
    /// The point with plane coordinates `q`.
    pub fn unproject_from_2d(&self, q: [f64; 2]) -> Result<V3, ConstructError> {
        let at = |k: usize| (self.origin[k] + q[0] * self.u_axis[k]) + q[1] * self.v_axis[k] + 0.0;
        let p = [at(0), at(1), at(2)];
        check_finite_slice(OP, &p)?;
        Ok(p)
    }
}

// ------------------------------------------------------------------ parameters

/// The parameters of a section, read from [`ConstructParams`] without any hidden default.
#[derive(Debug, Clone, PartialEq)]
pub struct SectionParams {
    chord_tol_m: f64,
    graze_angle_rad: f64,
    distance_threshold_m: f64,
    max_bisect_depth: u32,
    params: ConstructParams,
}

impl SectionParams {
    /// Writes the values into [`ConstructParams`] and reads them back with every check.
    pub fn new(
        chord_tol_m: f64,
        graze_angle_rad: f64,
        distance_threshold_m: f64,
        max_bisect_depth: u32,
        feature_scale_m: f64,
    ) -> Result<SectionParams, ConstructError> {
        let params = ConstructParams::new(graze_angle_rad, distance_threshold_m)?
            .with(PARAM_CHORD_TOL, QuantityKind::Length, chord_tol_m)?
            .with(PARAM_DEPTH, QuantityKind::Count, f64::from(max_bisect_depth))?;
        SectionParams::from_construct_params(&params, feature_scale_m)
    }

    /// The parameters with every `DEFAULT_` value written out, so that they are part of the digest.
    pub fn default_construct_params() -> Result<ConstructParams, ConstructError> {
        ConstructParams::new(DEFAULT_GRAZE_ANGLE_RAD, DEFAULT_DISTANCE_THRESHOLD_M)?
            .with(PARAM_CHORD_TOL, QuantityKind::Length, DEFAULT_CHORD_TOL_M)?
            .with(PARAM_DEPTH, QuantityKind::Count, f64::from(DEFAULT_MAX_BISECT_DEPTH))
    }

    /// `feature_scale_m` is the size of the part, which limits how fine a chord tolerance can be.
    pub fn from_construct_params(
        params: &ConstructParams,
        feature_scale_m: f64,
    ) -> Result<SectionParams, ConstructError> {
        let bad = |field| ConstructError::InvalidParams { field };
        check_finite(OP, feature_scale_m)?;
        if feature_scale_m <= 0.0 {
            return Err(bad("feature_scale_m"));
        }
        let graze = params.angular_threshold();
        if !(MIN_GRAZE_ANGLE_RAD..=core::f64::consts::PI).contains(&graze) {
            return Err(bad("thresholds.angular"));
        }
        let chord = params.get(PARAM_CHORD_TOL, QuantityKind::Length)?;
        let depth = params.get(PARAM_DEPTH, QuantityKind::Count)?;
        if params.values().any(|(name, _, _)| name != PARAM_CHORD_TOL && name != PARAM_DEPTH) {
            return Err(bad("values"));
        }
        if chord < MIN_CHORD_TOL_M || chord < MIN_CHORD_REL * feature_scale_m {
            return Err(bad(PARAM_CHORD_TOL));
        }
        if !(1.0..=f64::from(MAX_BISECT_DEPTH)).contains(&depth) {
            return Err(bad(PARAM_DEPTH));
        }
        Ok(SectionParams {
            chord_tol_m: chord,
            graze_angle_rad: graze,
            distance_threshold_m: params.distance_threshold(),
            // Exact: an integer in 1..=30.
            max_bisect_depth: depth as u32,
            params: params.clone(),
        })
    }

    pub fn chord_tol_m(&self) -> f64 {
        self.chord_tol_m
    }
    pub fn graze_angle_rad(&self) -> f64 {
        self.graze_angle_rad
    }
    pub fn distance_threshold_m(&self) -> f64 {
        self.distance_threshold_m
    }
    pub fn max_bisect_depth(&self) -> u32 {
        self.max_bisect_depth
    }
    /// The parameters as declared and hashed.
    pub fn params(&self) -> &ConstructParams {
        &self.params
    }
}

// ------------------------------------------------------------------ branches

/// One connected curve of a section.
#[derive(Debug, Clone, PartialEq)]
pub struct SectionBranch {
    pub closed: bool,
    /// Plane coordinates in metres; a closed branch does not repeat its first point.
    pub uv: Vec<[f64; 2]>,
    /// The same points in the frame of the part.
    pub xyz: Vec<V3>,
    /// The face or triangle of every segment.
    pub source_ids: Vec<u64>,
}

/// An end of a piece of curve on one face.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceEndpoint {
    /// The edge of the body it lies on, and the parameter there.
    pub edge: Option<u32>,
    pub edge_t: Option<f64>,
    pub uv: [f64; 2],
    pub xyz: V3,
}

/// A piece of the section on one face.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceSegment {
    pub face_id: u64,
    pub closed: bool,
    pub uv: Vec<[f64; 2]>,
    pub xyz: Vec<V3>,
    pub start: Option<FaceEndpoint>,
    pub end: Option<FaceEndpoint>,
}

/// A mesh as plain data.
#[derive(Debug, Clone, Copy)]
pub struct MeshView<'a> {
    pub vertices: &'a [V3],
    pub triangles: &'a [[u64; 3]],
}

/// The canonical section of a surface.
#[derive(Debug, Clone, PartialEq)]
pub struct SectionResult {
    pub plane: SectionPlane,
    pub branches: Vec<SectionBranch>,
}

impl SectionBranch {
    /// The curve in the plane, `[u, v, 0]`; a closed one repeats its first point at the end.
    pub fn to_plane_polyline(&self) -> FittedFeature {
        let vertices = self.uv.iter().map(|q| [q[0], q[1], 0.0]);
        FittedFeature::Polyline { vertices: vertices.clone().chain(vertices.take(usize::from(self.closed))).collect() }
    }
    /// The curve in the frame of the part; a closed one repeats its first point at the end.
    pub fn to_world_polyline(&self) -> FittedFeature {
        let vertices = self.xyz.iter().copied();
        FittedFeature::Polyline { vertices: vertices.clone().chain(vertices.take(usize::from(self.closed))).collect() }
    }

    fn check(&self) -> Result<(), ConstructError> {
        let n = self.uv.len();
        let (least, sources) = if self.closed { (3, n) } else { (2, n.saturating_sub(1)) };
        if n < least || self.xyz.len() != n || self.source_ids.len() != sources {
            return Err(ConstructError::Num(NumError::LengthMismatch { op: OP, a: n, b: self.xyz.len() }));
        }
        check_finite_slice(OP, self.uv.as_flattened())?;
        check_finite_slice(OP, self.xyz.as_flattened())?;
        Ok(())
    }

    /// Runs the curve the other way; every segment keeps its source.
    fn reverse(&mut self) {
        self.uv.reverse();
        self.xyz.reverse();
        self.source_ids.reverse();
        if self.closed {
            // Vertex 0 stays first: v0, v(m-1), ..., v1.
            self.uv.rotate_right(1);
            self.xyz.rotate_right(1);
        }
    }

    fn canonicalize(&mut self) -> Result<(), ConstructError> {
        self.check()?;
        self.uv.as_flattened_mut().iter_mut().chain(self.xyz.as_flattened_mut()).for_each(|x| *x += 0.0);
        if !self.closed {
            if let (Some(a), Some(b)) = (self.uv.first(), self.uv.last()) {
                // Equal ends: the whole curve decides, so that both directions give one result.
                let turned = self.uv.iter().rev();
                if order(a, b).then_with(|| self.uv.iter().map(Key).cmp(turned.map(Key))) == Ordering::Greater {
                    self.reverse();
                }
            }
            return Ok(());
        }
        let k = smallest(&self.uv);
        self.uv.rotate_left(k);
        self.xyz.rotate_left(k);
        self.source_ids.rotate_left(k);
        let clockwise = match winding(&self.uv)? {
            Ordering::Less => true,
            Ordering::Greater => false,
            Ordering::Equal => match (self.uv.get(1), self.uv.last()) {
                (Some(next), Some(last)) => order(next, last) == Ordering::Greater,
                _ => false,
            },
        };
        if clockwise {
            self.reverse();
        }
        Ok(())
    }

    fn json(&self) -> J {
        let points = |p: &[f64]| J::A(p.iter().map(|x| json::f(*x)).collect());
        J::O(vec![
            ("kind", json::s(if self.closed { "closed" } else { "open" })),
            ("source_ids", J::A(self.source_ids.iter().map(|i| J::S(i.to_string())).collect())),
            ("uv", J::A(self.uv.iter().map(|p| points(p)).collect())),
            ("xyz", J::A(self.xyz.iter().map(|p| points(p)).collect())),
        ])
    }
}

/// A point in the lexicographic total order.
struct Key<'a>(&'a [f64; 2]);
impl PartialEq for Key<'_> {
    fn eq(&self, o: &Self) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Key<'_> {}
impl PartialOrd for Key<'_> {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Key<'_> {
    fn cmp(&self, o: &Self) -> Ordering {
        order(self.0, o.0)
    }
}

fn order(a: &[f64; 2], b: &[f64; 2]) -> Ordering {
    a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1]))
}

/// The first of the smallest points. Where a curve passes that point more than once, the one whose
/// following points are smallest, so that the result does not depend on where the curve started.
fn smallest(uv: &[[f64; 2]]) -> usize {
    let from = |k: usize| uv.iter().cycle().skip(k).take(uv.len()).map(Key);
    let mut best = 0;
    for k in 1..uv.len() {
        let (Some(a), Some(b)) = (uv.get(k), uv.get(best)) else { break };
        if order(a, b).then_with(|| from(k).cmp(from(best))) == Ordering::Less {
            best = k;
        }
    }
    best
}

fn turn(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Result<Ordering, ConstructError> {
    Ok(orient2d(a, b, c)?.cmp(&0))
}

/// The direction of a closed curve that starts at its smallest point: `Greater` is counter-clockwise,
/// `Equal` means that it has no area.
fn winding(uv: &[[f64; 2]]) -> Result<Ordering, ConstructError> {
    let Some((&start, rest)) = uv.split_first() else { return Ok(Ordering::Equal) };
    let mut terms = Vec::new();
    terms.try_reserve_exact(2 * rest.len()).map_err(|_| allocation_failed(OP))?;
    for w in rest.windows(2) {
        let (a, b) = ([w[0][0] - start[0], w[0][1] - start[1]], [w[1][0] - start[0], w[1][1] - start[1]]);
        terms.push(a[0] * b[1]);
        terms.push(0.0 - b[0] * a[1]);
    }
    if terms.is_empty() {
        return Ok(Ordering::Equal);
    }
    let area = red::sum(&terms)?;
    let size: Vec<f64> = terms.iter().map(|t| t.abs()).collect();
    if area.abs() > AREA_REL * red::sum(&size)? {
        return Ok(area.total_cmp(&0.0));
    }
    // The smallest point is a corner of the hull, so the turn there is the direction of a simple curve.
    // It is straight only where the curve folds back onto itself.
    let other = |p: &&[f64; 2]| **p != start;
    if let (Some(first), Some(last)) = (rest.iter().find(other), rest.iter().rev().find(other)) {
        let at = turn(*last, start, *first)?;
        if at != Ordering::Equal {
            return Ok(at);
        }
    }
    let mut exact = Exact::default();
    for (a, b) in uv.iter().zip(uv.iter().cycle().skip(1)) {
        exact.add_product(a[0], b[1]);
        exact.add_product(0.0 - b[0], a[1]);
    }
    Ok(exact.sign())
}

/// A sum without rounding: non-overlapping terms in ascending magnitude (Shewchuk's grow-expansion,
/// Dekker's product, no FMA). Exact while no product under- or overflows.
#[derive(Default)]
pub(super) struct Exact(Vec<f64>);

impl Exact {
    fn add(&mut self, x: f64) {
        let mut q = x;
        let mut out = Vec::with_capacity(self.0.len() + 1);
        for &e in &self.0 {
            let s = q + e;
            let t = s - q;
            let low = (q - (s - t)) + (e - t);
            if low != 0.0 {
                out.push(low);
            }
            q = s;
        }
        if q != 0.0 {
            out.push(q);
        }
        self.0 = out;
    }
    pub(super) fn add_product(&mut self, a: f64, b: f64) {
        let split = |v: f64| {
            let c = 134_217_729.0 * v;
            let high = c - (c - v);
            (high, v - high)
        };
        let p = a * b;
        let ((ah, al), (bh, bl)) = (split(a), split(b));
        self.add(((ah * bh - p) + ah * bl + al * bh) + al * bl);
        self.add(p);
    }
    /// The sum to within about one rounding.
    pub(super) fn estimate(&self) -> f64 {
        self.0.iter().sum()
    }
    fn sign(&self) -> Ordering {
        self.0.last().map_or(Ordering::Equal, |x| x.total_cmp(&0.0))
    }
}

/// Gives the branches their canonical direction, start and order (module documentation).
pub fn canonicalize_branches(branches: &mut [SectionBranch]) -> Result<(), ConstructError> {
    for b in branches.iter_mut() {
        b.canonicalize()?;
    }
    branches.sort_by(|a, b| {
        b.closed
            .cmp(&a.closed)
            .then_with(|| a.uv.iter().map(Key).cmp(b.uv.iter().map(Key)))
            .then_with(|| a.source_ids.cmp(&b.source_ids))
    });
    Ok(())
}

impl SectionResult {
    /// Canonicalizes `branches`.
    pub fn new(plane: SectionPlane, mut branches: Vec<SectionBranch>) -> Result<SectionResult, ConstructError> {
        canonicalize_branches(&mut branches)?;
        Ok(SectionResult { plane, branches })
    }

    pub fn canonical_bytes(&self) -> Vec<u8> {
        let v = |p: V3| J::A(p.iter().map(|x| json::f(*x)).collect());
        json::write(&J::O(vec![
            ("branches", J::A(self.branches.iter().map(SectionBranch::json).collect())),
            ("format", json::s(RESULT_FORMAT)),
            (
                "plane",
                J::O(vec![
                    ("normal", v(self.plane.normal)),
                    ("origin", v(self.plane.origin)),
                    ("u_axis", v(self.plane.u_axis)),
                    ("v_axis", v(self.plane.v_axis)),
                ]),
            ),
        ]))
    }

    pub fn digest(&self) -> Digest {
        sha256_digest(&self.canonical_bytes())
    }
}

// ------------------------------------------------------------------ errors

pub fn plane_misses_surface() -> ConstructError {
    undefined(UndefinedReason::PlaneMissesSurface)
}

/// Refuses an intersection whose surface and plane meet at less than `threshold` radians.
pub fn check_graze_angle(graze_angle_rad: f64, threshold: f64) -> Result<(), ConstructError> {
    Condition::check(Measure::Angle, graze_angle_rad, threshold)
}

/// Refuses a curve that is still `achieved_err_m` off its chords at the last depth.
pub fn check_chord_ratio(chord_tol_m: f64, achieved_err_m: f64) -> Result<(), ConstructError> {
    if achieved_err_m == 0.0 {
        return Ok(());
    }
    Condition::check(Measure::Ratio, chord_tol_m / achieved_err_m, 1.0)
}

pub fn allocation_failed(op: &'static str) -> ConstructError {
    ConstructError::Num(NumError::Domain { op, detail: "allocation_failed" })
}

/// A work limit was reached.
pub fn limit_reached(op: &'static str, limit: usize) -> ConstructError {
    ConstructError::Num(NumError::NoConvergence { op, sweeps: limit })
}

fn not_a_number(op: &'static str) -> ConstructError {
    ConstructError::Num(NumError::NotANumber { op, index: None })
}
fn infinite(op: &'static str) -> ConstructError {
    ConstructError::Num(NumError::Infinite { op, index: None })
}
fn invalid(code: &'static str) -> ConstructError {
    ConstructError::InvalidFeature { index: Some(0), code }
}

pub fn fit_error(e: FitError, index: Option<usize>) -> ConstructError {
    match e {
        FitError::Num(e) => ConstructError::Num(e),
        e => ConstructError::InvalidFeature { index, code: e.code() },
    }
}

pub fn analytic_error(e: AnalyticError) -> ConstructError {
    match e {
        AnalyticError::NotANumber => not_a_number("deriv_sect.surface"),
        AnalyticError::NonFinite => infinite("deriv_sect.surface"),
        e => invalid(e.code()),
    }
}

pub fn eval_error(e: EvalError) -> ConstructError {
    const EVAL: &str = "deriv_sect.eval";
    match e {
        EvalError::NotANumber { .. } => not_a_number(EVAL),
        EvalError::NonFinite => infinite(EVAL),
        EvalError::Inconsistent => invalid(e.code()),
        e => ConstructError::Num(NumError::Domain { op: EVAL, detail: e.code() }),
    }
}

/// `query` is the point that was inverted.
pub fn invert_error<I>(e: InvertError<I>, query: V3) -> ConstructError {
    const INVERT: &str = "deriv_sect.invert";
    match e {
        InvertError::NonFiniteQuery if query.iter().any(|x| x.is_nan()) => not_a_number(INVERT),
        InvertError::NonFiniteQuery | InvertError::NonFinite => infinite(INVERT),
        InvertError::Eval(e) => eval_error(e),
        InvertError::NonConvergence { .. } => limit_reached(INVERT, MAX_NEWTON_ITERS),
    }
}

pub fn pcurve_error(e: &PcurveError) -> ConstructError {
    match e {
        PcurveError::BadTolerance { .. } => ConstructError::InvalidParams { field: "pcurve_tol_m" },
        e => invalid(e.code()),
    }
}

pub fn trim_error(e: &TrimError) -> ConstructError {
    const TRIM: &str = "deriv_sect.trim";
    match e {
        TrimError::BadTolerance { .. } => ConstructError::InvalidParams { field: "trim_tol_m" },
        TrimError::UnknownFace => ConstructError::InvalidParams { field: "face_filter" },
        TrimError::OutsideDomain { .. } => ConstructError::Num(NumError::Domain { op: TRIM, detail: e.code() }),
        TrimError::Budget => limit_reached(TRIM, MAX_SEGMENTS_PER_FACE),
        e => invalid(e.code()),
    }
}

pub fn adjacency_error(e: &AdjError) -> ConstructError {
    invalid(e.code())
}
