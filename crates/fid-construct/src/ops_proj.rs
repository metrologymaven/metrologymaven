//! Orthogonal projections onto planes and lines (spec node `KRN.CONS.OPS.PROJ`).
//!
//! Pure Rust, `f64`, single-threaded, no I/O, no `unsafe`, KNP-1 compliant (all math via
//! `fid_num::f` and `fid_num::red`, no FMA, no `f64::min`/`max`, no `HashMap`/`HashSet`, zero
//! panics).
//!
//! Variants implementing [`Construction`], with their inputs in declared order (the role
//! names are the two halves of the variant name):
//! - [`ProjectPointPlane`] — `construct.project.point_plane@1.0.0` (`point`, `plane`): a point
//! - [`ProjectPointLine`] — `construct.project.point_line@1.0.0` (`point`, `line`): a point
//! - [`ProjectLinePlane`] — `construct.project.line_plane@1.0.0` (`line`, `plane`): a line
//! - [`ProjectCirclePlane`] — `construct.project.circle_plane@1.0.0` (`circle`, `plane`): a
//!   circle or an ellipse
//!
//! Each variant also has `evaluate_with_diagnostics`, which returns the element together with
//! the [`ProjectionDiagnostics`] (REQ-KRN.CONS.OPS.PROJ-001); [`Construction::evaluate`] is
//! that call without the diagnostics.
//!
//! # Pinned rules
//!
//! - **Directions.** Every input direction (plane normal, line direction, circle normal) is
//!   first normalised by `fid_fit::contract::normalize_direction` (unit length, first
//!   non-zero component positive), so a result depends on the direction only: negating a
//!   supplied direction, or scaling it by a power of two, changes no output bit. Below, `n` is
//!   the target plane's normalised normal, `u` a normalised line direction and `m` the
//!   circle's normalised normal.
//! - **Foot on a plane.** The input's locating point `x` (the point itself, the line's point,
//!   the circle's centre) is dropped onto the plane through `p0`: `s = (x - p0) . n`, foot
//!   `x - s n`.
//! - **Foot on a line.** `t = (x - p) . u`, foot `p + t u`.
//! - **Signed distance.** [`ProjectionDiagnostics::signed_distance_m`] is `s`: the distance
//!   from the input's locating point to the target plane, positive on the side the normalised
//!   normal `n` points to (so it does not change when the supplied normal is negated). For
//!   `point_line` it is `|(x - p) x u|`, the distance from the point to the line, which is
//!   never negative: a line in space has no sides.
//! - **`line_plane`.** `theta = atan2(|u x n|, |u . n|)` in `[0, pi/2]` is the angle between
//!   the line and the plane normal. If `theta <= angular_threshold` the line projects to a
//!   point: `Undefined { reason: projects_to_point }` (REQ-KRN.CONS.OPS.PROJ-002). Otherwise
//!   the result is the line through the foot of the line's point with direction
//!   `n x (u x n)` (which is `u - (u . n) n`, written so that rounding leaves no component
//!   along `n`), normalised. A projected direction too short to normalise (below `2^-1022`,
//!   possible only under a threshold below that) is `projects_to_point` as well.
//! - **`circle_plane`.** `theta = atan2(|m x n|, |m . n|)` in `[0, pi/2]` is the angle between
//!   the circle's plane and the target. If `theta <= angular_threshold` the result is a circle
//!   in the target plane: centre at the foot of the centre, normal `n`, radius unchanged.
//!   Otherwise `phi = atan2(|m . n|, |m x n|)` (the angle left before the circle is edge-on)
//!   goes through [`Condition::check`] with the angular threshold: `phi < angular_threshold`
//!   is `IllConditioned` with measure `angle` (REQ-KRN.CONS.OPS.PROJ-003). Otherwise the
//!   result is an ellipse in the target plane: centre at the foot of the centre, normal `n`,
//!   major-axis direction `n x ((m x n) x n)` normalised, semi-axes `a = r` and
//!   `b = r |m . n|` (with `|m . n|` limited to 1, which its rounding can exceed). `m x n` is
//!   the direction common to both planes, along which nothing is foreshortened. The two outer
//!   products equal it in exact arithmetic and, as for the line, are written so that the
//!   rounding of `m x n` leaves no component along `n`: that rounding is of the order of
//!   `1e-16` in every direction, which is large beside `m x n` itself when the planes are
//!   nearly parallel. The axis therefore lies in the target plane to rounding however small
//!   the angle between the planes; within the plane it stays conditioned by one over that
//!   angle. A minor semi-axis that is not positive (a computed `|m . n|` of exactly zero
//!   under a zero threshold), or a major-axis direction too short to normalise, is
//!   `Undefined { reason: zero_length }`. The parallel test comes first, so for thresholds
//!   above `pi/4`, where the two bands overlap, the result is a circle.
//! - **Thresholds.** The only threshold read is [`ConstructParams::angular_threshold`]
//!   (`line_plane`, `circle_plane`); the point variants read none. `projects_to_point` is
//!   decided against that threshold because the leaf requires it; `Undefined` has no field
//!   for a measured value, so the angle does not travel with that error. A circle whose
//!   computed `|m . n|` is exactly zero lies in the edge-on band of every positive threshold
//!   and is `IllConditioned` with value 0 like the rest of the band; it is `Undefined` only
//!   under a zero threshold, where the contract can build no `IllConditioned`.
//!   REQ-KRN.CONS.OPS.PROJ-003 is followed there, not the contract's rule that `Undefined` is
//!   tested first, so the class of that error depends on the threshold.
//! - **What a threshold can separate.** Both angles are measured between the *normalised*
//!   directions, and normalising rounds a direction by up to `2^-53` rad (1.1e-16).
//!   Directions that are exactly parallel or exactly perpendicular as supplied therefore
//!   measure exactly zero only where the rounding allows it (a negation or a power-of-two
//!   multiple of a direction normalises to the same bits; products with an axis-aligned
//!   direction are exact). In general they measure up to a few `1e-16` rad apart: to first
//!   order, the rounding of the two normalisations and of the cross or dot product bounds
//!   the measured angle by `3.5 * 2^-53` rad (3.9e-16). An angular threshold below that, zero
//!   included, does not single out the exact cases: the outcome follows the computed angle,
//!   and where that angle is rounding noise, so is the direction computed from it within the
//!   target plane (the projected line's direction, the ellipse's major axis). From `1e-15`
//!   rad up, every exactly degenerate input is inside its band.
//! - **Errors.** An input of another kind is `WrongInputKind` with its declared index; an
//!   intermediate or a result that is not finite (coordinates that overflow, or whose
//!   difference does) is `Num`. No element is returned with an error, and an error carries no
//!   diagnostics.
//!
//! # Determinism
//!
//! D0. Every output comes from `+`, `-`, `*`, `/` and the correctly rounded square root in a
//! fixed order (dot products as `(a0 b0 + a1 b1) + a2 b2`, each cross-product component as one
//! difference of two products, lengths by `fid_num::red::norm2`); the `fid_num::f::atan2`
//! values only select a branch or travel in an error. `fixtures/cons/make_proj_fixtures.py`
//! repeats that arithmetic in binary64 without this crate, and the tests compare every output
//! bit with its pins on each platform CI runs (x86-64, ARM64, wasm32).

use fid_fit::contract::{normalize_direction, FitError, FittedFeature, Primitive, V3};
use fid_num::{f as numf, red, NumError};

use crate::contract::{
    Condition, ConstructAlgorithmId, ConstructError, ConstructParams, ConstructedElement, Construction, Declared,
    DependencyDecl, ElementId, ElementRef, InputKind, Inputs, Measure, Role, UndefinedReason,
};

/// Algorithm IDs pinned by `spec/krn/cons/ops/proj/NODE.md`.
pub const ALG_PROJECT_POINT_PLANE: &str = "construct.project.point_plane@1.0.0";
pub const ALG_PROJECT_POINT_LINE: &str = "construct.project.point_line@1.0.0";
pub const ALG_PROJECT_LINE_PLANE: &str = "construct.project.line_plane@1.0.0";
pub const ALG_PROJECT_CIRCLE_PLANE: &str = "construct.project.circle_plane@1.0.0";

/// Role of a projected point (first input of the point variants).
pub const ROLE_POINT: &str = "point";
/// Role of a line: the projected element of `line_plane`, the target of `point_line`.
pub const ROLE_LINE: &str = "line";
/// Role of the projected circle (first input of `circle_plane`).
pub const ROLE_CIRCLE: &str = "circle";
/// Role of the target plane (second input of the plane variants).
pub const ROLE_PLANE: &str = "plane";

/// What a projection measured besides its element (REQ-KRN.CONS.OPS.PROJ-001).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectionDiagnostics {
    /// Signed distance from the input's locating point (the point, the line's point, the
    /// circle's centre) to the target, in metres. For a plane it is positive on the side the
    /// plane's normalised normal points to; for a line it is the distance to the line and
    /// never negative. A zero is `+0.0`.
    pub signed_distance_m: f64,
}

// ------------------------------------------------------------------ pure KNP-1 vector helpers

fn check_fin(op: &'static str, x: f64) -> Result<f64, ConstructError> {
    if x.is_nan() {
        return Err(NumError::NotANumber { op, index: None }.into());
    }
    if x.is_infinite() {
        return Err(NumError::Infinite { op, index: None }.into());
    }
    // `+ 0.0` turns a `-0.0` into `+0.0` and leaves every other value unchanged.
    Ok(x + 0.0)
}

fn check_v3(op: &'static str, v: V3) -> Result<V3, ConstructError> {
    Ok([check_fin(op, v[0])?, check_fin(op, v[1])?, check_fin(op, v[2])?])
}

fn add3(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub3(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale3(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot3(a: V3, b: V3) -> f64 {
    ((a[0] * b[0]) + (a[1] * b[1])) + (a[2] * b[2])
}

fn cross3(a: V3, b: V3) -> V3 {
    [(a[1] * b[2]) - (a[2] * b[1]), (a[2] * b[0]) - (a[0] * b[2]), (a[0] * b[1]) - (a[1] * b[0])]
}

/// Euclidean length by `fid_num::red::norm2`: scaled by a power of two, so it neither
/// overflows for long vectors nor loses a short one (a cross product of two unit vectors is
/// zero only if every component is).
fn norm3(a: V3) -> Result<f64, ConstructError> {
    Ok(red::norm2(&a)?)
}

/// `normalize_direction`, with a direction that has no length reported as `zero`. The `Num`
/// arm is defensive: every direction that reaches this function is a supplied one, which
/// `Inputs::bind` has already validated by normalising it, or is built from cross products
/// of unit vectors, and neither has a component or a length that is not finite.
fn unit_or(d: V3, zero: UndefinedReason) -> Result<V3, ConstructError> {
    normalize_direction(d).map_err(|e| match e {
        FitError::Num(num) => ConstructError::Num(num),
        _ => ConstructError::Undefined { reason: zero },
    })
}

/// A supplied direction in canonical form (unit length, sign-normalised).
fn canonical_dir(d: V3) -> Result<V3, ConstructError> {
    unit_or(d, UndefinedReason::ZeroLength)
}

/// `(sin, cos)` of the angle in `[0, pi/2]` between two unit directions taken as lines:
/// `(|a x b|, |a . b|)`, with the cross product they were measured from. Rounding can leave
/// `|a . b|` one unit in the last place above 1; it is limited to 1.
fn sin_cos_between(a: V3, b: V3) -> Result<(f64, f64, V3), ConstructError> {
    let cr = cross3(a, b);
    let sin = norm3(cr)?;
    let cos = numf::total_min(dot3(a, b).abs(), 1.0)?;
    Ok((sin, cos, cr))
}

/// Drops `x` onto the plane through `p0` with normalised normal `n`: the foot `x - s n` and
/// the signed distance `s = (x - p0) . n`.
fn foot_on_plane(op: &'static str, x: V3, p0: V3, n: V3) -> Result<(V3, f64), ConstructError> {
    let s = check_fin(op, dot3(sub3(x, p0), n))?;
    let foot = check_v3(op, sub3(x, scale3(n, s)))?;
    Ok((foot, s))
}

fn make_pair_declared(
    alg: &'static str,
    source: (ElementId, &'static str),
    target: (ElementId, &'static str),
) -> Result<(Declared, ElementRef, ElementRef), ConstructError> {
    let alg_id = ConstructAlgorithmId::parse(alg)?;
    let r1 = ElementRef::new(source.0, Role::new(source.1)?);
    let r2 = ElementRef::new(target.0, Role::new(target.1)?);
    let decl = Declared::new(alg_id, &[r1, r2])?;
    Ok((decl, r1, r2))
}

/// The error for a feature of another primitive than `expected`. Defensive: the three readers
/// below call it from the arm their `match` needs for the other primitives, which is not
/// reached, because [`Inputs::feature`] has already refused every kind but the expected one.
fn wrong_kind(inputs: &Inputs<'_>, r: &ElementRef, expected: Primitive, got: &FittedFeature) -> ConstructError {
    match inputs.get(r) {
        Ok((index, _)) => ConstructError::WrongInputKind {
            index,
            expected: InputKind::Feature(expected),
            got: InputKind::Feature(got.primitive()),
        },
        Err(e) => e,
    }
}

/// The plane declared as `r`: its point and its supplied normal.
fn read_plane(inputs: &Inputs<'_>, r: &ElementRef) -> Result<(V3, V3), ConstructError> {
    match inputs.feature(r, InputKind::Feature(Primitive::Plane))? {
        FittedFeature::Plane { p, n } => Ok((*p, *n)),
        other => Err(wrong_kind(inputs, r, Primitive::Plane, other)),
    }
}

/// The 3D line declared as `r`: its point and its supplied direction.
fn read_line(inputs: &Inputs<'_>, r: &ElementRef) -> Result<(V3, V3), ConstructError> {
    match inputs.feature(r, InputKind::Feature(Primitive::Line3))? {
        FittedFeature::Line3 { p, d } => Ok((*p, *d)),
        other => Err(wrong_kind(inputs, r, Primitive::Line3, other)),
    }
}

/// The 3D circle declared as `r`: its centre, its supplied normal and its radius.
fn read_circle(inputs: &Inputs<'_>, r: &ElementRef) -> Result<(V3, V3, f64), ConstructError> {
    match inputs.feature(r, InputKind::Feature(Primitive::Circle3))? {
        FittedFeature::Circle3 { c, n, r: radius } => Ok((*c, *n, *radius)),
        other => Err(wrong_kind(inputs, r, Primitive::Circle3, other)),
    }
}

// ------------------------------------------------------------------ 1. ProjectPointPlane

/// Orthogonal projection of a point onto a plane (`construct.project.point_plane@1.0.0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPointPlane {
    declared: Declared,
    point: ElementRef,
    plane: ElementRef,
}

impl ProjectPointPlane {
    /// Projects the element `point` (role `point`) onto the element `plane` (role `plane`).
    pub fn new(point: ElementId, plane: ElementId) -> Result<Self, ConstructError> {
        let (declared, r1, r2) = make_pair_declared(ALG_PROJECT_POINT_PLANE, (point, ROLE_POINT), (plane, ROLE_PLANE))?;
        Ok(Self { declared, point: r1, plane: r2 })
    }

    /// Evaluates the projected point and the signed distance from the point to the plane
    /// (REQ-KRN.CONS.OPS.PROJ-001).
    pub fn evaluate_with_diagnostics(
        &self,
        inputs: &Inputs<'_>,
        _params: &ConstructParams,
    ) -> Result<(ConstructedElement, ProjectionDiagnostics), ConstructError> {
        const OP: &str = "construct.project.point_plane";
        let x = inputs.point(&self.point)?;
        let (p0, n) = read_plane(inputs, &self.plane)?;
        let n = canonical_dir(n)?;
        let (c, s) = foot_on_plane(OP, x, p0, n)?;
        let elem = ConstructedElement::feature(&FittedFeature::Point { c })?;
        Ok((elem, ProjectionDiagnostics { signed_distance_m: s }))
    }
}

impl Construction for ProjectPointPlane {
    fn declare(&self, params: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, params)
    }

    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        self.evaluate_with_diagnostics(inputs, params).map(|(e, _)| e)
    }
}

// ------------------------------------------------------------------ 2. ProjectPointLine

/// Orthogonal projection of a point onto a 3D line (`construct.project.point_line@1.0.0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPointLine {
    declared: Declared,
    point: ElementRef,
    line: ElementRef,
}

impl ProjectPointLine {
    /// Projects the element `point` (role `point`) onto the element `line` (role `line`).
    pub fn new(point: ElementId, line: ElementId) -> Result<Self, ConstructError> {
        let (declared, r1, r2) = make_pair_declared(ALG_PROJECT_POINT_LINE, (point, ROLE_POINT), (line, ROLE_LINE))?;
        Ok(Self { declared, point: r1, line: r2 })
    }

    /// Evaluates the foot of the perpendicular and the (never negative) distance from the
    /// point to the line (REQ-KRN.CONS.OPS.PROJ-001).
    pub fn evaluate_with_diagnostics(
        &self,
        inputs: &Inputs<'_>,
        _params: &ConstructParams,
    ) -> Result<(ConstructedElement, ProjectionDiagnostics), ConstructError> {
        const OP: &str = "construct.project.point_line";
        let x = inputs.point(&self.point)?;
        let (p, d) = read_line(inputs, &self.line)?;
        let u = canonical_dir(d)?;
        let w = sub3(x, p);
        let t = dot3(w, u);
        let c = check_v3(OP, add3(p, scale3(u, t)))?;
        // The check is defensive: a length from `norm3` is finite and never a negative zero.
        let dist = check_fin(OP, norm3(cross3(w, u))?)?;
        let elem = ConstructedElement::feature(&FittedFeature::Point { c })?;
        Ok((elem, ProjectionDiagnostics { signed_distance_m: dist }))
    }
}

impl Construction for ProjectPointLine {
    fn declare(&self, params: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, params)
    }

    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        self.evaluate_with_diagnostics(inputs, params).map(|(e, _)| e)
    }
}

// ------------------------------------------------------------------ 3. ProjectLinePlane

/// Orthogonal projection of a 3D line onto a plane (`construct.project.line_plane@1.0.0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectLinePlane {
    declared: Declared,
    line: ElementRef,
    plane: ElementRef,
}

impl ProjectLinePlane {
    /// Projects the element `line` (role `line`) onto the element `plane` (role `plane`).
    pub fn new(line: ElementId, plane: ElementId) -> Result<Self, ConstructError> {
        let (declared, r1, r2) = make_pair_declared(ALG_PROJECT_LINE_PLANE, (line, ROLE_LINE), (plane, ROLE_PLANE))?;
        Ok(Self { declared, line: r1, plane: r2 })
    }

    /// Evaluates the projected line and the signed distance from the line's point to the plane
    /// (REQ-KRN.CONS.OPS.PROJ-001). A line perpendicular to the plane within the angular
    /// threshold is `Undefined { reason: projects_to_point }` (REQ-KRN.CONS.OPS.PROJ-002).
    pub fn evaluate_with_diagnostics(
        &self,
        inputs: &Inputs<'_>,
        params: &ConstructParams,
    ) -> Result<(ConstructedElement, ProjectionDiagnostics), ConstructError> {
        const OP: &str = "construct.project.line_plane";
        let (p, d) = read_line(inputs, &self.line)?;
        let (p0, n) = read_plane(inputs, &self.plane)?;
        let u = canonical_dir(d)?;
        let n = canonical_dir(n)?;

        let (sin_t, cos_t, cr) = sin_cos_between(u, n)?;
        let theta = numf::atan2(sin_t, cos_t)?;
        if theta <= params.angular_threshold() {
            return Err(ConstructError::Undefined { reason: UndefinedReason::ProjectsToPoint });
        }
        // n x (u x n) = u - (u . n) n: the part of the direction that lies in the plane.
        let d_proj = unit_or(cross3(n, cr), UndefinedReason::ProjectsToPoint)?;
        let (p_proj, s) = foot_on_plane(OP, p, p0, n)?;
        let elem = ConstructedElement::feature(&FittedFeature::Line3 { p: p_proj, d: d_proj })?;
        Ok((elem, ProjectionDiagnostics { signed_distance_m: s }))
    }
}

impl Construction for ProjectLinePlane {
    fn declare(&self, params: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, params)
    }

    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        self.evaluate_with_diagnostics(inputs, params).map(|(e, _)| e)
    }
}

// ------------------------------------------------------------------ 4. ProjectCirclePlane

/// Orthogonal projection of a 3D circle onto a plane (`construct.project.circle_plane@1.0.0`):
/// a circle when the two planes are parallel within the angular threshold, an ellipse
/// otherwise (REQ-KRN.CONS.OPS.PROJ-003).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectCirclePlane {
    declared: Declared,
    circle: ElementRef,
    plane: ElementRef,
}

impl ProjectCirclePlane {
    /// Projects the element `circle` (role `circle`) onto the element `plane` (role `plane`).
    pub fn new(circle: ElementId, plane: ElementId) -> Result<Self, ConstructError> {
        let (declared, r1, r2) =
            make_pair_declared(ALG_PROJECT_CIRCLE_PLANE, (circle, ROLE_CIRCLE), (plane, ROLE_PLANE))?;
        Ok(Self { declared, circle: r1, plane: r2 })
    }

    /// Evaluates the projected circle or ellipse and the signed distance from the circle's
    /// centre to the plane (REQ-KRN.CONS.OPS.PROJ-001). A circle edge-on to the plane within
    /// the angular threshold is `IllConditioned` with measure `angle`
    /// (REQ-KRN.CONS.OPS.PROJ-003).
    pub fn evaluate_with_diagnostics(
        &self,
        inputs: &Inputs<'_>,
        params: &ConstructParams,
    ) -> Result<(ConstructedElement, ProjectionDiagnostics), ConstructError> {
        const OP: &str = "construct.project.circle_plane";
        let (c, m, r) = read_circle(inputs, &self.circle)?;
        let (p0, n) = read_plane(inputs, &self.plane)?;
        let m = canonical_dir(m)?;
        let n = canonical_dir(n)?;

        let (sin_t, cos_t, cr) = sin_cos_between(m, n)?;
        let theta = numf::atan2(sin_t, cos_t)?;
        if theta <= params.angular_threshold() {
            let (centre, s) = foot_on_plane(OP, c, p0, n)?;
            let elem = ConstructedElement::feature(&FittedFeature::Circle3 { c: centre, n, r })?;
            return Ok((elem, ProjectionDiagnostics { signed_distance_m: s }));
        }

        // The angle left before the circle is seen edge-on, where its projection is a segment.
        let from_edge_on = numf::atan2(cos_t, sin_t)?;
        Condition::check(Measure::Angle, from_edge_on, params.angular_threshold())?;
        // The check is defensive: the radius is positive and finite and `cos_t` is in `[+0, 1]`.
        let b = check_fin(OP, r * cos_t)?;
        if b <= 0.0 {
            return Err(ConstructError::Undefined { reason: UndefinedReason::ZeroLength });
        }
        // n x ((m x n) x n) is m x n in exact arithmetic. Computed, `cr` carries a rounding
        // error of the order of 1e-16 in every direction, the plane's normal included, which
        // is large beside `cr` itself when the planes are nearly parallel; the two outer
        // products leave that error no component along n.
        let d = unit_or(cross3(n, cross3(cr, n)), UndefinedReason::ZeroLength)?;
        let (centre, s) = foot_on_plane(OP, c, p0, n)?;
        let elem = ConstructedElement::feature(&FittedFeature::Ellipse { c: centre, n, d, a: r, b })?;
        Ok((elem, ProjectionDiagnostics { signed_distance_m: s }))
    }
}

impl Construction for ProjectCirclePlane {
    fn declare(&self, params: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, params)
    }

    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        self.evaluate_with_diagnostics(inputs, params).map(|(e, _)| e)
    }
}
