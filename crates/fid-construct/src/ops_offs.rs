//! Offsets of points, lines, planes and circles (spec node `KRN.CONS.OPS.OFFS`).
//!
//! Pure Rust, `f64`, single-threaded, no I/O, no `unsafe`, KNP-1 compliant (the only
//! non-arithmetic operation is the square root inside `fid_num::red::norm2`, taken through
//! `fid_num::f::sqrt`; no FMA, no `f64::min`/`max`, no `HashMap`/`HashSet`, zero panics).
//!
//! Variants implementing [`Construction`] (input roles in declared order):
//! - [`OffsetPlaneNormal`] — `construct.offset.plane_normal@1.0.0` (`plane`): a plane along
//!   its normal
//! - [`OffsetPointDir`] — `construct.offset.point_dir@1.0.0` (`point`, `direction`): a point
//!   along the direction of another element
//! - [`OffsetLineDir`] — `construct.offset.line_dir@1.0.0` (`line`, `direction`): a 3D line
//!   along the direction of another element
//! - [`OffsetCircleAxial`] — `construct.offset.circle_axial@1.0.0` (`circle`): a 3D circle
//!   along its axis (its normal)
//! - [`OffsetCircleRadial`] — `construct.offset.circle_radial@1.0.0` (`circle`): a 3D circle
//!   in its own plane, by changing its radius
//!
//! A `direction` element is a 3D line (its direction) or a plane (its normal). No variant
//! reads the general angular or distance threshold.
//!
//! # Pinned rules
//!
//! **Distance.** Every variant reads the required named parameter [`PARAM_DISTANCE`]
//! (`distance`, quantity kind `length`): the signed offset in SI metres. It is a value of
//! [`ConstructParams`], so it is part of the parameter digest and of every declaration
//! (REQ-004). The kernel never rescales it: an authored value and unit are converted to
//! metres once, by the caller that builds the parameters.
//!
//! **Sense.** A positive distance moves the element along the *canonical* unit direction
//! `u = fid_fit::contract::normalize_direction(v)` of the supplied direction `v` (a plane or
//! circle normal, a line direction): unit length, with the first component that is not zero
//! made positive. The canonical form of a feature holds exactly this vector, so the result
//! does not depend on the sign of the direction as supplied, nor on its length beyond the
//! rounding of the normalisation (none for a power-of-two factor): `(0, 0, -2)` and
//! `(0, 0, 1)` give the same offset, bit for bit.
//!
//! **Arithmetic.** The translated location is, per coordinate `i`,
//! `q[i] = (p[i] + distance * u[i]) + 0.0` (one product, one sum, then `-0.0` becomes
//! `+0.0`). `circle_radial` returns the radius `r + distance` (one sum) and the centre
//! `c[i] + 0.0`.
//!
//! **What stays unchanged (REQ-001).** The orientation and the sizes of the offset element
//! are passed through as supplied and canonicalised once by [`ConstructedElement::feature`],
//! so the result's direction (and, for `circle_axial`, its radius) equals that of
//! `FittedFeature::canonical` of the input, bit for bit. A line offset along a direction
//! parallel to itself keeps its point set and moves only its reference point; that is not an
//! error.
//!
//! # Errors
//!
//! Checked in this order, after the checks of [`crate::contract::run`] (input count, valid
//! input features); an error is the whole result, never with an element:
//!
//! 1. [`ConstructError::MissingParam`] (`distance`): the parameter is absent or not a length.
//! 2. [`ConstructError::WrongInputKind`] with the declared index: the offset element is not
//!    of the variant's kind (2D lines and circles are not accepted), or the `direction`
//!    element is neither a 3D line nor a plane (the error then names `line3`).
//! 3. [`ConstructError::IllConditioned`] with [`Measure::Ratio`] (REQ-003, the direction
//!    norm, dimensionless): the norm of the direction is below [`DIRECTION_NORM_FLOOR`].
//!    [`crate::contract::run`] never lets such an input reach a variant: binding the inputs
//!    refuses a feature with a zero or sub-floor direction first, as
//!    [`ConstructError::InvalidFeature`] (`invalid_direction`) with its index.
//! 4. [`ConstructError::Num`]: a result coordinate or radius is not finite (overflow).
//! 5. [`ConstructError::Undefined`] with [`UndefinedReason::NonPositiveRadius`] (REQ-002):
//!    `circle_radial` and `r + distance <= 0` (an exact test: the sum of two `f64` has the
//!    sign of the exact sum).

use fid_fit::contract::{normalize_direction, FitError, FittedFeature, Primitive, V3};
use fid_num::{check_finite, red};

use crate::contract::{
    Condition, ConstructAlgorithmId, ConstructError, ConstructParams, ConstructedElement, Construction, Declared,
    DependencyDecl, ElementId, ElementRef, InputKind, Inputs, Measure, QuantityKind, Role, UndefinedReason,
};

/// Named `ConstructParams` length value: the signed offset distance in SI metres (required).
pub const PARAM_DISTANCE: &str = "distance";

/// Algorithm IDs pinned by `spec/krn/cons/ops/offs/NODE.md`.
pub const ALG_OFFSET_PLANE_NORMAL: &str = "construct.offset.plane_normal@1.0.0";
pub const ALG_OFFSET_POINT_DIR: &str = "construct.offset.point_dir@1.0.0";
pub const ALG_OFFSET_LINE_DIR: &str = "construct.offset.line_dir@1.0.0";
pub const ALG_OFFSET_CIRCLE_AXIAL: &str = "construct.offset.circle_axial@1.0.0";
pub const ALG_OFFSET_CIRCLE_RADIAL: &str = "construct.offset.circle_radial@1.0.0";

/// The smallest norm a direction may have: `2^-1022`, the floor below which
/// `fid_fit::contract` refuses to normalise a vector (`FitError::InvalidDirection`). It is
/// the threshold of the REQ-003 condition report; it is a limit of the feature model, not a
/// tunable threshold, so it is not a `ConstructParams` field.
pub const DIRECTION_NORM_FLOOR: f64 = f64::MIN_POSITIVE;

const ROLE_PLANE: &str = "plane";
const ROLE_POINT: &str = "point";
const ROLE_LINE: &str = "line";
const ROLE_CIRCLE: &str = "circle";
const ROLE_DIRECTION: &str = "direction";

// ------------------------------------------------------------------ declaration helpers

fn input_ref(id: ElementId, role: &'static str) -> Result<ElementRef, ConstructError> {
    Ok(ElementRef::new(id, Role::new(role)?))
}

fn declared(algorithm: &'static str, inputs: &[ElementRef]) -> Result<Declared, ConstructError> {
    Declared::new(ConstructAlgorithmId::parse(algorithm)?, inputs)
}

// ------------------------------------------------------------------ input readers

fn distance(params: &ConstructParams) -> Result<f64, ConstructError> {
    params.get(PARAM_DISTANCE, QuantityKind::Length)
}

/// The feature declared as `r`, which must be of primitive `kind`, with its declared index.
fn feature_of<'a>(
    inputs: &Inputs<'a>,
    r: &ElementRef,
    kind: Primitive,
) -> Result<(usize, &'a FittedFeature), ConstructError> {
    let (index, _) = inputs.get(r)?;
    Ok((index, inputs.feature(r, InputKind::Feature(kind))?))
}

fn wrong_kind(index: usize, expected: Primitive, got: &FittedFeature) -> ConstructError {
    ConstructError::WrongInputKind {
        index,
        expected: InputKind::Feature(expected),
        got: InputKind::Feature(got.primitive()),
    }
}

/// `(index, p, n)` of the plane declared as `r`.
fn plane_of(inputs: &Inputs<'_>, r: &ElementRef) -> Result<(usize, V3, V3), ConstructError> {
    let (index, f) = feature_of(inputs, r, Primitive::Plane)?;
    match *f {
        FittedFeature::Plane { p, n } => Ok((index, p, n)),
        _ => Err(wrong_kind(index, Primitive::Plane, f)),
    }
}

/// `(p, d)` of the 3D line declared as `r`.
fn line_of(inputs: &Inputs<'_>, r: &ElementRef) -> Result<(V3, V3), ConstructError> {
    let (index, f) = feature_of(inputs, r, Primitive::Line3)?;
    match *f {
        FittedFeature::Line3 { p, d } => Ok((p, d)),
        _ => Err(wrong_kind(index, Primitive::Line3, f)),
    }
}

/// `(index, c, n, r)` of the 3D circle declared as `r`.
fn circle_of(inputs: &Inputs<'_>, r: &ElementRef) -> Result<(usize, V3, V3, f64), ConstructError> {
    let (index, f) = feature_of(inputs, r, Primitive::Circle3)?;
    match *f {
        FittedFeature::Circle3 { c, n, r } => Ok((index, c, n, r)),
        _ => Err(wrong_kind(index, Primitive::Circle3, f)),
    }
}

/// `(index, v)` of the direction element declared as `r`: the direction of a 3D line or the
/// normal of a plane, as supplied. Any other feature is [`ConstructError::WrongInputKind`]
/// naming `line3`, the first accepted kind.
fn direction_of(inputs: &Inputs<'_>, r: &ElementRef) -> Result<(usize, V3), ConstructError> {
    let (index, _) = inputs.get(r)?;
    let f = inputs.feature(r, InputKind::AnyFeature)?;
    match *f {
        FittedFeature::Line3 { d, .. } => Ok((index, d)),
        FittedFeature::Plane { n, .. } => Ok((index, n)),
        _ => Err(wrong_kind(index, Primitive::Line3, f)),
    }
}

// ------------------------------------------------------------------ pinned arithmetic

/// The canonical unit direction of `v`, the direction of input `index` (module
/// documentation, "Sense"). A norm below [`DIRECTION_NORM_FLOOR`], zero included, is
/// [`ConstructError::IllConditioned`] with [`Measure::Ratio`], the measured norm and the
/// floor (REQ-003).
fn unit(v: V3, index: usize) -> Result<V3, ConstructError> {
    match normalize_direction(v) {
        Ok(u) => Ok(u),
        Err(FitError::InvalidDirection) => {
            // `normalize_direction` refuses exactly the vectors whose `red::norm2` is below
            // the floor, so this check always reports; the last line only keeps the function
            // total without a panic.
            Condition::check(Measure::Ratio, red::norm2(&v)?, DIRECTION_NORM_FLOOR)?;
            Err(ConstructError::InvalidFeature { index: Some(index), code: FitError::InvalidDirection.code() })
        }
        Err(FitError::Num(e)) => Err(ConstructError::Num(e)),
        Err(e) => Err(ConstructError::InvalidFeature { index: Some(index), code: e.code() }),
    }
}

/// A finite result value; `-0.0` becomes `+0.0`, every other value is unchanged.
fn finite(op: &'static str, x: f64) -> Result<f64, ConstructError> {
    Ok(check_finite(op, x)? + 0.0)
}

/// `p + distance * u`, per coordinate one product and one sum (module documentation,
/// "Arithmetic").
fn translate(op: &'static str, p: V3, u: V3, distance: f64) -> Result<V3, ConstructError> {
    Ok([finite(op, p[0] + distance * u[0])?, finite(op, p[1] + distance * u[1])?, finite(op, p[2] + distance * u[2])?])
}

// ------------------------------------------------------------------ 1. OffsetPlaneNormal

/// A plane moved by the signed distance along its canonical normal
/// (`construct.offset.plane_normal@1.0.0`). Input role: `plane`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffsetPlaneNormal {
    declared: Declared,
    plane: ElementRef,
}

impl OffsetPlaneNormal {
    pub fn new(plane: ElementId) -> Result<Self, ConstructError> {
        let plane = input_ref(plane, ROLE_PLANE)?;
        Ok(Self { declared: declared(ALG_OFFSET_PLANE_NORMAL, &[plane])?, plane })
    }
}

impl Construction for OffsetPlaneNormal {
    fn declare(&self, params: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, params)
    }

    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        const OP: &str = "construct.offset.plane_normal";
        let distance = distance(params)?;
        let (index, p, n) = plane_of(inputs, &self.plane)?;
        let p = translate(OP, p, unit(n, index)?, distance)?;
        ConstructedElement::feature(&FittedFeature::Plane { p, n })
    }
}

// ------------------------------------------------------------------ 2. OffsetPointDir

/// A point moved by the signed distance along the canonical direction of another element
/// (`construct.offset.point_dir@1.0.0`). Input roles: `point`, `direction` (a 3D line or a
/// plane, whose normal is used).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffsetPointDir {
    declared: Declared,
    point: ElementRef,
    direction: ElementRef,
}

impl OffsetPointDir {
    pub fn new(point: ElementId, direction: ElementId) -> Result<Self, ConstructError> {
        let point = input_ref(point, ROLE_POINT)?;
        let direction = input_ref(direction, ROLE_DIRECTION)?;
        Ok(Self { declared: declared(ALG_OFFSET_POINT_DIR, &[point, direction])?, point, direction })
    }
}

impl Construction for OffsetPointDir {
    fn declare(&self, params: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, params)
    }

    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        const OP: &str = "construct.offset.point_dir";
        let distance = distance(params)?;
        let c = inputs.point(&self.point)?;
        let (index, v) = direction_of(inputs, &self.direction)?;
        let c = translate(OP, c, unit(v, index)?, distance)?;
        ConstructedElement::feature(&FittedFeature::Point { c })
    }
}

// ------------------------------------------------------------------ 3. OffsetLineDir

/// A 3D line moved by the signed distance along the canonical direction of another element;
/// its own direction is unchanged (`construct.offset.line_dir@1.0.0`). Input roles: `line`,
/// `direction` (a 3D line or a plane, whose normal is used).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffsetLineDir {
    declared: Declared,
    line: ElementRef,
    direction: ElementRef,
}

impl OffsetLineDir {
    pub fn new(line: ElementId, direction: ElementId) -> Result<Self, ConstructError> {
        let line = input_ref(line, ROLE_LINE)?;
        let direction = input_ref(direction, ROLE_DIRECTION)?;
        Ok(Self { declared: declared(ALG_OFFSET_LINE_DIR, &[line, direction])?, line, direction })
    }
}

impl Construction for OffsetLineDir {
    fn declare(&self, params: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, params)
    }

    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        const OP: &str = "construct.offset.line_dir";
        let distance = distance(params)?;
        let (p, d) = line_of(inputs, &self.line)?;
        let (index, v) = direction_of(inputs, &self.direction)?;
        let p = translate(OP, p, unit(v, index)?, distance)?;
        ConstructedElement::feature(&FittedFeature::Line3 { p, d })
    }
}

// ------------------------------------------------------------------ 4. OffsetCircleAxial

/// A 3D circle moved by the signed distance along its canonical axis (its normal); normal
/// and radius are unchanged (`construct.offset.circle_axial@1.0.0`). Input role: `circle`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffsetCircleAxial {
    declared: Declared,
    circle: ElementRef,
}

impl OffsetCircleAxial {
    pub fn new(circle: ElementId) -> Result<Self, ConstructError> {
        let circle = input_ref(circle, ROLE_CIRCLE)?;
        Ok(Self { declared: declared(ALG_OFFSET_CIRCLE_AXIAL, &[circle])?, circle })
    }
}

impl Construction for OffsetCircleAxial {
    fn declare(&self, params: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, params)
    }

    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        const OP: &str = "construct.offset.circle_axial";
        let distance = distance(params)?;
        let (index, c, n, r) = circle_of(inputs, &self.circle)?;
        let c = translate(OP, c, unit(n, index)?, distance)?;
        ConstructedElement::feature(&FittedFeature::Circle3 { c, n, r })
    }
}

// ------------------------------------------------------------------ 5. OffsetCircleRadial

/// A 3D circle offset in its own plane: the radius changes by the signed distance (positive
/// outwards); centre and normal are unchanged (`construct.offset.circle_radial@1.0.0`).
/// A resulting radius that is not positive is [`UndefinedReason::NonPositiveRadius`]
/// (REQ-002). Input role: `circle`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OffsetCircleRadial {
    declared: Declared,
    circle: ElementRef,
}

impl OffsetCircleRadial {
    pub fn new(circle: ElementId) -> Result<Self, ConstructError> {
        let circle = input_ref(circle, ROLE_CIRCLE)?;
        Ok(Self { declared: declared(ALG_OFFSET_CIRCLE_RADIAL, &[circle])?, circle })
    }
}

impl Construction for OffsetCircleRadial {
    fn declare(&self, params: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, params)
    }

    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        const OP: &str = "construct.offset.circle_radial";
        let distance = distance(params)?;
        let (_, c, n, r) = circle_of(inputs, &self.circle)?;
        let r = finite(OP, r + distance)?;
        if r <= 0.0 {
            return Err(ConstructError::Undefined { reason: UndefinedReason::NonPositiveRadius });
        }
        let c = [finite(OP, c[0])?, finite(OP, c[1])?, finite(OP, c[2])?];
        ConstructedElement::feature(&FittedFeature::Circle3 { c, n, r })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    /// REQ-003 at the variant level. `contract::run` refuses these directions when it binds
    /// the inputs, so the mapping is only observable here.
    #[test]
    fn req3_direction_norm_below_the_floor_is_ill_conditioned() {
        let half_floor = f64::MIN_POSITIVE / 2.0;
        for (v, norm) in [
            ([0.0, 0.0, 0.0], 0.0),
            ([-0.0, 0.0, -0.0], 0.0),
            ([0.0, half_floor, 0.0], half_floor),
            ([0.0, 0.0, -f64::from_bits(1)], f64::from_bits(1)),
        ] {
            let Err(ConstructError::IllConditioned(c)) = unit(v, 1) else { panic!("{v:?}: {:?}", unit(v, 1)) };
            assert_eq!(c.measure(), Measure::Ratio, "{v:?}");
            assert_eq!(c.measure().unit(), "1");
            assert_eq!(c.value().to_bits(), norm.to_bits(), "{v:?}");
            assert_eq!(c.threshold().to_bits(), DIRECTION_NORM_FLOOR.to_bits(), "{v:?}");
        }
        // At the floor and above, the direction is normalised (and sign-normalised).
        assert_eq!(unit([0.0, 0.0, -f64::MIN_POSITIVE], 1), Ok([0.0, 0.0, 1.0]));
        assert_eq!(unit([0.0, -3.0, 4.0], 0), Ok([0.0, 0.6, -0.8]));
        // A non-finite direction is a numeric error, never a direction.
        for bad in [f64::NAN, f64::INFINITY] {
            assert_eq!(unit([1.0, bad, 0.0], 0).map_err(|e| e.code()), Err("numeric"));
        }
        // An overflowing norm cannot occur: `red::norm2` scales before squaring.
        assert_eq!(unit([f64::MAX, 0.0, 0.0], 0), Ok([1.0, 0.0, 0.0]));
    }

    #[test]
    fn translate_is_one_product_and_one_sum_per_coordinate() {
        let p = [1.0, -2.0, -0.0];
        let u = [0.6, -0.8, 0.0];
        let q = translate("t", p, u, 0.1).unwrap();
        assert_eq!(q[0].to_bits(), (1.0_f64 + 0.1 * 0.6).to_bits());
        assert_eq!(q[1].to_bits(), (-2.0_f64 + 0.1 * -0.8).to_bits());
        // -0.0 + 0.1 * 0.0 is +0.0 already; -0.0 + -0.1 * 0.0 is -0.0 and becomes +0.0.
        assert_eq!(q[2].to_bits(), 0.0_f64.to_bits());
        assert_eq!(translate("t", p, u, -0.1).unwrap()[2].to_bits(), 0.0_f64.to_bits());
        let far = translate("t", [f64::MAX, 0.0, 0.0], [1.0, 0.0, 0.0], f64::MAX);
        assert_eq!(far.map_err(|e| e.code()), Err("numeric"));
    }
}
