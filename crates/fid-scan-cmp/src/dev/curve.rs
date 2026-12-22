//! A nominal restricted to one station of a planar curve (spec node `SCAN.SECT.WHISK`): the
//! nominal point and the in-plane nominal normal there, pointing out of the material. The foot of
//! every actual point is the station itself, so method `normal` gives `(a - f) . n` exactly as it
//! does on a surface. The search distance is measured along the normal, because the caller has
//! chosen the actual point on the normal line (or in a corridor around it).
use super::*;

/// One station of a planar nominal curve, in metres.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurveStation {
    frame: FrameRef,
    point: V3,
    normal: V3,
}

impl CurveStation {
    /// Fails `scan.cmp.non_finite` for the point and `scan.cmp.invalid_normal` for a normal that
    /// is not a unit vector.
    pub fn new(frame: FrameRef, point: [f64; 3], normal: [f64; 3]) -> Result<CurveStation, DevError> {
        if !point.iter().all(|x| x.is_finite()) {
            return Err(DevError::NonFinite { index: 0 });
        }
        if !is_unit_normal(normal) {
            return Err(DevError::InvalidNormal);
        }
        Ok(CurveStation { frame, point, normal })
    }

    pub(super) fn frame(&self) -> FrameRef {
        self.frame
    }

    pub(super) fn compare(&self, p: &V3, normal: Option<&V3>, params: &DevParams) -> Result<AtFoot, PointError> {
        let distance = dot(&sub(p, &self.point), &self.normal).abs();
        if distance > params.max_distance {
            return Ok((DevResult::NoMatch(NoMatchReason::BeyondDistance), None));
        }
        let foot = Foot { point: self.point, distance, side: Side::Normal(self.normal) };
        at_foot(p, normal, &foot, params, || {
            let inside = dot(&sub(p, &self.point), &self.normal) < 0.0;
            Ok(if inside { SignStatus::Inside } else { SignStatus::Outside })
        })
    }
}
