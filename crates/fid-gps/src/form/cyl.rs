//! Cylindricity (spec node `GDT.FORM.CYL`): the form core with element `Cylinder`, after checking
//! that every step of the chain is one this leaf carries out ([`super::steps`]).
//!
//! What is carried out is the whole point set, one free cylinder fit, and the peak-to-valley range
//! of its radial residuals. [`STEPS`] lists the algorithm IDs that mean exactly that.

use super::steps::{check_fit, check_steps, Step};
use super::{evaluate_form, FitProvider, FormAssociation, FormElement, FormError, FormPayload, NearProvider};
use crate::dmt::{OperatorChain, OperatorKind};

const STEPS: [Step; 7] = [
    (OperatorKind::Partition, "syn.partition.whole_feature@0.1.0", None),
    (OperatorKind::Extraction, "syn.extract.all_points@0.1.0", None),
    (OperatorKind::Association, "fit.cylinder.mz@1.0.0", Some(FormAssociation::MinimumZone)),
    (OperatorKind::Association, "syn.assoc.min_zone@0.1.0", Some(FormAssociation::MinimumZone)),
    (OperatorKind::Association, "fit.cylinder.ls@1.0.0", Some(FormAssociation::LeastSquares)),
    (OperatorKind::Association, "syn.assoc.least_squares@0.1.0", Some(FormAssociation::LeastSquares)),
    (OperatorKind::Evaluation, "syn.eval.peak_to_valley@0.1.0", None),
];

/// [`evaluate_cylindricity`] of a cylinder whose axis points about where `near` does: a direction, the normal of a plane
/// or the axis of the nominal feature. Only cylinders within 30 degrees of it are looked at.
///
/// # Errors
///
/// As [`evaluate_cylindricity`].
pub fn evaluate_cylindricity_near(
    points: &[[f64; 3]],
    near: [f64; 3],
    chain: &OperatorChain,
    krn: &dyn FitProvider,
) -> Result<FormPayload, FormError> {
    evaluate_cylindricity(points, chain, &NearProvider { krn, near })
}

/// Evaluates cylindricity of `points` (metres) as `chain` says (`REQ-GDT.FORM.CYL-001`, `-002`,
/// `-004`).
///
/// Errors, beyond those of [`evaluate_form`]: `unsupported_step{alg}` for a step, parameter or
/// order this leaf does not carry out.
pub fn evaluate_cylindricity(
    points: &[[f64; 3]],
    chain: &OperatorChain,
    krn: &dyn FitProvider,
) -> Result<FormPayload, FormError> {
    let required = check_steps(chain, &STEPS, FormElement::Cylinder.geometric_min_points(), |_, _, _| false)?;
    if points.len() < required {
        return Err(FormError::TooFewPoints { required, given: points.len() });
    }
    let payload = evaluate_form(FormElement::Cylinder, points, chain, krn)?;
    check_fit(chain, &payload)?;
    Ok(payload)
}
