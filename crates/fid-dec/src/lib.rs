//! Decision commands of Metrology Maven (layer L2): the kernel rules of `fid-kdec`, applied to the
//! results of a project.
//!
//! - [`resolve`] (`UNC.DEC.DEFAULT`): which rule applies. The order is the binding of the
//!   characteristic, the plan default, the tenant default, then the dialect default, and the
//!   answer says which level gave it. The table `dr-dialect-defaults@1` has the ISO 14253-1 rule
//!   for ISO GPS and nothing for ASME: there a result without a rule stays undecided.
//! - [`evaluate`]: `decide.evaluate_rule@1` (R1), `decide.explain_decision@1` (R0) and
//!   `decide.list_rule@1` (R0). They read; no decision is stored.
//! - [`bind`] (`UNC.DEC.BIND`): `decide.bind_rule@1`, `decide.change_rule@1` (W2),
//!   `decide.adopt_rule@1` (W2) and `decide.set_default_rule@1` (A0).
//! - [`store`]: the bindings, defaults and change marks of a branch, rebuilt from its events.
//!
//! **A rule never changes unnoticed.** Once a characteristic has a result, `decide.bind_rule@1`
//! refuses it. `decide.change_rule@1`, and `decide.set_default_rule@1` where it reaches results, want
//! a reason and mark each result with the old and the new rule.
//!
//! **The same knowledge gives the same decision** ([`coverage`]), whatever coverage factor an
//! uncertainty was declared for. Where that cannot be known, a guard band is INDETERMINATE.
//!
//! **Who chose the rule** is in the event and in the answer, and changes nothing else: a binding by an agent or a
//! script counts like one of a person (D-072).
//!
//! **Results of other programs.** A transcribed result keeps the status its program gave as a
//! label (`dr:as-reported-by-source@1`, `NOT_DECIDABLE(label_only)`). That stands in for the
//! dialect default only: a rule somebody chose for the characteristic, the plan or the tenant
//! decides it from its value, its limits and its uncertainty.
//!
//! The interpretation of the standards behind the rules is `interpretation: provisional`
//! (`fid-kdec`).

pub mod bind;
mod command;
pub mod coverage;
pub mod evaluate;
pub mod resolve;
pub mod store;

pub use command::{command_defs, dispatch, DecCtx, DecJournal};
pub use command::{ADOPT_RULE, BIND_RULE, CHANGE_RULE, EVALUATE_RULE, EXPLAIN_DECISION, LIST_RULE, SET_DEFAULT_RULE};
pub use store::{replay, DecEvent, Rules};

use fid_kdec::DecError as RuleError;
use fid_types::kinds::Mismatch;
use fid_unc::results::ResultsError;
use fid_unc::uec::UecError;
use std::fmt;

/// Every refusal, each with a stable code. A refused command commits nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecError {
    /// Parameters break the schema of the command.
    BadParams { detail: &'static str },
    /// The class, author-kind or branch rule refuses the caller.
    PolicyRefused { reason: &'static str },
    /// The project does not have the characteristic or result, or its value or limits cannot be read.
    Project(ResultsError),
    /// The rule is no catalog rule, or a guard band without its factor.
    Rule(RuleError),
    /// A characteristic has results: only a change with a reason can give it another rule.
    ResultsExist { characteristic: String },
    /// A change without a reason.
    ReasonRequired,
    /// The target has this rule already.
    RuleUnchanged,
    /// The project has no such plan.
    PlanNotFound,
    /// No binding in force has this ID.
    BindingNotFound,
    /// The binding needs no adoption: a person made it, or somebody adopted it.
    NotAProposal,
    /// The change marks more results than one event holds.
    TooManyResults,
    /// The rule cannot be evaluated on this result; the code of the kernel.
    NotEvaluable { code: &'static str },
    /// The value and its limits do not belong together: one is a size and the other a deviation.
    Mismatch {
        /// The characteristic.
        characteristic: String,
        /// Which is which.
        which: Mismatch,
    },
    /// The journal did not take the event.
    Journal(String),
    /// Recorded bytes do not hold together.
    BadEvent(&'static str),
    /// A broken invariant (a bug); nothing was committed.
    Internal(&'static str),
}

impl DecError {
    /// Stable code.
    pub fn code(&self) -> &'static str {
        match self {
            DecError::BadParams { .. } => "bad_params",
            DecError::PolicyRefused { .. } => "policy_refused",
            DecError::Project(e) => e.code(),
            DecError::Rule(RuleError::NotInCatalog) => "rule_not_found",
            DecError::Rule(e) => e.code(),
            DecError::ResultsExist { .. } => "results_exist_use_change_rule",
            DecError::ReasonRequired => "reason_required",
            DecError::RuleUnchanged => "rule_unchanged",
            DecError::PlanNotFound => "plan_not_found",
            DecError::BindingNotFound => "binding_not_found",
            DecError::NotAProposal => "not_a_proposal",
            DecError::TooManyResults => "too_many_results",
            DecError::NotEvaluable { .. } => "not_evaluable",
            DecError::Mismatch { which, .. } => which.code(),
            DecError::Journal(_) => "journal_failed",
            DecError::BadEvent(_) => "bad_event",
            DecError::Internal(_) => "internal",
        }
    }
}

impl fmt::Display for DecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let code = self.code();
        match self {
            DecError::BadParams { detail: x }
            | DecError::PolicyRefused { reason: x }
            | DecError::NotEvaluable { code: x }
            | DecError::BadEvent(x)
            | DecError::Internal(x) => write!(f, "{code}: {x}"),
            DecError::Project(e) => write!(f, "{e}"),
            DecError::Rule(e) => match e.detail() {
                Some(d) => write!(f, "{code}: {d}"),
                None => f.write_str(code),
            },
            DecError::ResultsExist { characteristic } => {
                write!(f, "{code}: {characteristic} has results, or had some in a stage that was removed; decide.change_rule@1 changes its rule")
            }
            DecError::Mismatch { characteristic, which } => {
                let (looks, instead) = match which {
                    Mismatch::LimitsAreDeviations => (
                        "the value looks like a size and the limits like deviations from the nominal value",
                        "with limits as sizes, the nominal value with each deviation added, such as 299.99 and 300.01 \
                         for 300 +-0.01",
                    ),
                    Mismatch::ValueIsDeviation => (
                        "the limits look like sizes and the value like a deviation from the nominal value",
                        "with the measured size, the nominal value with the deviation added, or with limits as \
                         deviations",
                    ),
                    Mismatch::Unclear => (
                        "the file does not say whether value and limits are both sizes or both deviations, and with \
                         the wrong guess a bad part would be good",
                        "with the nominal size of each row and limits that are sizes, if the value is a size. If this \
                         is a form such as flatness, or a deviation, and its limit is one for that form or \
                         deviation, put 0 into the nominal column",
                    ),
                };
                write!(
                    f,
                    "{code}: {characteristic}: {looks}, so nothing is decided. Undo the import (journal.undo@1, first for \
                     what came after it) or take a new project, and import the file {instead}. With both files in one \
                     project nothing of it can be released"
                )
            }
            DecError::Journal(x) => write!(f, "{code}: {x}"),
            _ => f.write_str(code),
        }
    }
}

impl std::error::Error for DecError {}

impl From<ResultsError> for DecError {
    fn from(e: ResultsError) -> DecError {
        DecError::Project(e)
    }
}

impl From<RuleError> for DecError {
    fn from(e: RuleError) -> DecError {
        DecError::Rule(e)
    }
}

impl From<UecError> for DecError {
    fn from(_: UecError) -> DecError {
        DecError::Internal("uncertainty statement")
    }
}
