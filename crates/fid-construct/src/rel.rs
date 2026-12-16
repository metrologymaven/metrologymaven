//! Relationships: lengths and angles between two features (spec node `KRN.CONS.REL.MATH`).
//!
//! Pure Rust, `f64`, single-threaded, no I/O, no `unsafe`, KNP-1 compliant (all math via
//! `fid_num::f`, no FMA, no `f64::min`/`max`, no `HashMap`/`HashSet`, zero panics).
//!
//! [`Relate`] is a [`Construction`] whose output is a value and not a feature. [`RELATIONS`] has a row
//! for each relationship, with what goes in, what comes out and what its sign means. Because it is a
//! construction, it can be computed again from its declaration when a feature changes.
//!
//! # Conventions
//!
//! - **One algorithm, one value.** Two lines have an angle and a distance, so those are two rows.
//! - **No sign from a stored direction.** The sign of a stored direction carries no meaning: its
//!   first component that is not 0 is positive (REQ-KRN.LSQ.TRAIT-007), so for a normal near z the
//!   noise in x decides whether it points up or down. Where a value has two sides, the caller names
//!   the positive one with a direction, `toward` ([`toward_params`]): the value is positive when the
//!   first feature lies further that way than the second. Angles lie in `[0, pi/2]`, between lines
//!   and planes without a sense.
//! - **Outside is positive** for the distance from a cylinder, a sphere and, in the plane, a circle.
//! - **Parallel things only.** Two planes have one distance only when they are parallel. Within
//!   `angular_threshold` the value is the distance of the reference point of the first feature from
//!   the second, and [`RelationDiagnostics::at`] says where that is: with a tilt `t`, a point that
//!   lies `w` away from there has a distance that differs by up to `w * sin(t)`. Beyond the threshold
//!   the length is [`UndefinedReason::NotParallel`]. The threshold may not be larger than [`MOST_TILT`].
//!   For two features that are not exactly parallel, the order changes the value.
//! - **Lines that are nearly parallel** have a shortest distance, but it depends on where far away
//!   they cross, and with that on the noise of their directions. So below `angular_threshold` it is
//!   refused as ill-conditioned. The caller decides how small that may be: two axes 50 mm apart that
//!   are 2e-5 rad from parallel can have any value from 0 to 50 mm. Exactly parallel lines have the
//!   same distance everywhere.
//! - **What `angular_threshold` means** differs by relationship, and [`RelationRow::limit`] says it: the
//!   largest angle from parallel, the smallest one, or nothing.

use fid_fit::contract::{normalize_direction, unit_direction, FittedFeature, Primitive, V3};
use fid_kci::kci::sha256_digest;
use fid_num::{f as numf, NumError};
use fid_types::Digest;

use crate::contract::json::{self, J};
use crate::contract::{
    Condition, ConstructAlgorithmId, ConstructError, ConstructParams, ConstructedElement, Construction, Declared,
    DependencyDecl, ElementGeom, ElementId, ElementRef, InputKind, Inputs, Measure, QuantityKind, Role,
    UndefinedReason,
};
use crate::ops_table::points_away;

/// The format tag inside the canonical table bytes.
pub const TABLE_FORMAT: &str = "construct.relations@1";

/// The components of `toward`, as named values of [`ConstructParams`] (dimensionless).
pub const TOWARD: [&str; 3] = ["toward_x", "toward_y", "toward_z"];

const ROLE_FIRST: &str = "first";
const ROLE_SECOND: &str = "second";

/// A relationship between two features.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Relation {
    CentreCentre,
    DeviationAlong,
    LineLineAngle,
    LineLineDistance,
    LinePlaneAngle,
    LinePlaneDistance,
    PlanePlaneAngle,
    PlanePlaneDistance,
    PointCircle,
    PointCylinder,
    PointLine,
    PointPlane,
    PointPoint,
    PointSphere,
}

/// What the sign of a value means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Sign {
    /// Never negative.
    Unsigned,
    /// Positive outside the second feature, negative inside.
    Outside,
    /// Positive when the first feature lies further toward the direction of the caller.
    Toward,
}

impl Sign {
    /// The wire string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Sign::Unsigned => "unsigned",
            Sign::Outside => "outside",
            Sign::Toward => "toward",
        }
    }
}

/// What `angular_threshold` is for a relationship.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Limit {
    /// It is not read.
    Unused,
    /// The largest angle from parallel at which there is a value, at most [`MOST_TILT`].
    Largest,
    /// The smallest angle from parallel at which there is a value, but for exactly parallel lines.
    Smallest,
}

impl Limit {
    /// The wire string.
    pub const fn as_str(self) -> &'static str {
        match self {
            Limit::Unused => "unused",
            Limit::Largest => "largest",
            Limit::Smallest => "smallest",
        }
    }
}

/// The largest angle, in radians, that a caller may take for parallel.
pub const MOST_TILT: f64 = 0.1;

/// One row of the table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelationRow {
    pub relation: Relation,
    /// The name of the variant.
    pub variant: &'static str,
    /// `construct.relate.<variant>@1.0.0`.
    pub algorithm: &'static str,
    /// What the first input may be.
    pub first: &'static [Primitive],
    /// What the second input may be.
    pub second: &'static [Primitive],
    /// Length or angle.
    pub output: QuantityKind,
    pub sign: Sign,
    pub limit: Limit,
}

const POINT: &[Primitive] = &[Primitive::Point];
const LINE: &[Primitive] = &[Primitive::Line3];
const PLANE: &[Primitive] = &[Primitive::Plane];
const CIRCLE: &[Primitive] = &[Primitive::Circle3];
const CYLINDER: &[Primitive] = &[Primitive::Cylinder];
const SPHERE: &[Primitive] = &[Primitive::Sphere];
/// What has a centre. A point is its own.
pub const CENTRED: &[Primitive] = &[
    Primitive::Point,
    Primitive::Circle3,
    Primitive::Sphere,
    Primitive::Torus,
    Primitive::Slot,
    Primitive::Rectangle,
    Primitive::Ellipse,
];

macro_rules! rows {
    ($($relation:ident $variant:literal $first:ident $second:ident $output:ident $sign:ident $limit:ident;)+) => {
        &[$(RelationRow {
            relation: Relation::$relation,
            variant: $variant,
            algorithm: concat!("construct.relate.", $variant, "@1.0.0"),
            first: $first,
            second: $second,
            output: QuantityKind::$output,
            sign: Sign::$sign,
            limit: Limit::$limit,
        }),+]
    };
}

/// The table, sorted by variant.
pub const RELATIONS: &[RelationRow] = rows! {
    CentreCentre "centre_centre" CENTRED CENTRED Length Unsigned Unused;
    DeviationAlong "deviation_along" CENTRED CENTRED Length Toward Unused;
    LineLineAngle "line_line_angle" LINE LINE Angle Unsigned Unused;
    LineLineDistance "line_line_distance" LINE LINE Length Unsigned Smallest;
    LinePlaneAngle "line_plane_angle" LINE PLANE Angle Unsigned Unused;
    LinePlaneDistance "line_plane_distance" LINE PLANE Length Unsigned Largest;
    PlanePlaneAngle "plane_plane_angle" PLANE PLANE Angle Unsigned Unused;
    PlanePlaneDistance "plane_plane_distance" PLANE PLANE Length Unsigned Largest;
    PointCircle "point_circle" POINT CIRCLE Length Unsigned Unused;
    PointCylinder "point_cylinder" POINT CYLINDER Length Outside Unused;
    PointLine "point_line" POINT LINE Length Unsigned Unused;
    PointPlane "point_plane" POINT PLANE Length Toward Unused;
    PointPoint "point_point" POINT POINT Length Unsigned Unused;
    PointSphere "point_sphere" POINT SPHERE Length Outside Unused;
};

impl RelationRow {
    /// The row of a variant.
    pub fn find(variant: &str) -> Option<&'static RelationRow> {
        RELATIONS.iter().find(|r| r.variant == variant)
    }

    /// The algorithm ID of the row.
    pub fn algorithm_id(&self) -> Result<ConstructAlgorithmId, ConstructError> {
        ConstructAlgorithmId::parse(self.algorithm)
    }

    /// Checks the named values: the three of [`TOWARD`] where the sign needs them, and no other, since
    /// a value without an effect would still change the digest. The general thresholds are in every
    /// digest, read or not.
    fn check_params(&self, params: &ConstructParams) -> Result<Option<V3>, ConstructError> {
        if self.limit == Limit::Largest && params.angular_threshold() > MOST_TILT {
            return Err(ConstructError::InvalidParams { field: "angular_threshold" });
        }
        for (name, ..) in params.values() {
            if self.sign != Sign::Toward || !TOWARD.contains(&name) {
                return Err(ConstructError::InvalidParams { field: name });
            }
        }
        if self.sign != Sign::Toward {
            return Ok(None);
        }
        let [x, y, z] = TOWARD.map(|name| params.get(name, QuantityKind::Dimensionless));
        Ok(Some([x?, y?, z?]))
    }
}

/// `params` with the direction that is positive. Any length from about 1e-150 to 1e150; at least
/// [`MIN_TOWARD`](crate::ops_table::MIN_TOWARD) away from square to the normal of a plane.
pub fn toward_params(params: ConstructParams, toward: V3) -> Result<ConstructParams, ConstructError> {
    TOWARD.iter().zip(toward).try_fold(params, |params, (name, x)| params.with(name, QuantityKind::Dimensionless, x))
}

/// What was measured beside the value.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RelationDiagnostics {
    /// For a length that depends on it, the angle between the two, in radians: between two lines, or by
    /// how much a line and a plane, or two planes, are not parallel.
    pub angle: Option<f64>,
    /// Where the length of two parallel things was taken: the reference point of the first.
    pub at: Option<V3>,
    /// The distance from a circle, in its plane: positive outside.
    pub radial: Option<f64>,
    /// The distance from the plane of a circle, never negative.
    pub axial: Option<f64>,
}

// ------------------------------------------------------------------ pure KNP-1 helpers

fn sub3(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot3(a: V3, b: V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

fn cross3(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// The length of `a`. It is scaled first, so that lengths down to 1e-300 m keep their digits.
fn norm3(a: V3) -> Result<f64, ConstructError> {
    let mut largest = 0.0;
    for x in a {
        if !x.is_finite() {
            return Err(NumError::Infinite { op: "construct.relate", index: None }.into());
        }
        if x.abs() > largest {
            largest = x.abs();
        }
    }
    if largest == 0.0 {
        return Ok(0.0);
    }
    let s = [a[0] / largest, a[1] / largest, a[2] / largest];
    Ok(largest * numf::sqrt(dot3(s, s))?)
}

fn direction(d: V3) -> Result<V3, ConstructError> {
    normalize_direction(d).map_err(|_| ConstructError::Undefined { reason: UndefinedReason::ZeroLength })
}

/// The acute angle between two directions.
fn acute(a: V3, b: V3) -> Result<f64, ConstructError> {
    Ok(numf::atan2(norm3(cross3(a, b))?, dot3(a, b).abs())?)
}

/// The angle between a direction and the plane with normal `n`.
fn inclination(d: V3, n: V3) -> Result<f64, ConstructError> {
    Ok(numf::atan2(dot3(d, n).abs(), norm3(cross3(d, n))?)?)
}

fn centre(f: &FittedFeature) -> Option<V3> {
    match f {
        FittedFeature::Point { c }
        | FittedFeature::Circle3 { c, .. }
        | FittedFeature::Sphere { c, .. }
        | FittedFeature::Torus { c, .. }
        | FittedFeature::Slot { c, .. }
        | FittedFeature::Rectangle { c, .. }
        | FittedFeature::Ellipse { c, .. } => Some(*c),
        _ => None,
    }
}

/// The distance of `p` from the plane through `q` with normal `n`, for something that is inclined to
/// that plane by `angle`.
fn parallel_distance(
    p: V3,
    q: V3,
    n: V3,
    angle: f64,
    params: &ConstructParams,
) -> Result<(f64, RelationDiagnostics), ConstructError> {
    if angle > params.angular_threshold() {
        return Err(ConstructError::Undefined { reason: UndefinedReason::NotParallel });
    }
    let diagnostics = RelationDiagnostics { angle: Some(angle), at: Some(p), ..Default::default() };
    Ok((dot3(sub3(p, q), n).abs(), diagnostics))
}

// ------------------------------------------------------------------ the construction

/// A relationship of two elements, in the order of its row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relate {
    row: &'static RelationRow,
    declared: Declared,
    first: ElementRef,
    second: ElementRef,
}

impl Relate {
    pub fn new(row: &'static RelationRow, first: ElementId, second: ElementId) -> Result<Self, ConstructError> {
        let first = ElementRef::new(first, Role::new(ROLE_FIRST)?);
        let second = ElementRef::new(second, Role::new(ROLE_SECOND)?);
        Ok(Self { row, declared: Declared::new(row.algorithm_id()?, &[first, second])?, first, second })
    }

    /// The row of the table.
    pub fn row(&self) -> &'static RelationRow {
        self.row
    }

    fn input<'a>(
        &self,
        inputs: &Inputs<'a>,
        index: usize,
        r: &ElementRef,
        kinds: &[Primitive],
    ) -> Result<&'a FittedFeature, ConstructError> {
        let expected = match kinds {
            [one] => InputKind::Feature(*one),
            _ => InputKind::AnyFeature,
        };
        let f = inputs.feature(r, expected)?;
        if kinds.contains(&f.primitive()) {
            Ok(f)
        } else {
            Err(ConstructError::WrongInputKind { index, expected, got: InputKind::Feature(f.primitive()) })
        }
    }

    /// The value, and what was measured beside it.
    ///
    /// [`ConstructError::WrongInputKind`] for a pair that the row does not have, in that order;
    /// [`ConstructError::MissingParam`] for a value with two sides without [`TOWARD`];
    /// [`ConstructError::InvalidParams`] for a named value that the row does not use, and for a
    /// direction that names no side; [`ConstructError::Undefined`] (`not_parallel`) and
    /// [`ConstructError::IllConditioned`] as in the module documentation.
    pub fn evaluate_with_diagnostics(
        &self,
        inputs: &Inputs<'_>,
        params: &ConstructParams,
    ) -> Result<(ConstructedElement, RelationDiagnostics), ConstructError> {
        use FittedFeature as F;
        let a = self.input(inputs, 0, &self.first, self.row.first)?;
        let b = self.input(inputs, 1, &self.second, self.row.second)?;
        let toward = self.row.check_params(params)?;
        let none = RelationDiagnostics::default();
        let (value, diagnostics) = match (self.row.relation, a, b) {
            (Relation::PointPoint | Relation::CentreCentre, a, b) => match (centre(a), centre(b)) {
                (Some(a), Some(b)) => (norm3(sub3(a, b))?, none),
                _ => return Err(self.mismatch()),
            },
            (Relation::DeviationAlong, a, b) => match (centre(a), centre(b), toward) {
                (Some(a), Some(b), Some(toward)) => {
                    let u = unit_direction(toward)
                        .map_err(|_| ConstructError::InvalidParams { field: crate::ops_table::PARAM_TOWARD })?;
                    (dot3(sub3(a, b), u), none)
                }
                _ => return Err(self.mismatch()),
            },
            (Relation::PointLine, F::Point { c }, F::Line3 { p, d }) => {
                (norm3(cross3(sub3(*c, *p), direction(*d)?))?, none)
            }
            (Relation::PointPlane, F::Point { c }, F::Plane { p, n }) => {
                let Some(toward) = toward else { return Err(self.mismatch()) };
                let away = points_away(&ElementGeom::Feature(b.clone()), toward)?;
                let s = dot3(sub3(*c, *p), direction(*n)?);
                (if away { -s } else { s }, none)
            }
            (Relation::PointCircle, F::Point { c: q }, F::Circle3 { c, n, r }) => {
                let (w, n) = (sub3(*q, *c), direction(*n)?);
                let (radial, axial) = (norm3(cross3(w, n))? - r, dot3(w, n).abs());
                let d = RelationDiagnostics { radial: Some(radial), axial: Some(axial), ..none };
                (norm3([radial, axial, 0.0])?, d)
            }
            (Relation::PointCylinder, F::Point { c }, F::Cylinder { p, d, r }) => {
                (norm3(cross3(sub3(*c, *p), direction(*d)?))? - r, none)
            }
            (Relation::PointSphere, F::Point { c: q }, F::Sphere { c, r }) => (norm3(sub3(*q, *c))? - r, none),
            (Relation::LineLineAngle, F::Line3 { d: a, .. }, F::Line3 { d: b, .. })
            | (Relation::PlanePlaneAngle, F::Plane { n: a, .. }, F::Plane { n: b, .. }) => {
                (acute(direction(*a)?, direction(*b)?)?, none)
            }
            (Relation::LinePlaneAngle, F::Line3 { d, .. }, F::Plane { n, .. }) => {
                (inclination(direction(*d)?, direction(*n)?)?, none)
            }
            (Relation::LineLineDistance, F::Line3 { p, d: a }, F::Line3 { p: q, d: b }) => {
                let (a, b, w) = (direction(*a)?, direction(*b)?, sub3(*p, *q));
                let square = cross3(a, b);
                let angle = acute(a, b)?;
                let d = RelationDiagnostics { angle: Some(angle), ..none };
                if square == [0.0; 3] {
                    (norm3(cross3(w, a))?, d)
                } else {
                    Condition::check(Measure::Angle, angle, params.angular_threshold())?;
                    (dot3(w, direction(square)?).abs(), d)
                }
            }
            (Relation::LinePlaneDistance, F::Line3 { p, d }, F::Plane { p: q, n }) => {
                let (d, n) = (direction(*d)?, direction(*n)?);
                parallel_distance(*p, *q, n, inclination(d, n)?, params)?
            }
            (Relation::PlanePlaneDistance, F::Plane { p, n: m }, F::Plane { p: q, n }) => {
                let (m, n) = (direction(*m)?, direction(*n)?);
                parallel_distance(*p, *q, n, acute(m, n)?, params)?
            }
            _ => return Err(self.mismatch()),
        };
        Ok((ConstructedElement::value(value, self.row.output)?, diagnostics))
    }

    /// The inputs have been checked against the row, so a mismatch here is one of the table.
    fn mismatch(&self) -> ConstructError {
        ConstructError::InvalidDecl { field: "relation" }
    }
}

impl Construction for Relate {
    fn declare(&self, params: &ConstructParams) -> DependencyDecl {
        DependencyDecl::new(&self.declared, params)
    }

    fn evaluate(&self, inputs: &Inputs<'_>, params: &ConstructParams) -> Result<ConstructedElement, ConstructError> {
        let (el, _) = self.evaluate_with_diagnostics(inputs, params)?;
        Ok(el)
    }
}

// ------------------------------------------------------------------ the table as data

/// The canonical bytes of the table: RFC 8785 JSON with a row for each of [`RELATIONS`].
pub fn table_json() -> Vec<u8> {
    let slugs = |set: &[Primitive]| J::A(set.iter().map(|p| json::s(p.slug())).collect());
    let rows = RELATIONS
        .iter()
        .map(|r| {
            J::O(vec![
                ("algorithm", json::s(r.algorithm)),
                ("angular_threshold", json::s(r.limit.as_str())),
                ("first", slugs(r.first)),
                ("output", json::s(r.output.as_str())),
                ("second", slugs(r.second)),
                ("sign", json::s(r.sign.as_str())),
                ("unit", json::s(r.output.unit())),
                ("variant", json::s(r.variant)),
            ])
        })
        .collect();
    json::write(&J::O(vec![("format", json::s(TABLE_FORMAT)), ("rows", J::A(rows))]))
}

/// SHA-256 of [`table_json`].
pub fn table_digest() -> Digest {
    sha256_digest(&table_json())
}
