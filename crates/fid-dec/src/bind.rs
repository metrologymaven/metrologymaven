//! Choosing rules: the plans of the write commands. Nothing is committed here.

use crate::resolve::{resolve_for, RuleBook};
use crate::store::{DecEvent, Marked, Rules, Target, MAX_TARGETS};
use crate::DecError;
use fid_kdec::rule::RuleRef;
use fid_unc::model_store::AuthorKind;
use fid_unc::results::{plan_of, Characteristic, Removed, Results, ResultsError};
use std::collections::{BTreeMap, BTreeSet};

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

/// What a call names: characteristics, or the default of a plan.
#[derive(Debug, Clone, Copy)]
pub struct Named<'a> {
    /// The characteristics.
    pub chars: &'a [String],
    /// Whether the default of a plan is meant.
    pub plan_default: bool,
    /// Which plan, needed as soon as the project has several.
    pub plan: Option<&'a str>,
}

/// The targets of a call: characteristics that exist, each once, or one plan.
fn targets(named: Named<'_>, results: &dyn Results) -> Result<Vec<Target>, DecError> {
    let Named { chars, plan_default, plan } = named;
    if plan_default != chars.is_empty() {
        return Err(DecError::BadParams { detail: "give either chars or plan_default" });
    }
    if plan_default {
        let mut plans = results.plans()?;
        let chosen = match plan {
            Some(p) => plans.into_iter().find(|x| x == p).ok_or(DecError::PlanNotFound)?,
            None if plans.len() > 1 => return Err(ResultsError::InSeveralPlans { places: plans }.into()),
            None => plans.pop().ok_or(DecError::PlanNotFound)?,
        };
        return Ok(vec![Target::Plan(chosen)]);
    }
    if plan.is_some() {
        return Err(DecError::BadParams { detail: "plan goes with plan_default" });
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
            Target::Plan(plan) => {
                let all = results.characteristics()?;
                out.extend(all.into_iter().filter(|id| plan_of(id) == plan && rules.of_characteristic(id).is_none()));
            }
        }
    }
    Ok(out)
}

/// The results of removed stages, by characteristic, that `reached` says the call decides.
fn removed(results: &dyn Results, reached: &dyn Fn(&str) -> bool) -> Result<BTreeMap<String, Vec<Removed>>, DecError> {
    let mut out: BTreeMap<String, Vec<Removed>> = BTreeMap::new();
    for r in results.removed()?.into_iter().filter(|r| reached(&r.characteristic)) {
        out.entry(r.characteristic.clone()).or_default().push(r);
    }
    Ok(out)
}

/// Whether the targets decide the rule of a characteristic. It need not have results now.
fn reaches(targets: &[Target], rules: &Rules, id: &str) -> bool {
    targets.iter().any(|t| match t {
        Target::Characteristic(c) => c == id,
        Target::Plan(plan) => plan_of(id) == plan && rules.of_characteristic(id).is_none(),
    })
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
    named: Named<'_>,
    rule: &str,
    author: Author,
    new_id: NewId<'_>,
) -> Result<DecEvent, DecError> {
    let rule = book.named(rule)?.rule_ref();
    let targets = targets(named, results)?;
    for id in affected(&targets, rules, results)? {
        if !results.characteristic(&id)?.results.is_empty() {
            return Err(DecError::ResultsExist { characteristic: id });
        }
    }
    if let Some((characteristic, _)) = removed(results, &|id| reaches(&targets, rules, id))?.pop_first() {
        return Err(DecError::ResultsExist { characteristic });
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

/// A mark for each result of `characteristics` that `rule` decides from now on and did not before, and for each of
/// `gone`, which would be decided otherwise if it came back.
fn marks(
    rules: &Rules,
    results: &dyn Results,
    characteristics: Vec<String>,
    gone: BTreeMap<String, Vec<Removed>>,
    rule: &RuleRef,
) -> Result<Vec<Marked>, DecError> {
    let mut out: Vec<Marked> = Vec::new();
    for id in characteristics {
        let characteristic = results.characteristic(&id)?;
        for result in &characteristic.results {
            let old = resolve_for(rules, &characteristic, results.is_transcribed(result)?)?.rule.map(|(rule, _)| rule);
            if old.as_ref() != Some(rule) {
                let digests = results.digests(result)?.into_iter().collect();
                out.push(Marked { characteristic: id.clone(), result: result.clone(), old_rule: old, digests });
            }
        }
    }
    let mut there: BTreeMap<String, usize> = out.iter().enumerate().map(|(i, m)| (m.result.clone(), i)).collect();
    for (id, all) in gone {
        // Only the ID and the origin choose a rule, and what is stored in a project comes from another program.
        let characteristic = Characteristic {
            id: id.clone(),
            quantity: None,
            dialect: None,
            results: Vec::new(),
            part_unclear: false,
            limits_differ: false,
        };
        let old = resolve_for(rules, &characteristic, true)?.rule.map(|(rule, _)| rule);
        if old.as_ref() == Some(rule) {
            continue;
        }
        for r in all {
            // The same result can be there in another stage. Then it has one mark that knows both.
            if let Some(mark) = there.get(&r.id).and_then(|i| out.get_mut(*i)) {
                mark.digests.extend(r.known_as);
                continue;
            }
            there.insert(r.id.clone(), out.len());
            let digests = r.known_as.into_iter().collect();
            out.push(Marked { characteristic: id.clone(), result: r.id, old_rule: old.clone(), digests });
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
    named: Named<'_>,
    rule: &str,
    reason: Option<&str>,
    author: Author,
    new_id: NewId<'_>,
) -> Result<DecEvent, DecError> {
    let reason = reason_of(reason)?.ok_or(DecError::ReasonRequired)?;
    let rule = book.named(rule)?.rule_ref();
    let targets = targets(named, results)?;
    let unchanged = |t: &Target| rules.of(t).is_some_and(|b| b.rule == rule);
    if targets.iter().all(unchanged) {
        return Err(DecError::RuleUnchanged);
    }
    let gone = removed(results, &|id| reaches(&targets, rules, id))?;
    let marks = marks(rules, results, affected(&targets, rules, results)?, gone, &rule)?;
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
    let found = rules.binding(binding).ok_or(DecError::BindingNotFound)?;
    if !found.is_proposal() {
        return Err(DecError::NotAProposal);
    }
    Ok(DecEvent::Adopt { binding: binding.to_owned(), author_kind: author.kind, by: author.by, branch: author.branch })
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
    let rule = book.named(rule)?.rule_ref();
    let previous = rules.tenant_default().cloned();
    if previous.as_ref() == Some(&rule) {
        return Err(DecError::RuleUnchanged);
    }
    let reason = reason_of(reason)?;
    // A default of the plan goes before that of the tenant.
    let own = |id: &str| rules.of_characteristic(id).is_some() || rules.plan_default(id).is_some();
    let reached = results.characteristics()?.into_iter().filter(|id| !own(id)).collect();
    let marks = marks(rules, results, reached, removed(results, &|id| !own(id))?, &rule)?;
    let change = match reason {
        Some(reason) => Some((reason.to_owned(), marks)),
        None if marks.is_empty() => None,
        None => return Err(DecError::ReasonRequired),
    };
    Ok(DecEvent::Default { previous, rule, change, author_kind: author.kind, by: author.by, branch: author.branch })
}
