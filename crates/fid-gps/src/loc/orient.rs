//! Parallelism, perpendicularity and angularity (spec node `GDT.LOC.ORIENT.ZONE`), pure.
//!
//! One function serves the three: [`orientation_value`]. They differ only in the direction of the
//! zone, which the caller gives in the coordinates of the datum reference frame, so an angularity
//! of 0 or 90 degrees is a parallelism or a perpendicularity bit for bit. The direction of the
//! zone is fixed by the datums and its place is free:
//!
//! - two planes: the spread `max(n . p) - min(n . p)` of the points along the normal;
//! - a cylinder: the diameter of the smallest circle that holds the points seen along the
//!   direction;
//! - line elements: the greatest spread of one element, and which element has it.
//!
//! When the datums leave the direction itself free to turn, the row of the DMT decides
//! ([`FreeRotationPolicy`]): the least value over the rotation, for the cases of
//! [`super::pose`] with an exact answer, or a refusal.
//!
//! All coordinates are in metres in the frame. D0 for planes and line elements; the circle is the
//! deterministic `fit.circle2d.mcc_welzl` of `fid-fit`.

use super::payload::{DrfView, V3};
use super::pose::{spread, FreeZone, Placed, PoseError, ZonePose, DIRECTION_TOL};
use crate::drf::build::{Dof, DofSet};

/// The kind of zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrientZoneKind {
    /// Two parallel planes.
    TwoPlanes,
    /// A cylinder.
    Cylinder,
}

/// What to do when no datum stops the zone from turning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FreeRotationPolicy {
    /// The least value over the rotation.
    Optimize,
    /// `UNSUPPORTED{free_rotation}`; also when a row says nothing.
    #[default]
    Unsupported,
}

/// The elements of a toleranced feature, in the coordinates of the frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Toleranced<'a> {
    /// Points of a surface or of a derived element.
    Points(&'a [V3]),
    /// Line elements of a surface, each evaluated alone (two planes only).
    LineElements(&'a [Vec<V3>]),
}

/// The value of an orientation characteristic.
#[derive(Debug, Clone, PartialEq)]
pub struct OrientValue {
    /// In metres.
    pub value_m: f64,
    /// The points that need it: greatest and least along the normal, or the one furthest from the
    /// centre of the circle twice.
    pub extremes: (usize, usize),
    /// Which line element, for line elements.
    pub attaining_element: Option<usize>,
    /// The direction of the zone.
    pub direction: V3,
    /// Whether the direction was found by turning the zone.
    pub optimised: bool,
}

/// The rotations and translations that a zone of fixed direction still has.
fn turning(direction: V3, free: DofSet) -> bool {
    [(Dof::Rx, 0), (Dof::Ry, 1), (Dof::Rz, 2)]
        .iter()
        .any(|(d, k)| free.contains(*d) && direction[*k].abs() < 1.0 - DIRECTION_TOL)
}

fn value(p: Placed) -> OrientValue {
    OrientValue {
        value_m: p.size_m,
        extremes: (p.driving_index, p.opposite_index.unwrap_or(p.driving_index)),
        attaining_element: None,
        direction: p.direction,
        optimised: p.optimised,
    }
}

/// The value of an orientation tolerance (module docs). `direction` is the normal of the two
/// planes or the direction of the cylinder, unit, in the frame.
pub fn orientation_value(
    element: Toleranced<'_>,
    zone: OrientZoneKind,
    direction: V3,
    drf: &DrfView,
    policy: FreeRotationPolicy,
    pose: &dyn ZonePose,
) -> Result<OrientValue, PoseError> {
    let turns = turning(direction, drf.free());
    if turns && policy == FreeRotationPolicy::Unsupported {
        return Err(PoseError::Unsupported { reason: "free_rotation" });
    }
    let all_places = [Dof::Tx, Dof::Ty, Dof::Tz];
    // The place of an orientation zone is always free.
    let rotations = drf.free().minus(DofSet::of(&all_places));
    let free = rotations.union(DofSet::of(&all_places));
    match (element, zone) {
        (Toleranced::Points(p), OrientZoneKind::TwoPlanes) => {
            pose.place(&FreeZone::TwoPlanes { normal: direction }, p, free).map(value)
        }
        (Toleranced::Points(p), OrientZoneKind::Cylinder) => {
            let point = *p.first().ok_or(PoseError::EmptyPoints)?;
            pose.place(&FreeZone::Cylinder { direction, point }, p, free)
                .map(|p| OrientValue { optimised: turns, ..value(p) })
        }
        (Toleranced::LineElements(_), OrientZoneKind::Cylinder) => {
            Err(PoseError::Unsupported { reason: "line_elements" })
        }
        (Toleranced::LineElements(_), _) if turns => Err(PoseError::Unsupported { reason: "free_rotation" }),
        (Toleranced::LineElements(elements), OrientZoneKind::TwoPlanes) => {
            let mut worst: Option<OrientValue> = None;
            for (i, e) in elements.iter().enumerate() {
                // Through the solver as well, for its checks of the input.
                let placed = pose.place(&FreeZone::TwoPlanes { normal: direction }, e, free)?;
                let (_, hi, _, lo) = spread(e, direction)?;
                if worst.as_ref().is_none_or(|w| placed.size_m > w.value_m) {
                    worst = Some(OrientValue { attaining_element: Some(i), extremes: (hi, lo), ..value(placed) });
                }
            }
            worst.ok_or(PoseError::EmptyPoints)
        }
    }
}
