//! Which rule applies to a result, and who chose it.

use crate::store::Rules;
use crate::DecError;
use fid_kdec::rule::{DecError as RuleError, DecisionRule, RuleParams, RuleRef};
use fid_kdec::Catalog;
use fid_unc::model_store::AuthorKind;
use fid_unc::results::{Basis, Characteristic, Dialect, ResultFacts};

/// The tag of the dialect defaults.
pub const DIALECT_DEFAULTS: &str = "dr-dialect-defaults@1";
/// The rule of a transcribed result that nobody chose a rule for.
pub const AS_REPORTED: &str = "dr:as-reported-by-source@1";

/// The table `dr-dialect-defaults@1`. ASME has no default: there a rule has to be chosen
/// [unverified against the current edition of ASME B89.7.3.1].
fn dialect_default(dialect: Dialect) -> Option<&'static str> {
    match dialect {
        Dialect::IsoGps => Some("dr:iso14253-1:2017/default@1"),
        Dialect::Asme => None,
    }
}

/// The level that gave a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// The binding of the characteristic.
    CharBinding,
    /// The default of the plan.
    PlanDefault,
    /// The default of the tenant.
    TenantDefault,
    /// The default of the dialect.
    DialectDefault,
    /// The label of the program a transcribed result comes from.
    Transcription,
}

impl Level {
    /// Wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Level::CharBinding => "char_binding",
            Level::PlanDefault => "plan_default",
            Level::TenantDefault => "tenant_default",
            Level::DialectDefault => "dialect_default",
            Level::Transcription => "transcription",
        }
    }
}

/// The rules a call can name: the built-in catalog and the customer rules of the tenant.
#[derive(Debug, Clone)]
pub struct RuleBook {
    builtin: Catalog,
    customer: Vec<DecisionRule>,
}

impl RuleBook {
    /// The built-in catalog with `customer` rules, which must have distinct references.
    pub fn new(mut customer: Vec<DecisionRule>) -> Result<RuleBook, DecError> {
        customer.sort_by_key(|r| r.rule_ref().to_string());
        if customer.windows(2).any(|w| matches!(w, [a, b] if a.rule_ref() == b.rule_ref())) {
            return Err(DecError::Rule(RuleError::DuplicateRule));
        }
        Ok(RuleBook { builtin: Catalog::builtin()?, customer })
    }

    /// The built-in rules, then the customer rules.
    pub fn rules(&self) -> impl Iterator<Item = &DecisionRule> {
        self.builtin.rules().iter().chain(&self.customer)
    }

    /// The rule of a reference.
    pub fn get(&self, rule: &RuleRef) -> Result<DecisionRule, DecError> {
        if rule.id.is_customer() {
            let found = self.customer.iter().find(|r| r.rule_ref() == *rule);
            return found.cloned().ok_or(DecError::Rule(RuleError::NotInCatalog));
        }
        Ok(self.builtin.resolve(rule)?)
    }

    /// The rule a call names as `dr:<id>@<version>`, complete enough to decide with: a guard band
    /// needs its factor, `dr:guard-band(r=1)@1`.
    pub fn named(&self, text: &str) -> Result<DecisionRule, DecError> {
        let rule = self.get(&RuleRef::parse(text)?)?;
        if matches!(rule.params(), RuleParams::GuardBand { r: None }) {
            return Err(DecError::Rule(RuleError::InvalidRule { param: "r" }));
        }
        Ok(rule)
    }
}

/// The rule of a result (REQ-UNC.DEC.DEFAULT-001).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    /// The rule, with the level that gave it. `None`: the result cannot be decided.
    pub rule: Option<(RuleRef, Level)>,
    /// Who chose it for the characteristic, the plan or the tenant, by kind and name.
    pub author: Option<(AuthorKind, String)>,
}

/// The rule for `result`.
pub fn resolve(rules: &Rules, result: &ResultFacts) -> Result<Resolution, DecError> {
    resolve_for(rules, &result.characteristic, matches!(result.basis, Basis::Transcribed { .. }))
}

/// The rule for a result of `characteristic`, transcribed from another program or evaluated here.
pub fn resolve_for(rules: &Rules, characteristic: &Characteristic, transcribed: bool) -> Result<Resolution, DecError> {
    for (binding, level) in [
        (rules.of_characteristic(&characteristic.id), Level::CharBinding),
        (rules.plan_default(&characteristic.id), Level::PlanDefault),
    ] {
        if let Some(b) = binding {
            return Ok(Resolution { rule: Some((b.rule.clone(), level)), author: Some((b.author_kind, b.by.clone())) });
        }
    }
    let chosen = |rule: RuleRef, level| Resolution { rule: Some((rule, level)), author: None };
    if let Some(rule) = rules.tenant_default() {
        let author = rules.tenant_author().cloned();
        return Ok(Resolution { author, ..chosen(rule.clone(), Level::TenantDefault) });
    }
    let fixed = match (transcribed, characteristic.dialect) {
        (true, _) => Some((AS_REPORTED, Level::Transcription)),
        (false, Some(d)) => dialect_default(d).map(|r| (r, Level::DialectDefault)),
        (false, None) => None,
    };
    Ok(match fixed {
        Some((rule, level)) => chosen(RuleRef::parse(rule)?, level),
        None => Resolution { rule: None, author: None },
    })
}
