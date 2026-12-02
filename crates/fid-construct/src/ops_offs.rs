//! Offsets of points, lines, planes and circles (spec node `KRN.CONS.OPS.OFFS`).
//!
//! Pure Rust, `f64`, single-threaded, no I/O, no `unsafe`, KNP-1 compliant (the only
//! non-arithmetic operation is the square root inside the direction rule of `fid-fit`, which
//! takes its norm with `fid_num::red::norm2` and so through `fid_num::f::sqrt`; no FMA, no
//! `f64::min`/`max`, no `HashMap`/`HashSet`, zero panics).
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
//! The side is therefore not continuous in the direction. Two elements whose directions
//! differ only in the sign of the first component that is not zero, however small that
//! component is, are offset to opposite sides by the same distance: a plane at `z = 20 mm`
//! offset by `-5 mm` lies at `z = 15 mm` for the normal `(1e-9, 0, 1)` and at `z = 25 mm`
//! for `(-1e-9, 0, 1)`. For a measured plane, line or circle whose direction lies near the
//! yz-plane (a top face with its normal near Z, a side face with its normal near Y), the
//! sign of that component is measurement noise. The signed distance is a parameter value:
//! the declaration holds its digest, and the same value is applied when the element is
//! evaluated again on a replaced input, so a sign chosen for one measurement holds only
//! for the geometry the caller looked at. These variants take no orientation reference (a
//! direction or a point that names the side); whether one is added, and where, is an open
//! question in the leaf's `NODE.md`.
//!
//! **Arithmetic.** The translated location is, per coordinate `i`,
//! `q[i] = (p[i] + distance * u[i]) + 0.0` (one product, one sum, then `-0.0` becomes
//! `+0.0`). `circle_radial` returns the radius `r + distance` (one sum) and the centre
//! `c[i] + 0.0`.
//!
//! **What stays unchanged (REQ-001).** The orientation and the sizes of the offset element
//! are passed through as supplied and canonicalised once by [`ConstructedElement::feature`],
//! so the result's direction (and, for `circle_axial`, its radius) equals that of
//! `FittedFeature::canonical` of the input, bit for bit. That canonical form is not
//! idempotent: for an element that is already canonical, a component of the direction can
//! move by one or two binary64 steps. A location coordinate that the offset leaves at
//! `-0.0` is returned as `+0.0`. A line offset along a direction parallel to itself keeps
//! its point set and moves only its reference point; that is not an error.
//!
//! # Errors
//!
//! Checked in this order, after the checks of [`crate::contract::run`] (input count, valid
//! input features); an error is the whole result, never with an element:
//!
//! 1. [`ConstructError::MissingParam`] (`distance`): the parameter is absent or not a length.
//! 2. [`ConstructError::WrongInputKind`] with the declared index, the offset element before
//!    the `direction` element: the offset element is not of the variant's kind (2D lines and
//!    circles are not accepted), or the `direction` element is neither a 3D line nor a
//!    plane. For a `direction` element the error names one expected kind although two are
//!    accepted: `line3` when the element is a feature of another kind, any feature when it
//!    is a scalar or a point set.
//! 3. [`ConstructError::Num`]: a result coordinate or radius is not finite (overflow).
//! 4. [`ConstructError::Undefined`] with [`UndefinedReason::NonPositiveRadius`] (REQ-002):
//!    `circle_radial` and `r + distance <= 0` (an exact test: the sum of two `f64` has the
//!    sign of the exact sum).
//!
//! **A direction that cannot be normalised (REQ-003).** A direction with a norm below
//! `2^-1022`, zero included, never reaches a variant: [`crate::contract::run`] binds the
//! inputs first, and the binding refuses such a feature as
//! [`ConstructError::InvalidFeature`] (`invalid_direction`) with its index. The binding
//! normalises the same vector with the same function as the variants, so the variants' own
//! normalisation cannot fail for a bound input; it maps a failure to that same error. No
//! variant returns [`ConstructError::IllConditioned`], so REQ-003 is not met as worded
//! (the leaf's `NODE.md` records the deviation).

use fid_fit::contract::{normalize_direction, FittedFeature, Primitive, V3};
use fid_num::check_finite;

use crate::contract::{
    ConstructAlgorithmId, ConstructError, ConstructParams, ConstructedElement, Construction, Declared, DependencyDecl,
    ElementId, ElementRef, InputKind, Inputs, QuantityKind, Role, UndefinedReason,
};

/// Named `ConstructParams` length value: the signed offset distance in SI metres (required).
pub const PARAM_DISTANCE: &str = "distance";

/// Algorithm IDs pinned by `spec/krn/cons/ops/offs/NODE.md`.
pub const ALG_OFFSET_PLANE_NORMAL: &str = "construct.offset.plane_normal@1.0.0";
pub const ALG_OFFSET_POINT_DIR: &str = "construct.offset.point_dir@1.0.0";
pub const ALG_OFFSET_LINE_DIR: &str = "construct.offset.line_dir@1.0.0";
pub const ALG_OFFSET_CIRCLE_AXIAL: &str = "construct.offset.circle_axial@1.0.0";
pub const ALG_OFFSET_CIRCLE_RADIAL: &str = "construct.offset.circle_radial@1.0.0";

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
/// naming `line3`, the first accepted kind; a scalar or a point set is the same error naming
/// any feature (module documentation, "Errors").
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
/// documentation, "Sense"). [`Inputs::bind`] has normalised this same vector with this same
/// function before a variant runs, so for a bound input this cannot fail. A failure is
/// reported as the binding reports it: [`ConstructError::InvalidFeature`] with the index of
/// the input and the code of the `fid_fit::contract::FitError` (`invalid_direction` for a
/// norm below `2^-1022`, `numeric` for a component or a norm that is not finite).
fn unit(v: V3, index: usize) -> Result<V3, ConstructError> {
    normalize_direction(v).map_err(|e| ConstructError::InvalidFeature { index: Some(index), code: e.code() })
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
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::contract::{run, ElementGeom};

    /// A direction that cannot be normalised (REQ-003). `contract::run` refuses such an input
    /// when it binds it, so no variant can be made to normalise one; `unit` is the only place
    /// where the variants' own mapping can be observed. It is the binding's error, with the
    /// index of the input, and never `IllConditioned`.
    #[test]
    fn a_direction_that_cannot_be_normalised_is_reported_as_the_binding_reports_it() {
        let refused = |index, code| Err(ConstructError::InvalidFeature { index: Some(index), code });
        // The floor of the direction rule of `fid-fit` is 2^-1022, the smallest normal
        // binary64: every smaller norm is refused, down from the largest subnormal.
        let floor = f64::from_bits(0x0010_0000_0000_0000);
        let largest_subnormal = f64::from_bits(0x000F_FFFF_FFFF_FFFF);
        let below_the_floor = [
            [0.0, 0.0, 0.0],
            [-0.0, 0.0, -0.0],
            [0.0, floor / 2.0, 0.0],
            [0.0, 0.0, -f64::from_bits(1)],
            [largest_subnormal, 0.0, 0.0],
        ];
        for v in below_the_floor {
            assert_eq!(unit(v, 0), refused(0, "invalid_direction"), "{v:?}");
            assert_eq!(unit(v, 1), refused(1, "invalid_direction"), "{v:?}");
        }
        // At the floor and above, the direction is normalised (and sign-normalised).
        assert_eq!(unit([0.0, 0.0, -floor], 1), Ok([0.0, 0.0, 1.0]));
        assert_eq!(unit([0.0, -3.0, 4.0], 0), Ok([0.0, 0.6, -0.8]));
        // A direction that is not finite is refused with the numeric code.
        let not_finite = [[1.0, f64::NAN, 0.0], [1.0, f64::INFINITY, 0.0]];
        for v in not_finite {
            assert_eq!(unit(v, 0), refused(0, "numeric"), "{v:?}");
        }
        // A norm that is a binary64 value never overflows on the way (`red::norm2` scales
        // before it squares); a norm that is not one is refused with the numeric code.
        assert_eq!(unit([f64::MAX, 0.0, 0.0], 0), Ok([1.0, 0.0, 0.0]));
        let overflowing = [f64::MAX, f64::MAX, 0.0];
        assert_eq!(unit(overflowing, 2), refused(2, "numeric"));

        // The binding refuses each of these vectors as the normal of a supplied plane, and
        // `unit` returns exactly the binding's error for it.
        let id = ElementId::parse("00000000-0000-7000-8000-000000000001").unwrap();
        let offset = OffsetPlaneNormal::new(id).unwrap();
        let params = ConstructParams::new(1e-6, 1e-6).unwrap();
        let params = params.with(PARAM_DISTANCE, QuantityKind::Length, 0.001).unwrap();
        for v in below_the_floor.into_iter().chain(not_finite).chain([overflowing]) {
            let supplied = [ElementGeom::Feature(FittedFeature::Plane { p: [0.0; 3], n: v })];
            let bound = run(&offset, &supplied, &params).map(|_| ());
            assert!(matches!(bound, Err(ConstructError::InvalidFeature { index: Some(0), .. })), "{v:?}: {bound:?}");
            assert_eq!(unit(v, 0).map(|_| ()), bound, "{v:?}");
        }
    }

    #[test]
    fn translate_is_one_product_and_one_unfused_sum_per_coordinate() {
        let p = [1.0, -2.0, -0.0];
        let u = [0.6, -0.8, 0.0];
        let q = translate("t", p, u, 0.1).unwrap();
        assert_eq!(q[0].to_bits(), (1.0_f64 + 0.1 * 0.6).to_bits());
        assert_eq!(q[1].to_bits(), (-2.0_f64 + 0.1 * -0.8).to_bits());
        // -0.0 + 0.1 * 0.0 is +0.0 already; -0.0 + -0.1 * 0.0 is -0.0 and becomes +0.0.
        assert_eq!(q[2].to_bits(), 0.0_f64.to_bits());
        assert_eq!(translate("t", p, u, -0.1).unwrap()[2].to_bits(), 0.0_f64.to_bits());
        // Not fused, in any coordinate. None of 0.1 * 0.6, 0.1 * -0.8 and 0.1 * 0.3 is a
        // binary64 value (checked in exact rational arithmetic). With the rounded product
        // subtracted, a product and a sum give exactly zero, while a fused multiply-add gives
        // the rounding error of the product: 3.3e-18, 6.7e-18 and 1.7e-18.
        let w = [0.6, -0.8, 0.3];
        let cancel = [-(0.1 * 0.6), -(0.1 * -0.8), -(0.1 * 0.3)];
        let zero = translate("t", cancel, w, 0.1).unwrap();
        assert_eq!(zero.map(f64::to_bits), [0, 0, 0]);
        let far = translate("t", [f64::MAX, 0.0, 0.0], [1.0, 0.0, 0.0], f64::MAX);
        assert_eq!(far.map_err(|e| e.code()), Err("numeric"));
    }
}
