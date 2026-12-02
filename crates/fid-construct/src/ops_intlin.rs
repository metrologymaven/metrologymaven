//! Intersections of points, lines and planes (spec node `KRN.CONS.OPS.INTLIN`).
//!
//! Pure Rust, `f64`, single-threaded, no I/O, no `unsafe`, KNP-1 compliant (angles via
//! `fid_num::f`, norms via `fid_num::red`, the 3 x 3 solve via `fid_num::la`, no FMA, no
//! `f64::min`/`max`, no `HashMap`/`HashSet`, zero panics).
//!
//! Variants implementing [`Construction`]:
//! - [`IntersectLineLine`] — `construct.intersect.line_line@1.0.0` (two 3D lines or two 2D
//!   lines; optional `rule`: `common_perpendicular_midpoint` | `strict`)
//! - [`IntersectLinePlane`] — `construct.intersect.line_plane@1.0.0` (result point)
//! - [`IntersectPlanePlane`] — `construct.intersect.plane_plane@1.0.0` (result line)
//! - [`IntersectPlane3`] — `construct.intersect.plane3@1.0.0` (result point)
//!
//! Each variant also offers `evaluate_with_diagnostics`, which returns the element together
//! with [`IntersectDiagnostics`] (the measured condition angle and, for two lines, the skew
//! distance, REQ-002).
//!
//! # Pinned rules
//!
//! Every input direction and normal `d` is used in two forms:
//!
//! - `u` (for a normal also written `n`): unit length and sign-normalised with
//!   `fid_fit::contract::normalize_direction`. Every measured angle and every result is
//!   computed from these unit vectors.
//! - `r`: `d` as supplied, multiplied by the power of two `2^-e` that brings its largest
//!   magnitude `m` into `[1, 2)` (`2^e <= m < 2^(e + 1)`, the exponent rule of
//!   `fid_num::red::norm2`; two normal factors when `2^-e` is not a normal number). The
//!   multiplication is exact, except that a component more than `2^1022` times smaller than
//!   `m` can round. `r` is used only by the exact tests below; it keeps their products inside
//!   the binary64 range whatever the length of `d`.
//!
//! Flipping the sign of an input direction or normal, or rescaling it exactly by a power of
//! two, changes no output bit. Below, `a . b` is `(a0*b0 + a1*b1) + a2*b2`, `a x b` the
//! component-wise cross product (one product pair and one subtraction per component) and `|v|`
//! is `fid_num::red::norm2`, which is zero exactly when every component is zero.
//!
//! **Undefined, then ill-conditioned.** Exact tests come first and return
//! [`ConstructError::Undefined`]; then the measured angle is checked with
//! `Condition::check(Measure::Angle, angle, params.angular_threshold())`, which returns
//! [`ConstructError::IllConditioned`] when `angle < threshold` (REQ-003). No element is
//! returned with either error.
//!
//! Each exact test is made on the vectors as supplied (`r`) and on the unit vectors (`u`),
//! and the input is undefined when either form gives an exact zero:
//!
//! - On `r`, because the unit vectors of two exactly parallel inputs of different lengths
//!   are rounded separately and need not be parallel. If two directions or normals are
//!   exactly parallel, the two products in every component of `r1 x r2` are the same real
//!   number and so round to the same binary64 value: the cross product is exactly zero, and
//!   every exactly parallel pair is found, whatever the lengths. The other tests on `r` (a
//!   dot product, a triple product, and the coincidence tests, which also use the rounded
//!   difference `w` of two points) are sums of rounded products: they are exact where those
//!   products and sums are exact in binary64 (for example components that are small integers
//!   or have few significant bits), and not otherwise.
//! - On `u`, because the result is computed from the unit vectors and a zero there would be a
//!   division by zero.
//!
//! **Limit of the exact tests.** An exactly degenerate input whose products are not exact can
//! pass both forms unnoticed. Its measured angle is then of rounding size (about 1e-16 rad),
//! so under any angular threshold above that it is `IllConditioned` and not `Undefined`, and
//! under a zero threshold an element far from the inputs can be returned. In the other
//! direction, an input within about 1e-16 rad of a degenerate one can give an exact zero and
//! be reported `Undefined`. Deciding every binary64 input exactly needs exact predicates
//! (`KRN.NUM.PRED`), which this module does not use.
//!
//! - **Two lines** (`p1 + s u1`, `p2 + t u2`; `w = p2 - p1`, `l = u1 x u2`, `sin = |l|`):
//!   `r1 x r2` exactly zero, or `sin == 0`, is `Undefined(coincident)` when `w x r1` is
//!   exactly zero, else `Undefined(parallel)`. The angle is `atan2(sin, |u1 . u2|)`, in
//!   `(0, pi/2]`. With `lh = l / sin`, the skew distance is `|w . lh|`; rule `strict` returns
//!   `Undefined(skew)` when it is above `params.distance_threshold()` (strictly; this
//!   threshold-dependent refusal is asked for by REQ-002 and is tested after the angle).
//!   Otherwise `s = ((w x u2) . lh) / sin`, `t = ((w x u1) . lh) / sin` (the solution of the
//!   2 x 2 normal equations of the closest points, with their determinant written as
//!   `|u1 x u2|^2`), and the result is the midpoint `((p1 + s u1) + (p2 + t u2)) * 0.5` of
//!   the common perpendicular. Two 2D lines are the 3D lines in the plane `z = 0` of their
//!   frame: the result is the point `(x, y, +0.0)` and the skew distance is exactly `+0.0`.
//! - **Line and plane** (line `p + t u`, plane through `q` with normal `n`; `rd`, `rn` the
//!   line direction and the normal as supplied): `rn . rd == 0`, or `n . u == 0`, is
//!   `Undefined(parallel)`, whether or not the line lies in the plane. The angle between line
//!   and plane is `atan2(|n . u|, |n x u|)`. The result is `p + t u` with
//!   `t = (n . (q - p)) / (n . u)`.
//! - **Two planes** (through `p1`, `p2` with normals `u1`, `u2`; `w`, `l`, `sin`, `lh` as
//!   for two lines): `r1 x r2` exactly zero, or `sin == 0`, is `Undefined(coincident)` when
//!   `r1 . w` is exactly zero, else `Undefined(parallel)`. The angle is
//!   `atan2(sin, |u1 . u2|)`. The line direction is `lh` (sign-normalised in the result). Its
//!   point is the point of the line nearest the origin (the minimum-norm solution of the two
//!   plane equations), computed from the first plane's point so that accuracy does not
//!   degrade far from the origin: `xa = p1 + ((u2 . w) / sin) (lh x u1)`, then
//!   `xa - (xa . lh) lh`.
//! - **Three planes** (`cij = ui x uj`, `sij = |cij|`, `det = u1 . c23`): the pairs are
//!   tested in the order 12, 13, 23, and the first pair with `ri x rj` exactly zero or
//!   `sij == 0` is `Undefined(coincident)` when `ri . (pj - pi)` is exactly zero, else
//!   `Undefined(parallel)`. Then `r1 . (r2 x r3) == 0`, or `det == 0`, is
//!   `Undefined(parallel)` (the line of two planes is parallel to the third). Then the three
//!   pairwise angles `atan2(sij, |ui . uj|)` are checked in the same order, and then the
//!   angle `asin(min(|det| / max sij, 1))`, which is the smallest angle between the line of
//!   two of the planes and the remaining plane: three planes whose normals are nearly
//!   coplanar have no stable common point although no two of them are nearly parallel. The
//!   quotient is limited to 1 because rounding can put it one unit in the last place above
//!   (three mutually perpendicular planes). Near `pi/2` this arcsine turns one unit in the
//!   last place of the quotient into about 1.5e-8 rad, so the reported angle of three nearly
//!   perpendicular planes can be a few 1e-8 rad below the exact one (2.6e-8 rad at most in
//!   fixture `plane3_perp.tsv`); small angles, which are what the threshold decides, are
//!   accurate to rounding. The point is `p1 + y`, where `y` solves
//!   `[u1; u2; u3] y = (0, u2 . (p2 - p1), u3 . (p3 - p1))` with `fid_num::la::lstsq`
//!   (Householder QR with column pivoting) under a relative tolerance of zero, so no hidden
//!   threshold decides rank. A factor that is exactly singular in binary64 is
//!   `Undefined(parallel)`. This refusal follows the angle checks (the factor is formed only
//!   when they pass), so the same planes are `IllConditioned` under any angular threshold
//!   above their smallest measured angle, which is of rounding size when no two of the planes
//!   are nearly parallel (below 1e-15 rad in fixture `plane3_flat.tsv`).
//!
//! A result or an intermediate value that is not finite (overflow) is
//! [`ConstructError::Num`], even where the exact result is representable (for two lines that
//! meet beyond half of `f64::MAX`, the sum of the two closest points overflows before it is
//! halved), and so is any other refusal of `fid_num` (for three planes, `lstsq` refuses a
//! right-hand side whose largest magnitude is subnormal).

use fid_fit::contract::{normalize_direction, FittedFeature, Primitive, V3};
use fid_num::la::{lstsq, LaError, Mat};
use fid_num::{f as numf, red, NumError};

use crate::contract::{
    Condition, ConstructAlgorithmId, ConstructError, ConstructParams, ConstructedElement, Construction, Declared,
    DependencyDecl, ElementId, ElementRef, InputKind, Inputs, Measure, QuantityKind, Role, UndefinedReason,
};

/// Algorithm IDs pinned by `spec/krn/cons/ops/intlin/NODE.md`.
pub const ALG_INTERSECT_LINE_LINE: &str = "construct.intersect.line_line@1.0.0";
pub const ALG_INTERSECT_LINE_PLANE: &str = "construct.intersect.line_plane@1.0.0";
pub const ALG_INTERSECT_PLANE_PLANE: &str = "construct.intersect.plane_plane@1.0.0";
pub const ALG_INTERSECT_PLANE3: &str = "construct.intersect.plane3@1.0.0";

/// Named `ConstructParams` count key selecting the line-line rule
/// (`0` = `common_perpendicular_midpoint`, `1` = `strict`). When absent, the rule is
/// `common_perpendicular_midpoint`.
pub const PARAM_RULE: &str = "rule";
/// `rule` value selecting the midpoint of the common perpendicular (`0.0`).
pub const RULE_COMMON_PERPENDICULAR_MIDPOINT: f64 = 0.0;
/// `rule` value selecting the strict rule (`1.0`).
pub const RULE_STRICT: f64 = 1.0;

const ROLE_FIRST: &str = "first";
const ROLE_SECOND: &str = "second";
const ROLE_THIRD: &str = "third";
const ROLE_LINE: &str = "line";
const ROLE_PLANE: &str = "plane";

const OP_LINE_LINE: &str = "construct.intersect.line_line";
const OP_LINE_PLANE: &str = "construct.intersect.line_plane";
const OP_PLANE_PLANE: &str = "construct.intersect.plane_plane";
const OP_PLANE3: &str = "construct.intersect.plane3";

/// What `construct.intersect.line_line` does with two skew 3D lines (REQ-KRN.CONS.OPS.INTLIN-002).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineLineRule {
    /// The midpoint of the common perpendicular, whatever the skew distance (the default).
    CommonPerpendicularMidpoint,
    /// `Undefined(skew)` when the skew distance is above the distance threshold; the same
    /// midpoint otherwise.
    Strict,
}

impl LineLineRule {
    /// Wire count encoding for `ConstructParams::with(PARAM_RULE, QuantityKind::Count, ...)`.
    pub const fn as_param(self) -> f64 {
        match self {
            LineLineRule::CommonPerpendicularMidpoint => RULE_COMMON_PERPENDICULAR_MIDPOINT,
            LineLineRule::Strict => RULE_STRICT,
        }
    }

    /// The rule name used in the spec (`common_perpendicular_midpoint`, `strict`).
    pub const fn as_str(self) -> &'static str {
        match self {
            LineLineRule::CommonPerpendicularMidpoint => "common_perpendicular_midpoint",
            LineLineRule::Strict => "strict",
        }
    }

    /// Reads `rule`. Absent: the default. Present with a kind other than `count`, or a value
    /// other than `0` or `1`: [`ConstructError::InvalidParams`] (a mistyped rule must not
    /// silently select the default).
    fn from_params(params: &ConstructParams) -> Result<Self, ConstructError> {
        let mut found = None;
        for (name, kind, value) in params.values() {
            if name == PARAM_RULE {
                if kind != QuantityKind::Count {
                    return Err(ConstructError::InvalidParams { field: PARAM_RULE });
                }
                found = Some(value);
            }
        }
        match found {
            None => Ok(LineLineRule::CommonPerpendicularMidpoint),
            Some(v) if v == RULE_COMMON_PERPENDICULAR_MIDPOINT => Ok(LineLineRule::CommonPerpendicularMidpoint),
            Some(v) if v == RULE_STRICT => Ok(LineLineRule::Strict),
            Some(_) => Err(ConstructError::InvalidParams { field: PARAM_RULE }),
        }
    }
}

/// What a successful intersection measured (the result diagnostics of REQ-002). Both values
/// are finite and never `-0.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IntersectDiagnostics {
    /// The condition angle in radians, in `(0, pi/2]`: the angle between the two lines, the
    /// line and the plane or the two planes; for three planes the smallest of the three
    /// pairwise angles and the angle between the line of two planes and the third (which
    /// near `pi/2` is accurate to a few 1e-8 rad only, module documentation). It is the
    /// value that was compared with the angular threshold.
    pub angle_rad: f64,
    /// The distance between the two lines in metres (`line_line` only; exactly `0.0` for
    /// two 2D lines and for the other variants).
    pub skew_distance_m: f64,
}

// ------------------------------------------------------------------ pure KNP-1 vector helpers

fn check_fin(op: &'static str, x: f64) -> Result<f64, ConstructError> {
    if x.is_nan() {
        return Err(NumError::NotANumber { op, index: None }.into());
    }
    if x.is_infinite() {
        return Err(NumError::Infinite { op, index: None }.into());
    }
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

fn div3(a: V3, s: f64) -> V3 {
    [a[0] / s, a[1] / s, a[2] / s]
}

fn dot3(a: V3, b: V3) -> f64 {
    ((a[0] * b[0]) + (a[1] * b[1])) + (a[2] * b[2])
}

fn cross3(a: V3, b: V3) -> V3 {
    [(a[1] * b[2]) - (a[2] * b[1]), (a[2] * b[0]) - (a[0] * b[2]), (a[0] * b[1]) - (a[1] * b[0])]
}

fn is_zero3(a: V3) -> bool {
    a[0] == 0.0 && a[1] == 0.0 && a[2] == 0.0
}

fn canonical_dir(d: V3) -> Result<V3, ConstructError> {
    normalize_direction(d).map_err(|_| ConstructError::Undefined { reason: UndefinedReason::ZeroLength })
}

/// `2^k` for `k` in `[-1022, 1023]`: a normal number, exact.
fn pow2(k: i32) -> f64 {
    f64::from_bits(((k + 1023) as u64) << 52)
}

/// The vector `d` as supplied, multiplied by the power of two `2^-e` that brings its largest
/// magnitude `m` into `[1, 2)`, where `2^e <= m < 2^(e + 1)` (subnormal `m` included): the
/// exponent rule of `fid_num::red::norm2`, in two normal factors when `2^-e` is not a normal
/// number. Scaling up is exact; scaling down rounds a component only if it lands below
/// `2^-1022`. A vector of zeros is returned unchanged. `d` is finite (the caller has
/// normalised it with [`canonical_dir`] first).
fn pow2_scaled(d: V3) -> V3 {
    let mut m = 0.0_f64;
    for x in d {
        if x.abs() > m {
            m = x.abs();
        }
    }
    if m == 0.0 {
        return d;
    }
    let bits = m.to_bits();
    let biased = ((bits >> 52) & 0x7FF) as i32;
    let e = if biased == 0 { 63 - bits.leading_zeros() as i32 - 1074 } else { biased - 1023 };
    let (f1, f2) = if e > 1022 {
        (pow2(-1022), pow2(1022 - e))
    } else if e >= -1022 {
        (pow2(-e), 1.0)
    } else {
        (pow2(1022), pow2(-e - 1022))
    };
    [d[0] * f1 * f2, d[1] * f1 * f2, d[2] * f1 * f2]
}

/// The two forms of an input direction or normal (module documentation): the unit,
/// sign-normalised vector `u` that angles and results are computed from, and the vector as
/// supplied, scaled by a power of two, `r`, that the exact tests also use.
fn dir_forms(d: V3) -> Result<(V3, V3), ConstructError> {
    let u = canonical_dir(d)?;
    Ok((u, pow2_scaled(d)))
}

fn undefined(reason: UndefinedReason) -> ConstructError {
    ConstructError::Undefined { reason }
}

/// The cross product of two unit vectors, its norm (the sine of their angle; zero exactly when
/// the cross product is) and `|u1 . u2|` (the cosine of their unoriented angle).
fn sin_cos(u1: V3, u2: V3) -> Result<(V3, f64, f64), ConstructError> {
    let l = cross3(u1, u2);
    let sin = red::norm2(&l)?;
    Ok((l, sin, dot3(u1, u2).abs()))
}

/// `atan2(sin, cos)`, checked against the angular threshold (REQ-KRN.CONS.OPS.INTLIN-003).
fn checked_angle(sin: f64, cos: f64, params: &ConstructParams) -> Result<f64, ConstructError> {
    let angle = numf::atan2(sin, cos)?;
    Condition::check(Measure::Angle, angle, params.angular_threshold())?;
    Ok(angle + 0.0)
}

fn make_declared(alg: &'static str, refs: &[ElementRef]) -> Result<Declared, ConstructError> {
    Declared::new(ConstructAlgorithmId::parse(alg)?, refs)
}

fn req_role(id: ElementId, role: &'static str) -> Result<ElementRef, ConstructError> {
    Ok(ElementRef::new(id, Role::new(role)?))
}

fn wrong_kind(index: usize, expected: Primitive, got: &FittedFeature) -> ConstructError {
    ConstructError::WrongInputKind {
        index,
        expected: InputKind::Feature(expected),
        got: InputKind::Feature(got.primitive()),
    }
}

fn read_line3(inputs: &Inputs<'_>, r: &ElementRef, index: usize) -> Result<(V3, V3), ConstructError> {
    match inputs.feature(r, InputKind::Feature(Primitive::Line3))? {
        FittedFeature::Line3 { p, d } => Ok((*p, *d)),
        other => Err(wrong_kind(index, Primitive::Line3, other)),
    }
}

fn read_plane(inputs: &Inputs<'_>, r: &ElementRef, index: usize) -> Result<(V3, V3), ConstructError> {
    match inputs.feature(r, InputKind::Feature(Primitive::Plane))? {
        FittedFeature::Plane { p, n } => Ok((*p, *n)),
        other => Err(wrong_kind(index, Primitive::Plane, other)),
    }
}

// ------------------------------------------------------------------ 1. IntersectLineLine

/// Intersection of two lines (`construct.intersect.line_line@1.0.0`): two 3D lines, or two 2D
/// lines of one frame. Skew 3D lines give the midpoint of their common perpendicular, or
/// `Undefined(skew)` under rule `strict` (module documentation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntersectLineLine {
    declared: Declared,
    first: ElementRef,
    second: ElementRef,
}

impl IntersectLineLine {
    /// Declares the two lines, roles `first` and `second`: both 3D lines or both 2D lines.
    pub fn new(first: ElementId, second: ElementId) -> Result<Self, ConstructError> {
        let r1 = req_role(first, ROLE_FIRST)?;
        let r2 = req_role(second, ROLE_SECOND)?;
        Ok(Self { declared: make_declared(ALG_INTERSECT_LINE_LINE, &[r1, r2])?, first: r1, second: r2 })
    }

    /// Evaluates the intersection point and returns the measured angle and skew distance
    /// (REQ-KRN.CONS.OPS.INTLIN-002).
    pub fn evaluate_with_diagnostics(
        &self,
        inputs: &Inputs<'_>,
        params: &ConstructParams,
    ) -> Result<(ConstructedElement, IntersectDiagnostics), ConstructError> {
        let rule = LineLineRule::from_params(params)?;
        let f1 = inputs.feature(&self.first, InputKind::AnyFeature)?;
        let f2 = inputs.feature(&self.second, InputKind::AnyFeature)?;
        // A 2D line is the 3D line in the plane z = 0 of its frame.
        let (p1, d1, p2, d2) = match (f1, f2) {
            (FittedFeature::Line3 { p: p1, d: d1 }, FittedFeature::Line3 { p: p2, d: d2 }) => (*p1, *d1, *p2, *d2),
            (FittedFeature::Line2 { p: p1, d: d1 }, FittedFeature::Line2 { p: p2, d: d2 }) => {
                ([p1[0], p1[1], 0.0], [d1[0], d1[1], 0.0], [p2[0], p2[1], 0.0], [d2[0], d2[1], 0.0])
            }
            (FittedFeature::Line3 { .. }, other) => return Err(wrong_kind(1, Primitive::Line3, other)),
            (FittedFeature::Line2 { .. }, other) => return Err(wrong_kind(1, Primitive::Line2, other)),
            (other, _) => return Err(wrong_kind(0, Primitive::Line3, other)),
        };

        let (u1, r1) = dir_forms(d1)?;
        let (u2, r2) = dir_forms(d2)?;
        let (l, sin, cos) = sin_cos(u1, u2)?;
        let w = sub3(p2, p1);
        // Exactly parallel as supplied, or parallel once the unit vectors are rounded.
        if is_zero3(cross3(r1, r2)) || sin == 0.0 {
            let reason = if is_zero3(cross3(w, r1)) { UndefinedReason::Coincident } else { UndefinedReason::Parallel };
            return Err(undefined(reason));
        }
        let angle = checked_angle(sin, cos, params)?;

        let lh = div3(l, sin);
        let skew = check_fin(OP_LINE_LINE, dot3(w, lh).abs())?;
        if rule == LineLineRule::Strict && skew > params.distance_threshold() {
            return Err(undefined(UndefinedReason::Skew));
        }
        let s = dot3(cross3(w, u2), lh) / sin;
        let t = dot3(cross3(w, u1), lh) / sin;
        let q1 = add3(p1, scale3(u1, s));
        let q2 = add3(p2, scale3(u2, t));
        let c = check_v3(OP_LINE_LINE, scale3(add3(q1, q2), 0.5))?;
        let elem = ConstructedElement::feature(&FittedFeature::Point { c })?;
        Ok((elem, IntersectDiagnostics { angle_rad: angle, skew_distance_m: skew }))
    }
}

impl Construction for IntersectLineLine {
    fn declare(&self, params: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, params)
    }

    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        self.evaluate_with_diagnostics(inputs, params).map(|(e, _)| e)
    }
}

// ------------------------------------------------------------------ 2. IntersectLinePlane

/// Intersection point of a 3D line and a plane (`construct.intersect.line_plane@1.0.0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntersectLinePlane {
    declared: Declared,
    line: ElementRef,
    plane: ElementRef,
}

impl IntersectLinePlane {
    /// Declares the inputs in this order: a 3D line (role `line`), then a plane (role `plane`).
    pub fn new(line: ElementId, plane: ElementId) -> Result<Self, ConstructError> {
        let r1 = req_role(line, ROLE_LINE)?;
        let r2 = req_role(plane, ROLE_PLANE)?;
        Ok(Self { declared: make_declared(ALG_INTERSECT_LINE_PLANE, &[r1, r2])?, line: r1, plane: r2 })
    }

    /// Evaluates the intersection point and returns the measured angle between line and plane.
    pub fn evaluate_with_diagnostics(
        &self,
        inputs: &Inputs<'_>,
        params: &ConstructParams,
    ) -> Result<(ConstructedElement, IntersectDiagnostics), ConstructError> {
        let (p, d) = read_line3(inputs, &self.line, 0)?;
        let (q, n) = read_plane(inputs, &self.plane, 1)?;
        let (u, rd) = dir_forms(d)?;
        let (nn, rn) = dir_forms(n)?;

        let dn = dot3(nn, u);
        // Exactly parallel as supplied, or parallel once the unit vectors are rounded.
        if dot3(rn, rd) == 0.0 || dn == 0.0 {
            return Err(undefined(UndefinedReason::Parallel));
        }
        let cos = red::norm2(&cross3(nn, u))?;
        let angle = checked_angle(dn.abs(), cos, params)?;

        let t = dot3(nn, sub3(q, p)) / dn;
        let c = check_v3(OP_LINE_PLANE, add3(p, scale3(u, t)))?;
        let elem = ConstructedElement::feature(&FittedFeature::Point { c })?;
        Ok((elem, IntersectDiagnostics { angle_rad: angle, skew_distance_m: 0.0 }))
    }
}

impl Construction for IntersectLinePlane {
    fn declare(&self, params: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, params)
    }

    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        self.evaluate_with_diagnostics(inputs, params).map(|(e, _)| e)
    }
}

// ------------------------------------------------------------------ 3. IntersectPlanePlane

/// Intersection line of two planes (`construct.intersect.plane_plane@1.0.0`). The line's point
/// is its point nearest the origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntersectPlanePlane {
    declared: Declared,
    first: ElementRef,
    second: ElementRef,
}

impl IntersectPlanePlane {
    /// Declares the two planes, roles `first` and `second`.
    pub fn new(first: ElementId, second: ElementId) -> Result<Self, ConstructError> {
        let r1 = req_role(first, ROLE_FIRST)?;
        let r2 = req_role(second, ROLE_SECOND)?;
        Ok(Self { declared: make_declared(ALG_INTERSECT_PLANE_PLANE, &[r1, r2])?, first: r1, second: r2 })
    }

    /// Evaluates the intersection line and returns the measured angle between the planes.
    pub fn evaluate_with_diagnostics(
        &self,
        inputs: &Inputs<'_>,
        params: &ConstructParams,
    ) -> Result<(ConstructedElement, IntersectDiagnostics), ConstructError> {
        let (p1, n1) = read_plane(inputs, &self.first, 0)?;
        let (p2, n2) = read_plane(inputs, &self.second, 1)?;
        let (u1, r1) = dir_forms(n1)?;
        let (u2, r2) = dir_forms(n2)?;

        let (l, sin, cos) = sin_cos(u1, u2)?;
        let w = sub3(p2, p1);
        // Exactly parallel as supplied, or parallel once the unit vectors are rounded.
        if is_zero3(cross3(r1, r2)) || sin == 0.0 {
            let reason = if dot3(r1, w) == 0.0 { UndefinedReason::Coincident } else { UndefinedReason::Parallel };
            return Err(undefined(reason));
        }
        let angle = checked_angle(sin, cos, params)?;

        let lh = div3(l, sin);
        // The point of the line nearest the first plane's point, then nearest the origin.
        let k = dot3(u2, w) / sin;
        let xa = add3(p1, scale3(cross3(lh, u1), k));
        let tau = dot3(xa, lh);
        let p = check_v3(OP_PLANE_PLANE, sub3(xa, scale3(lh, tau)))?;
        let d = check_v3(OP_PLANE_PLANE, lh)?;
        let elem = ConstructedElement::feature(&FittedFeature::Line3 { p, d })?;
        Ok((elem, IntersectDiagnostics { angle_rad: angle, skew_distance_m: 0.0 }))
    }
}

impl Construction for IntersectPlanePlane {
    fn declare(&self, params: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, params)
    }

    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        self.evaluate_with_diagnostics(inputs, params).map(|(e, _)| e)
    }
}

// ------------------------------------------------------------------ 4. IntersectPlane3

/// Intersection point of three planes (`construct.intersect.plane3@1.0.0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntersectPlane3 {
    declared: Declared,
    first: ElementRef,
    second: ElementRef,
    third: ElementRef,
}

impl IntersectPlane3 {
    /// Declares the three planes, roles `first`, `second` and `third`.
    pub fn new(first: ElementId, second: ElementId, third: ElementId) -> Result<Self, ConstructError> {
        let r1 = req_role(first, ROLE_FIRST)?;
        let r2 = req_role(second, ROLE_SECOND)?;
        let r3 = req_role(third, ROLE_THIRD)?;
        Ok(Self { declared: make_declared(ALG_INTERSECT_PLANE3, &[r1, r2, r3])?, first: r1, second: r2, third: r3 })
    }

    /// Evaluates the common point and returns the smallest measured angle (module
    /// documentation).
    pub fn evaluate_with_diagnostics(
        &self,
        inputs: &Inputs<'_>,
        params: &ConstructParams,
    ) -> Result<(ConstructedElement, IntersectDiagnostics), ConstructError> {
        let (p1, n1) = read_plane(inputs, &self.first, 0)?;
        let (p2, n2) = read_plane(inputs, &self.second, 1)?;
        let (p3, n3) = read_plane(inputs, &self.third, 2)?;
        let (u1, r1) = dir_forms(n1)?;
        let (u2, r2) = dir_forms(n2)?;
        let (u3, r3) = dir_forms(n3)?;

        // Exact tests first, each on the normals as supplied and on the unit normals: a
        // parallel pair (12, 13, 23), then a zero triple product.
        let (_, s12, k12) = sin_cos(u1, u2)?;
        let (_, s13, k13) = sin_cos(u1, u3)?;
        let (c23, s23, k23) = sin_cos(u2, u3)?;
        let x23 = cross3(r2, r3);
        let pairs = [(cross3(r1, r2), s12, r1, p1, p2), (cross3(r1, r3), s13, r1, p1, p3), (x23, s23, r2, p2, p3)];
        for (x, sin, ra, pa, pb) in pairs {
            if is_zero3(x) || sin == 0.0 {
                let reason =
                    if dot3(ra, sub3(pb, pa)) == 0.0 { UndefinedReason::Coincident } else { UndefinedReason::Parallel };
                return Err(undefined(reason));
            }
        }
        let det = dot3(u1, c23);
        if dot3(r1, x23) == 0.0 || det == 0.0 {
            return Err(undefined(UndefinedReason::Parallel));
        }

        // The pairwise angles, then the smallest angle between the line of two planes and
        // the third plane.
        let a12 = checked_angle(s12, k12, params)?;
        let a13 = checked_angle(s13, k13, params)?;
        let a23 = checked_angle(s23, k23, params)?;
        let smax = numf::total_max(numf::total_max(s12, s13)?, s23)?;
        let phi = numf::asin(numf::total_min(det.abs() / smax, 1.0)?)?;
        Condition::check(Measure::Angle, phi, params.angular_threshold())?;
        let angle = numf::total_min(numf::total_min(a12, a13)?, numf::total_min(a23, phi)?)? + 0.0;

        // Solve for the offset from the first plane's point, so accuracy does not degrade
        // far from the origin. A relative tolerance of zero: only an exactly singular factor
        // is rank-deficient; conditioning was decided above by the explicit threshold.
        let rhs = [0.0, dot3(u2, sub3(p2, p1)), dot3(u3, sub3(p3, p1))];
        let a = Mat::from_rows(&[u1, u2, u3])?;
        let sol = match lstsq(&a, &rhs, 0.0) {
            Ok(sol) => sol,
            Err(e) => {
                return Err(match LaError::of(&e) {
                    Some(LaError::RankDeficient { .. } | LaError::Singular { .. }) => {
                        undefined(UndefinedReason::Parallel)
                    }
                    _ => e.into(),
                });
            }
        };
        let [y0, y1, y2] = sol.x[..] else {
            return Err(NumError::Domain { op: OP_PLANE3, detail: "solution_length" }.into());
        };
        let c = check_v3(OP_PLANE3, add3(p1, [y0, y1, y2]))?;
        let elem = ConstructedElement::feature(&FittedFeature::Point { c })?;
        Ok((elem, IntersectDiagnostics { angle_rad: angle, skew_distance_m: 0.0 }))
    }
}

impl Construction for IntersectPlane3 {
    fn declare(&self, params: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, params)
    }

    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        self.evaluate_with_diagnostics(inputs, params).map(|(e, _)| e)
    }
}
