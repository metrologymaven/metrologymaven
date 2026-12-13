//! Flatness (spec node `GDT.FORM.FLAT`): the form core with element `Plane`, after checking that
//! every step of the chain is one this leaf carries out.
//!
//! The point set handed in is the extraction, so `partition` and `extraction` steps name what the
//! caller did. No filter, reduction or resampling is implemented here: a chain that names one is
//! refused, so a chain in a record is always the chain that was run.

use super::{evaluate_form, FitProvider, FormElement, FormError, FormFlag, FormPayload};
use crate::dmt::{OperatorChain, OperatorKind, Param};

/// Evaluates flatness of `points` (metres) as `chain` says (`REQ-GDT.FORM.FLAT-001`, `-002`).
///
/// Errors, beyond those of [`evaluate_form`]: `unsupported_step{alg}` for a step or parameter
/// this leaf does not carry out, or a `fit.*` association other than the fit that ran.
pub fn evaluate_flatness(
    points: &[[f64; 3]],
    chain: &OperatorChain,
    krn: &dyn FitProvider,
) -> Result<FormPayload, FormError> {
    let mut required = 0;
    for step in chain.steps() {
        let params = step.params();
        let carried_out = match step.kind() {
            OperatorKind::Extraction => params.iter().all(|(name, value)| match (name.as_str(), value) {
                ("min_points", Param::Int(n)) => usize::try_from(*n).is_ok_and(|n| {
                    required = required.max(n);
                    true
                }),
                _ => false,
            }),
            // `constrained: false` and `scale: 1` describe the free fit that is run.
            OperatorKind::Association => params.iter().all(|(name, value)| match (name.as_str(), value) {
                ("min_points" | "criterion", _) => true,
                ("constrained", Param::Bool(constrained)) => !constrained,
                ("scale", Param::F64Bits(bits)) => *bits == 1.0_f64.to_bits(),
                _ => false,
            }),
            OperatorKind::Partition | OperatorKind::Evaluation => params.is_empty(),
            _ => false,
        };
        if !carried_out {
            return Err(FormError::UnsupportedStep { alg: step.alg().as_str().to_owned() });
        }
    }
    if points.len() < required {
        return Err(FormError::TooFewPoints { required, given: points.len() });
    }
    let payload = evaluate_form(FormElement::Plane, points, chain, krn)?;
    // A chain that names one of our fits gets that fit, at that version.
    let fallback = payload.flags.contains(&FormFlag::ConservativeUpperBound);
    for step in chain.steps().iter().filter(|s| s.kind() == OperatorKind::Association) {
        let alg = step.alg().as_str();
        if alg.starts_with("fit.") && alg != payload.algorithm_id && !fallback {
            return Err(FormError::UnsupportedStep { alg: alg.to_owned() });
        }
    }
    Ok(payload)
}
