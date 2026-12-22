//! Position of one feature regardless of its size (spec node `GDT.LOC.POS.RFS`), pure.
//!
//! The zone stands at the true position: the location and direction of the nominal feature in the
//! datum reference frame, which are the basic dimensions of the drawing. The value is the size of
//! the zone that holds the derived element, a diameter for the round zones here. When the datums
//! fix the zone, that is `2 max distance` at the true position; when they leave it free to move,
//! it is the least size over those moves ([`super::pose`]).
//!
//! The axis of a feature is evaluated at its two ends: the distance of a point of a line from
//! another line is a convex function along it, so no point between them is further away.

use super::derive::{Axis, DerivedElement};
use super::payload::{direction_deviation, dot, sub, DrfView, LocError, V3};
use super::pose::{FreeZone, Placed, PoseError, ZonePose};
use std::fmt;

/// The shape of a position zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PosZone {
    /// A cylinder about the true axis.
    Cylinder,
    /// A sphere about the true centre.
    Sphere,
}

/// The true position, in the coordinates of the frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TruePosition {
    /// A point of the true axis, or the true centre.
    pub point: V3,
    /// The unit direction of the true axis; for a centre it has none.
    pub direction: Option<V3>,
}

/// The value of a position.
#[derive(Debug, Clone, PartialEq)]
pub struct PosValue {
    /// The diameter of the zone, in metres.
    pub value_m: f64,
    /// The point of `points` that needs it.
    pub driving_index: usize,
    /// The evaluated points of the element, in the frame: the ends of an axis (the lower end
    /// along the true direction first) or the centre.
    pub points: Vec<V3>,
    /// Where the zone stood, and whether it was moved there.
    pub zone: Placed,
    /// `[dx, dy, dz]` from the true position to the element: to the centre, or for an axis to its
    /// middle and across the true axis.
    pub deviation: V3,
    /// The angle between the axis and the true axis.
    pub direction_rad: Option<f64>,
}

/// Why there is no value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PosError {
    /// `UNSUPPORTED{zone_shape}`: the element does not fit the zone.
    ZoneShape,
    /// A bad frame or a number that is not finite.
    Loc(LocError),
    /// The zone could not be placed.
    Pose(PoseError),
}

impl PosError {
    /// The stable code.
    pub const fn code(&self) -> &'static str {
        match self {
            PosError::ZoneShape => "UNSUPPORTED",
            PosError::Loc(e) => e.code(),
            PosError::Pose(e) => e.code(),
        }
    }
}

impl fmt::Display for PosError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PosError::ZoneShape => f.write_str("UNSUPPORTED{zone_shape}"),
            PosError::Loc(e) => e.fmt(f),
            PosError::Pose(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for PosError {}

impl From<LocError> for PosError {
    fn from(e: LocError) -> PosError {
        PosError::Loc(e)
    }
}

impl From<PoseError> for PosError {
    fn from(e: PoseError) -> PosError {
        PosError::Pose(e)
    }
}

/// The two ends of an axis.
pub fn ends(axis: &Axis) -> [V3; 2] {
    let (p, d, h) = (axis.point(), axis.direction(), 0.5 * axis.extent());
    [[0, 1, 2].map(|k| p[k] - h * d[k]), [0, 1, 2].map(|k| p[k] + h * d[k])]
}

/// The position of a centre point given in the part frame.
pub fn position_of_centre(
    centre: V3,
    nominal: &TruePosition,
    drf: &DrfView,
    pose: &dyn ZonePose,
) -> Result<PosValue, PosError> {
    let p = drf.point(centre);
    let zone = pose.place(&FreeZone::Sphere { point: nominal.point }, &[p], drf.free())?;
    Ok(PosValue {
        value_m: zone.size_m,
        driving_index: zone.driving_index,
        deviation: sub(p, nominal.point),
        direction_rad: None,
        points: vec![p],
        zone,
    })
}

/// The position of a derived element of the part frame (module docs).
pub fn position_rfs(
    derived: &DerivedElement,
    nominal: &TruePosition,
    shape: PosZone,
    drf: &DrfView,
    pose: &dyn ZonePose,
) -> Result<PosValue, PosError> {
    let (DerivedElement::Axis(axis), PosZone::Cylinder, Some(direction)) = (derived, shape, nominal.direction) else {
        return Err(PosError::ZoneShape);
    };
    let actual = drf.direction(axis.direction());
    let [a, b] = ends(axis).map(|p| drf.point(p));
    // The ends in the order of the true direction, whichever way the axis was derived.
    let forward = dot(actual, direction) >= 0.0;
    let points = if forward { vec![a, b] } else { vec![b, a] };
    let actual = if forward { actual } else { actual.map(|x| -x) };
    let zone = pose.place(&FreeZone::Cylinder { direction, point: nominal.point }, &points, drf.free())?;
    let from_true = sub(drf.point(axis.point()), nominal.point);
    let h = dot(direction, from_true);
    Ok(PosValue {
        value_m: zone.size_m,
        driving_index: zone.driving_index,
        points,
        zone,
        deviation: [0, 1, 2].map(|k| from_true[k] - h * direction[k]),
        direction_rad: Some(direction_deviation(actual, direction)?),
    })
}
