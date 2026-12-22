//! Choosing rules: the plans of the write commands. Nothing is committed here.

use crate::resolve::{resolve_for, RuleBook};
use crate::store::{DecEvent, Marked, Rules, Target, MAX_TARGETS};
use crate::DecError;
use fid_kdec::rule::RuleRef;
use fid_unc::model_store::AuthorKind;
use fid_unc::results::Results;
use std::collections::BTreeSet;

/// Longest reason of a change, in characters.
pub const MAX_REASON_CHARS: usize = 2000;

/// Who writes, and where.
#[derive(Debug, Clone)]
pub struct Author {
    /// The author principal kind.
    pub kind: AuthorKind,
    /// The bus-derived principal identity.
    pub by: String,
    /// The branch.
    pub branch: String,
}

/// The targets of a call: characteristics that exist, each once, or the plan.
fn targets(chars: &[String], plan: bool, results: &dyn Results) -> Result<Vec<Target>, DecError> {
    if plan != chars.is_empty() {
        return Err(DecError::BadParams { detail: "give either chars or plan_default" });
    }
    if plan {
        return Ok(vec![Target::Plan]);
    }
    if chars.len() > MAX_TARGETS {
        return Err(DecError::BadParams { detail: "too many characteristics" });
    }
    // A set, so the event does not depend on the order of the call.
    let mut out = BTreeSet::new();
    for id in chars {
        if !out.insert(Target::Characteristic(results.characteristic(id)?.id)) {
            return Err(DecError::BadParams { detail: "a characteristic is named twice" });
        }
    }
    Ok(out.into_iter().collect())
}

/// The characteristics whose rule the targets decide.
fn affected(targets: &[Target], rules: &Rules, results: &dyn Results) -> Result<Vec<String>, DecError> {
    let mut out = Vec::new();
    for t in targets {
        match t {
            Target::Characteristic(id) => out.push(id.clone()),
            Target::Plan => {
                let all = results.characteristics()?;
                out.extend(all.into_iter().filter(|id| rules.of_characteristic(id).is_none()));
            }
        }
    }
    Ok(out)
}

/// Draws one binding ID.
pub type NewId<'a> = &'a mut dyn FnMut() -> Result<String, String>;

fn with_ids(targets: Vec<Target>, new_id: NewId<'_>) -> Result<Vec<(Target, String)>, DecError> {
    targets.into_iter().map(|t| Ok((t, new_id().map_err(DecError::Journal)?))).collect()
}

/// The event of `decide.bind_rule@1`: refused as soon as one characteristic has a result.
#[allow(clippy::too_many_arguments)]
pub fn bind(
    rules: &Rules,
    book: &RuleBook,
    results: &dyn Results,
    chars: &[String],
    plan: bool,
    rule: &str,
    author: Author,
    new_id: NewId<'_>,
) -> Result<DecEvent, DecError> {
    let rule = book.named(rule)?.rule_ref();
    let targets = targets(chars, plan, results)?;
    for id in affected(&targets, rules, results)? {
        if !results.characteristic(&id)?.results.is_empty() {
            return Err(DecError::ResultsExist { characteristic: id });
        }
    }
    let Author { kind, by, branch } = author;
    Ok(DecEvent::Bind { bindings: with_ids(targets, new_id)?, rule, change: None, author_kind: kind, by, branch })
}

/// The reason of a change, without which there is none.
fn reason_of(reason: Option<&str>) -> Result<Option<&str>, DecError> {
    let reason = reason.filter(|r| !r.trim().is_empty());
    if reason.is_some_and(|r| r.chars().count() > MAX_REASON_CHARS) {
        return Err(DecError::BadParams { detail: "the reason is longer than 2000 characters" });
    }
    Ok(reason)
}

/// A mark for each result of `characteristics` that `rule` decides from now on and did not before.
fn marks(
    rules: &Rules,
    results: &dyn Results,
    characteristics: Vec<String>,
    rule: &RuleRef,
) -> Result<Vec<Marked>, DecError> {
    let mut out = Vec::new();
    for id in characteristics {
        let characteristic = results.characteristic(&id)?;
        for result in &characteristic.results {
            let old = resolve_for(rules, &characteristic, results.is_transcribed(result)?)?.rule.map(|(rule, _)| rule);
            if old.as_ref() != Some(rule) {
                out.push((id.clone(), result.clone(), old));
            }
        }
    }
    Ok(out)
}

/// The event of `decide.change_rule@1`: a mark for each existing result, with the rule it had.
#[allow(clippy::too_many_arguments)]
pub fn change(
    rules: &Rules,
    book: &RuleBook,
    results: &dyn Results,
    chars: &[String],
    plan: bool,
    rule: &str,
    reason: Option<&str>,
    author: Author,
    new_id: NewId<'_>,
) -> Result<DecEvent, DecError> {
    let reason = reason_of(reason)?.ok_or(DecError::ReasonRequired)?;
    let rule = book.named(rule)?.rule_ref();
    let targets = targets(chars, plan, results)?;
    let unchanged = |t: &Target| rules.of(t).is_some_and(|b| b.rule == rule);
    if targets.iter().all(unchanged) {
        return Err(DecError::RuleUnchanged);
    }
    let marks = marks(rules, results, affected(&targets, rules, results)?, &rule)?;
    let Author { kind, by, branch } = author;
    Ok(DecEvent::Bind {
        bindings: with_ids(targets, new_id)?,
        rule,
        change: Some((reason.to_owned(), marks)),
        author_kind: kind,
        by,
        branch,
    })
}

/// The event of `decide.adopt_rule@1`.
pub fn adopt(rules: &Rules, binding: &str, author: Author) -> Result<DecEvent, DecError> {
    if author.kind != AuthorKind::Human {
        return Err(DecError::PrincipalNotHuman);
    }
    let found = rules.binding(binding).ok_or(DecError::BindingNotFound)?;
    if !found.is_proposal() {
        return Err(DecError::NotAProposal);
    }
    Ok(DecEvent::Adopt { binding: binding.to_owned(), by: author.by, branch: author.branch })
}

/// The event of `decide.set_default_rule@1`. If results are decided otherwise because of it, it needs
/// a reason and marks them, as a change does.
pub fn set_default(
    rules: &Rules,
    book: &RuleBook,
    results: &dyn Results,
    rule: &str,
    reason: Option<&str>,
    author: Author,
) -> Result<DecEvent, DecError> {
    if author.kind != AuthorKind::Human {
        return Err(DecError::PrincipalNotHuman);
    }
    let rule = book.named(rule)?.rule_ref();
    let previous = rules.tenant_default().cloned();
    if previous.as_ref() == Some(&rule) {
        return Err(DecError::RuleUnchanged);
    }
    let reason = reason_of(reason)?;
    // A default of the plan goes before that of the tenant.
    let reached = if rules.plan_default().is_some() { Vec::new() } else { affected(&[Target::Plan], rules, results)? };
    let marks = marks(rules, results, reached, &rule)?;
    let change = match reason {
        Some(reason) => Some((reason.to_owned(), marks)),
        None if marks.is_empty() => None,
        None => return Err(DecError::ReasonRequired),
    };
    Ok(DecEvent::Default { previous, rule, change, by: author.by, branch: author.branch })
}
