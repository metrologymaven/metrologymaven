//! Least-squares slot with round ends. Spec node `KRN.LSQ.PLAN2D.SLOT`.
//!
//! [`SlotLs`] implements [`Fit`] for `fit.slot.ls@1.0.0`: in the caller's plane, two parallel sides
//! joined by two half circles, with the least sum of squared distances of the points from the nearest
//! of the four (REQ-001). [`fit_slot`] returns the slot's own report with the assignment (REQ-002).
//!
//! The procedure is that of [`crate::ls_prof`] with five free parameters: centre, angle, the distance
//! of the end centres and the width, which can be given. A slot whose end centres are closer than
//! `min_length_ratio` of its width is a circle to the fit and is refused
//! (`IllConditionedMeasure{measure: "length_over_width"}`), as start and as result; the least number of
//! points of a segment is that of `ls_prof` rule 5 (REQ-003).
//!
//! The contract's `FittedFeature::Slot` holds the distance of the end centres as `length`. What a
//! caliper reads is [`SlotFit::overall_length`], that and the width; the leaf makes it the primary value.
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

/// Algorithm version of `fit.slot.ls`.
pub const VERSION: (u32, u32, u32) = (1, 0, 0);
/// Default `min_length_ratio`: end centres closer than a twentieth of the width leave the direction to
/// the noise [unverified]. The leaf names no default.
pub const DEFAULT_MIN_LENGTH_RATIO: f64 = 0.05;
/// The segments in the order of their numbers, counter-clockwise from the side at the right hand of the
/// direction.
pub const SEGMENTS: [&str; 4] = ["right_side", "front_arc", "left_side", "back_arc"];

/// `fit.slot.ls@1.0.0` through the [`Fit`] trait.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SlotLs {
    pub options: SlotOptions,
}

/// The slot's own options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlotOptions {
    /// The width when it is not to be fitted, metres.
    pub width: Option<f64>,
    /// Least distance of the end centres as a part of the width, positive.
    pub min_length_ratio: f64,
}

impl Default for SlotOptions {
    fn default() -> Self {
        SlotOptions { width: None, min_length_ratio: DEFAULT_MIN_LENGTH_RATIO }
    }
}

impl SlotOptions {
    /// `InvalidParams` `slot.width` or `slot.min_length_ratio` unless both are finite and positive.
    pub fn validate(&self) -> Result<(), FitError> {
        let ok = |x: f64| x.is_finite() && x > 0.0;
        if !self.width.is_none_or(ok) {
            return Err(FitError::InvalidParams { field: "slot.width" });
        }
        if !ok(self.min_length_ratio) {
            return Err(FitError::InvalidParams { field: "slot.min_length_ratio" });
        }
        Ok(())
    }
}

/// A fitted slot with its report. **Not proven to be the best one:** it is the best end of a few starts, and
/// [`FitResult::certificate`] is always `None`.
#[derive(Debug, Clone, PartialEq)]
pub struct SlotFit {
    pub result: FitResult,
    /// The centre in the plane's coordinates, metres.
    pub centre: V2,
    /// The direction from the plane's first axis to its second, in `[0, pi)`.
    pub angle: f64,
    /// Distance of the centres of the end arcs, metres.
    pub length: f64,
    pub width: f64,
    /// `length + width`: from end to end.
    pub overall_length: f64,
    /// The segment of every point ([`SEGMENTS`]) and the statistics of each, metres.
    pub assignment: Assignment,
}

fn id() -> AlgorithmId {
    // Least squares is defined for every primitive, so this cannot fail.
    algorithm_id(Primitive::Slot, Method::LeastSquares, VERSION).unwrap_or_else(|_| AlgorithmId {
        module: "fit".to_string(),
        feature: Primitive::Slot.slug().to_string(),
        method: Method::LeastSquares.slug().to_string(),
        version: VERSION,
    })
}

/// The command data row of `fit.ls_slot@1` (W2, dry run R1, D0) with the slot's options and report.
pub fn slot_command_row() -> Result<CommandRow, FitError> {
    const L: Option<(&str, &str)> = Some(("length", "m"));
    const C: Option<(&str, &str)> = Some(("count", "1"));
    let mut row = command_row(Primitive::Slot, Method::LeastSquares, VERSION, Determinism::D0)?;
    let ratio = Some(("dimensionless", "1"));
    row.params.extend([
        Field { name: "slot.width", ty: ValueType::Number, quantity: L, required: false },
        Field { name: "slot.min_length_ratio", ty: ValueType::Number, quantity: ratio, required: true },
    ]);
    row.result.extend([
        Field { name: "profile.overall_length", ty: ValueType::Number, quantity: L, required: false },
        Field { name: "profile.segment_of", ty: ValueType::IntegerArray, quantity: C, required: false },
    ]);
    Ok(row)
}

/// Fits the least-squares slot (the module documentation's procedure).
///
/// # Errors
///
/// `InvalidParams`, `TooFewPoints`, `Collinear`, `UnderSampled`, `IllConditionedMeasure`,
/// `IllConditioned`, `NotConverged`, `Solver` and `Num`.
pub fn fit_slot(pts: &PointsView<'_>, params: &FitParams, options: &SlotOptions) -> Result<SlotFit, FitError> {
    options.validate()?;
    let plane = planar(Primitive::Slot, pts, params)?;
    let (q, map) = (plane.c.xyz(), plane.c.map());
    let r = match options.width {
        Some(w) => Some(map.forward_length(0.5 * w)?),
        None => None,
    };
    let round = |s: &Shape| {
        let ratio = s.p / s.r;
        if ratio >= options.min_length_ratio && s.r > 0.0 {
            Ok(())
        } else {
            Err(FitError::IllConditionedMeasure { measure: "length_over_width", value: ratio })
        }
    };
    let (s, res) = solve(q, Kind::Slot { r }, params, round)?;
    let assignment = in_metres(sampled(q, &s, r.is_some())?, &plane.c)?;
    let centre = map.inverse2(s.c)?;
    let (c, n, d) = in_space(&plane.frame, centre, s.angle)?;
    let length = map.inverse_length(2.0 * s.p)?;
    let width = options.width.unwrap_or(map.inverse_length(2.0 * s.r)?);
    let feature = FittedFeature::Slot { c, n, d, length, width };
    let result = FitResult::assemble(&feature, residuals(&plane.c, &s)?, FitDiagnostics::from_nlls(&res), None, id())?;
    Ok(SlotFit { result, centre, angle: s.angle, length, width, overall_length: length + width, assignment })
}

impl Fit for SlotLs {
    fn algorithm_id(&self) -> AlgorithmId {
        id()
    }

    fn fit(&self, pts: &PointsView<'_>, params: &FitParams, _seed: Option<u64>) -> Result<FitResult, FitError> {
        Ok(fit_slot(pts, params, &self.options)?.result)
    }
}
