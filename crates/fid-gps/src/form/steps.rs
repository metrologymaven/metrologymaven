//! The check that a form evaluation carries out every step of its operator chain.
//!
//! Each characteristic lists the algorithm IDs it runs. A chain with any other step, parameter or
//! order is refused, so a chain in a record is the chain that was run. Two things are left to the
//! record: a chain may leave out every step but the association, and when no minimum zone is
//! available a least-squares fit runs, flagged `conservative_upper_bound`.

use super::{FormAssociation, FormError, FormFlag, FormPayload};
use crate::dmt::{Operator, OperatorChain, OperatorKind, Param};

/// One step a characteristic carries out: its kind and ID, and the fit it asks for.
pub(super) type Step<'a> = (OperatorKind, &'a str, Option<FormAssociation>);

pub(super) fn unsupported(step: &Operator) -> FormError {
    FormError::UnsupportedStep { alg: step.alg().as_str().to_owned() }
}

/// Checks `chain` against `steps`, which lists the steps in the only order accepted; each kind may
/// occur once. `own` says whether a step parameter that is not one of the common ones is carried
/// out. The common ones that belong to the association are left to it on the other steps. The chain needs an association step. Returns the least number of points the chain asks for, at
/// least `least`.
pub(super) fn check_steps(
    chain: &OperatorChain,
    steps: &[Step<'_>],
    least: usize,
    own: impl Fn(&Operator, &str, &Param) -> bool,
) -> Result<usize, FormError> {
    let mut required = least;
    let mut done: Vec<OperatorKind> = Vec::new();
    for step in chain.steps() {
        let alg = step.alg().as_str();
        let known = steps
            .iter()
            .position(|(kind, id, _)| *kind == step.kind() && *id == alg)
            .ok_or_else(|| unsupported(step))?;
        let association = steps.get(known).and_then(|s| s.2);
        // Every kind may come once, after the kinds listed before it.
        let in_order = steps.iter().skip(known).all(|(kind, ..)| !done.contains(kind));
        let params_carried_out = step.params().iter().all(|(name, value)| match (name.as_str(), value) {
            ("min_points", Param::Int(n))
                if matches!(step.kind(), OperatorKind::Extraction) || association.is_some() =>
            {
                usize::try_from(*n).is_ok_and(|n| {
                    required = required.max(n);
                    n > 0
                })
            }
            ("criterion", Param::Token(t)) if association.is_some() => association.is_some_and(|a| a.as_str() == t),
            // These describe the free fit that is run.
            ("constrained", Param::Bool(constrained)) if association.is_some() => !constrained,
            ("scale", Param::F64Bits(bits)) if association.is_some() => *bits == 1.0_f64.to_bits(),
            _ => own(step, name, value),
        });
        if !in_order || !params_carried_out {
            return Err(unsupported(step));
        }
        done.push(step.kind());
    }
    if !done.contains(&OperatorKind::Association) {
        return Err(FormError::AssociationUnknown { alg: "none".to_owned() });
    }
    Ok(required)
}

/// A chain that names one of our fits gets that fit, at that version, or a flagged upper bound.
pub(super) fn check_fit(chain: &OperatorChain, payload: &FormPayload) -> Result<(), FormError> {
    if payload.flags.contains(&FormFlag::ConservativeUpperBound) {
        return Ok(());
    }
    let other = |s: &&Operator| s.alg().as_str().starts_with("fit.") && s.alg().as_str() != payload.algorithm_id;
    match chain.steps().iter().find(other) {
        Some(step) => Err(unsupported(step)),
        None => Ok(()),
    }
}
