//! Least-squares rectangle with sharp or rounded corners. Spec node `KRN.LSQ.PLAN2D.RECT`.
//!
//! [`RectangleLs`] implements [`Fit`] for `fit.rectangle.ls@1.0.0`: in the caller's plane, the
//! rectangle, with a corner radius that is zero, given or fitted ([`Corner`]), of the least sum of
//! squared distances of the points from the nearest side or corner arc (REQ-001). [`fit_rectangle`]
//! returns the rectangle's own report with the assignment (REQ-002).
//!
//! The procedure is that of [`crate::ls_prof`]: centre, angle, the half sides and, when it is free, the
//! corner radius. The result has `length >= width` and its angle, that of the long side, in `[0, pi)`.
//! A square has two such angles a quarter turn apart, and which one it gets is decided by its last bits;
//! it is the same on every machine. A free radius that is not positive or that reaches half the width is
//! refused (`IllConditionedMeasure{measure: "corner_radius"}` with the radius as a part of half the
//! width), and so is a side or a requested arc with too few points (REQ-003, `ls_prof` rule 5). A given
//! radius has to be smaller than half the fitted width.
//!
//! `FittedFeature::Rectangle` has no corner radius; [`RectangleFit::corner_radius`] has.
//!
//! D0, KNP-1; the seed is ignored.

use fid_kci::AlgorithmId;
use fid_types::Determinism;

use crate::contract::{
    algorithm_id, command_row, CommandRow, Field, Fit, FitDiagnostics, FitError, FitParams, FitResult, FittedFeature,
    Method, PointsView, Primitive, ValueType, V2,
};
use crate::ls_prof::{in_metres, in_space, planar, residuals, sampled, solve, Kind, Shape};
use crate::plan2d_assign::Assignment;

/// Algorithm version of `fit.rectangle.ls`.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// The segments in the order of their numbers, counter-clockwise from the side at the right hand of the
/// direction. A sharp rectangle has only the sides, every second one.
pub const SEGMENTS: [&str; 8] = [
    "right_side",
    "front_right_corner",
    "front_side",
    "front_left_corner",
    "left_side",
    "back_left_corner",
    "back_side",
    "back_right_corner",
];

/// The corners of the rectangle.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Corner {
    #[default]
    Sharp,
    /// Rounded with this radius, metres.
    Fixed(f64),
    /// Rounded with a radius that is fitted, the same at all four.
    Free,
}

/// `fit.rectangle.ls@1.0.0` through the [`Fit`] trait.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RectangleLs {
    pub corner: Corner,
}

/// A fitted rectangle with its report. **Not proven to be the best one:** it is the best end of a few starts, and
/// [`FitResult::certificate`] is always `None`.
#[derive(Debug, Clone, PartialEq)]
pub struct RectangleFit {
    pub result: FitResult,
    /// The centre in the plane's coordinates, metres.
    pub centre: V2,
    /// The direction of the long side from the plane's first axis to its second, in `[0, pi)`.
    pub angle: f64,
    pub length: f64,
    pub width: f64,
    /// 0 for sharp corners.
    pub corner_radius: f64,
    /// The segment of every point ([`SEGMENTS`]) and the statistics of each, metres.
    pub assignment: Assignment,
}

fn id() -> AlgorithmId {
    // Least squares is defined for every primitive, so this cannot fail.
    algorithm_id(Primitive::Rectangle, Method::LeastSquares, VERSION).unwrap_or_else(|_| AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Rectangle.slug().to_string(),
        method: Method::LeastSquares.slug().to_string(),
        version: VERSION,
    })
}

/// The command data row of `fit.ls_rectangle@1` (W2, dry run R1, D0) with the corners and the report.
pub fn rectangle_command_row() -> Result<CommandRow, FitError> {
    const L: Option<(&str, &str)> = Some(("length", "m"));
    const C: Option<(&str, &str)> = Some(("count", "1"));
    let mut row = command_row(Primitive::Rectangle, Method::LeastSquares, VERSION, Determinism::D0)?;
    row.params.extend([
        Field { name: "rectangle.corner", ty: ValueType::String, quantity: None, required: true },
        Field { name: "rectangle.corner_radius", ty: ValueType::Number, quantity: L, required: false },
    ]);
    row.result.extend([
        Field { name: "profile.corner_radius", ty: ValueType::Number, quantity: L, required: false },
        Field { name: "profile.segment_of", ty: ValueType::IntegerArray, quantity: C, required: false },
    ]);
    Ok(row)
}

/// Fits the least-squares rectangle (the module documentation's procedure).
///
/// # Errors
///
/// `InvalidParams`, `TooFewPoints`, `Collinear`, `UnderSampled`, `IllConditionedMeasure`,
/// `IllConditioned`, `NotConverged`, `Solver` and `Num`.
pub fn fit_rectangle(pts: &PointsView<'_>, params: &FitParams, corner: Corner) -> Result<RectangleFit, FitError> {
    if matches!(corner, Corner::Fixed(r) if !(r.is_finite() && r > 0.0)) {
        return Err(FitError::InvalidParams { field: "rectangle.corner_radius" });
    }
    let plane = planar(Primitive::Rectangle, pts, params)?;
    let (q, map) = (plane.c.xyz(), plane.c.map());
    let r = match corner {
        Corner::Sharp => Some(0.0),
        Corner::Fixed(r) => Some(map.forward_length(r)?),
        Corner::Free => None,
    };
    let sides = |s: &Shape| {
        if s.p > 0.0 && s.q > 0.0 && (r.is_some() || s.r > 0.0) {
            return Ok(());
        }
        let half = s.r + if s.p < s.q { s.p } else { s.q };
        Err(FitError::IllConditionedMeasure { measure: "corner_radius", value: s.r / half })
    };
    let (s, res) = solve(q, Kind::Rect { r }, params, sides)?;
    let assignment = in_metres(sampled(q, &s, r.is_some())?, &plane.c)?;
    let centre = map.inverse2(s.c)?;
    let (c, n, d) = in_space(&plane.frame, centre, s.angle)?;
    let length = map.inverse_length(2.0 * (s.p + s.r))?;
    let width = map.inverse_length(2.0 * (s.q + s.r))?;
    let corner_radius = match corner {
        Corner::Sharp => 0.0,
        Corner::Fixed(r) => r,
        Corner::Free => map.inverse_length(s.r)?,
    };
    let feature = FittedFeature::Rectangle { c, n, d, length, width };
    let result = FitResult::assemble(&feature, residuals(&plane.c, &s)?, FitDiagnostics::from_nlls(&res), None, id())?;
    Ok(RectangleFit { result, centre, angle: s.angle, length, width, corner_radius, assignment })
}

impl Fit for RectangleLs {
    fn algorithm_id(&self) -> AlgorithmId {
        id()
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, _seed: Option<u64>) -> Result<FitResult, FitError> {
        Ok(fit_rectangle(pts, params, self.corner)?.result)
    }
}
