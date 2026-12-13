//! Flatness (spec node `GDT.FORM.FLAT`): the form core with element `Plane`, after checking that
//! every step of the chain is one this leaf carries out.
//!
//! What is carried out is the whole point set, one free plane fit, and the peak-to-valley range of
//! its residuals. [`STEPS`] lists the algorithm IDs that mean exactly that. A chain with any other
//! step, parameter or order is refused, so a chain in a record is the chain that was run. Two things
//! are left to the record: a chain may leave out every step but the association, and when no minimum
//! zone is available a least-squares fit runs, flagged `conservative_upper_bound`.

use super::{evaluate_form, FitProvider, FormAssociation, FormElement, FormError, FormFlag, FormPayload};
use crate::dmt::{OperatorChain, OperatorKind, Param};

/// The steps this leaf carries out, in the only order it accepts. Each kind occurs at most once.
const STEPS: [(OperatorKind, &str, Option<FormAssociation>); 7] = [
    (OperatorKind::Partition, "syn.partition.whole_feature@0.1.0", None),
    (OperatorKind::Extraction, "syn.extract.all_points@0.1.0", None),
    (OperatorKind::Association, "fit.plane.mz@1.0.0", Some(FormAssociation::MinimumZone)),
    (OperatorKind::Association, "syn.assoc.min_zone@0.1.0", Some(FormAssociation::MinimumZone)),
    (OperatorKind::Association, "fit.plane.ls@1.0.0", Some(FormAssociation::LeastSquares)),
    (OperatorKind::Association, "syn.assoc.least_squares@0.1.0", Some(FormAssociation::LeastSquares)),
    (OperatorKind::Evaluation, "syn.eval.peak_to_valley@0.1.0", None),
];

/// Evaluates flatness of `points` (metres) as `chain` says (`REQ-GDT.FORM.FLAT-001`, `-004`).
///
/// Errors, beyond those of [`evaluate_form`]: `unsupported_step{alg}` for a step, parameter or
/// order this leaf does not carry out.
pub fn evaluate_flatness(
    points: &[[f64; 3]],
    chain: &OperatorChain,
    krn: &dyn FitProvider,
) -> Result<FormPayload, FormError> {
    let mut required = FormElement::Plane.geometric_min_points();
    let mut done: Vec<OperatorKind> = Vec::new();
    for step in chain.steps() {
        let alg = step.alg().as_str();
        let refused = || FormError::UnsupportedStep { alg: alg.to_owned() };
        let known = STEPS.iter().position(|(kind, id, _)| *kind == step.kind() && *id == alg).ok_or_else(refused)?;
        let association = STEPS.get(known).and_then(|s| s.2);
        // Every kind may come once, after the kinds listed before it.
        let in_order = STEPS.iter().skip(known).all(|(kind, ..)| !done.contains(kind));
        let params_carried_out = step.params().iter().all(|(name, value)| match (name.as_str(), value) {
            ("min_points", Param::Int(n))
                if matches!(step.kind(), OperatorKind::Extraction) || association.is_some() =>
            {
                usize::try_from(*n).is_ok_and(|n| {
                    required = required.max(n);
                    n > 0
                })
            }
            ("criterion", Param::Token(t)) => association.is_some_and(|a| a.as_str() == t),
            // These describe the free fit that is run.
            ("constrained", Param::Bool(constrained)) => association.is_some() && !constrained,
            ("scale", Param::F64Bits(bits)) => association.is_some() && *bits == 1.0_f64.to_bits(),
            _ => false,
        });
        if !in_order || !params_carried_out {
            return Err(refused());
        }
        done.push(step.kind());
    }
    if points.len() < required {
        return Err(FormError::TooFewPoints { required, given: points.len() });
    }
    let payload = evaluate_form(FormElement::Plane, points, chain, krn)?;
    // A chain that names one of our fits gets that fit, at that version, or a flagged upper bound.
    if !payload.flags.contains(&FormFlag::ConservativeUpperBound) {
        for step in chain.steps() {
            let alg = step.alg().as_str();
            if alg.starts_with("fit.") && alg != payload.algorithm_id {
                return Err(FormError::UnsupportedStep { alg: alg.to_owned() });
            }
        }
    }
    Ok(payload)
}
