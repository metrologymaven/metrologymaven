//! The checks of tolerances in a report: each with its value, its limits and what was decided on it. They are
//! the rows of `gdt.list_results@1`, and nothing here is worked out again. A check that nobody has decided on,
//! or whose decision could not be made, is in the table like any other and says why.

use crate::gdt::{project_results, ProjectResult};
use fid_bus::error::BusError;
use fid_bus::handler::StateView;
use fid_canon::CValue::{self, Arr, Obj, Str};
use fid_inbox::EntrySource;
use fid_project::{Hierarchy, Uuid};
use fid_project_cmd::BusView;
use fid_types::Digest;
use std::collections::BTreeSet;

/// One check, in the words of the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Check {
    /// The name of the characteristic with its kind, such as `1 (Flatness)`.
    pub name: String,
    pub part: String,
    pub run: String,
    pub value: String,
    pub uncertainty: String,
    pub limits: String,
    /// As the answer to the decision has it, such as `CONFORMS`.
    pub outcome: String,
    /// What has to be true for the outcome, to be read after "if".
    pub holds_if: Option<String>,
    /// Why there is no decision, a sentence each.
    pub why: Vec<String>,
    /// What the value and the decision rest on, a sentence each.
    pub rests: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Checks {
    pub all: Vec<Check>,
    /// What a reader should know about all of them.
    pub notes: Vec<String>,
}

fn get<'a>(value: &'a CValue, key: &str) -> Option<&'a CValue> {
    match value {
        Obj(o) => o.get(key),
        _ => None,
    }
}

fn text(value: &CValue, key: &str) -> Option<String> {
    match get(value, key) {
        Some(Str(s)) => Some(s.clone()),
        _ => None,
    }
}

fn sentences(value: &CValue, key: &str) -> Vec<String> {
    let Some(Arr(all)) = get(value, key) else { return vec![] };
    all.iter().filter_map(|s| if let Str(s) = s { Some(s.clone()) } else { None }).collect()
}

/// The words for an outcome: the code of the answer, and what it means where that is no decision, or what has
/// to be true for it where it is one.
pub(super) fn words(outcome: &str, holds_if: Option<&str>) -> String {
    let means = match outcome {
        "NOT_DECIDABLE" => "not decided",
        "NOT_EVALUATED" => "not decided yet",
        "STALE" => "out of date",
        _ => return holds_if.map_or_else(|| outcome.to_owned(), |what| format!("{outcome}, if {what}")),
    };
    format!("{outcome} ({means})")
}

/// A reason that comes without a sentence of its own.
fn reason(code: &str) -> String {
    match code {
        "not_decided_yet" => "Nobody has recorded a decision on this value.".to_owned(),
        "changed_after_decision" => {
            "The characteristic, its datums or the rules were changed after the decision. The check has to run again."
                .to_owned()
        }
        "result_voided" => "The value was declared void.".to_owned(),
        code => format!("The reason is {code}."),
    }
}

/// The reasons of the decision in force in the sentences of its answer, else that of the row.
fn why(result: &ProjectResult) -> Vec<String> {
    let answer = result.in_force.and_then(|i| result.decisions.get(i)).map(|d| d.answer());
    let gaps = match answer.and_then(|a| get(a, "not_proven")) {
        Some(Arr(gaps)) => gaps.iter().filter_map(|gap| text(gap, "text")).collect(),
        _ => vec![],
    };
    if !gaps.is_empty() {
        return gaps;
    }
    text(&result.row, "reason").map(|code| reason(&code)).into_iter().collect()
}

fn rests(result: &ProjectResult) -> Vec<String> {
    let row = &result.row;
    let mut out = Vec::new();
    if let Some(decision) = result.in_force.and_then(|i| result.decisions.get(i)) {
        let rule = text(row, "rule").map_or_else(String::new, |rule| format!(" with the rule {rule}"));
        out.push(format!("Decided by {}{rule}.", decision.who));
        if let Some(basis) = text(decision.answer(), "basis") {
            out.push(format!("Source of the uncertainty, as stated: {basis}."));
        }
        if let Some(basis) = text(decision.answer(), "point_error_basis") {
            out.push(format!("Source of the error of a point, as stated: {basis}."));
        }
    }
    out.extend(sentences(row, "judged_on"));
    let set = |key: &str| get(row, key) == Some(&CValue::Bool(true));
    if set("provisional") {
        out.push("The rules behind the value were not reviewed by an expert (interpretation: provisional).".to_owned());
    }
    for (key, says) in [
        ("decided_before", "There was another decision before, on other terms or with another outcome."),
        ("rule_changed_after_measurement", "It was decided with another rule before."),
        ("outdated", "The characteristic, its datums or the rules were changed after the check."),
        ("kernel_unreleased", "The program that calculated it is not a released one."),
    ] {
        if set(key) {
            out.push(says.to_owned());
        }
    }
    out
}

fn limits(row: &CValue) -> String {
    let unit = text(row, "unit").filter(|u| u != "1").map_or_else(String::new, |u| format!(" {u}"));
    let said = match (text(row, "lower"), text(row, "upper")) {
        (Some(low), Some(high)) => format!("{low} to {high}{unit}"),
        (Some(low), None) => format!("at least {low}{unit}"),
        (None, Some(high)) => format!("at most {high}{unit}"),
        (None, None) => return "none as numbers".to_owned(),
    };
    match text(row, "bonus").filter(|b| b != "0") {
        Some(bonus) => format!("{said}, with a bonus of {bonus}{unit}"),
        None => said,
    }
}

impl Check {
    fn of(result: &ProjectResult, label: &dyn Fn(&str) -> String) -> Check {
        let row = &result.row;
        let unit = text(row, "unit").filter(|u| u != "1").map_or_else(String::new, |u| format!(" {u}"));
        let with_unit = |key: &str| text(row, key).map(|n| format!("{n}{unit}"));
        let name = text(row, "label").or_else(|| text(row, "char")).unwrap_or_else(|| result.id.clone());
        let uncertainty = match (with_unit("uncertainty"), text(row, "coverage_factor")) {
            (Some(u), Some(k)) => format!("{u} (k = {k})"),
            (Some(u), None) => u,
            (None, _) => "not stated".to_owned(),
        };
        Check {
            name: text(row, "kind").map_or_else(|| name.clone(), |kind| format!("{name} ({kind})")),
            part: text(row, "part").map_or_else(String::new, |id| label(&id)),
            run: result.run.as_deref().map_or_else(String::new, label),
            value: with_unit("value").unwrap_or_else(|| "none".to_owned()),
            uncertainty,
            limits: limits(row),
            outcome: text(row, "decision").unwrap_or_else(|| "NOT_EVALUATED".to_owned()),
            holds_if: text(row, "holds_if"),
            why: why(result),
            rests: rests(result),
        }
    }
}

/// The checks that count, in the order they were made. The ones that a later check replaced and those declared
/// void are counted in a note. With `before`, only the checks that came after that many events of the project: those
/// of a program run, whose report shows nothing of the recorded part (D-125).
pub(super) fn read(view: &dyn StateView, entries: &dyn EntrySource, before: Option<usize>) -> Result<Checks, BusError> {
    let mut found = project_results(view, None, entries)?;
    if let Some(before) = before {
        let own = view.project_events().get(before..).unwrap_or_default();
        let own: BTreeSet<Digest> = own.iter().map(|(entry, _)| Digest::from_bytes(entry.0)).collect();
        found.rows.retain(|r| own.contains(&r.entry));
    }
    let bus = BusView(view);
    // A run has no name, and an ID that nobody can look up stays as it is.
    let label = |id: &str| {
        let named = Uuid::parse(id).ok().and_then(|id| Hierarchy::new(&bus).get(&id).ok().flatten());
        named.as_ref().and_then(|c| c.label()).map_or_else(|| id.to_owned(), |l| l.as_untrusted_str().to_owned())
    };
    // They are about the whole project.
    let mut notes = if before.is_none() { std::mem::take(&mut found.notice) } else { vec![] };
    for (status, says) in [("superseded", "replaced by a later check"), ("voided", "declared void")] {
        match found.rows.iter().filter(|r| r.status == status).count() {
            0 => {}
            1 => notes.push(format!("1 value that was {says} is not shown.")),
            n => notes.push(format!("{n} values that were {says} are not shown.")),
        }
    }
    let accepted: BTreeSet<&str> = found.rows.iter().filter_map(|r| r.rules_accepted_by.as_deref()).collect();
    notes
        .extend(accepted.iter().map(|who| format!("The evaluation rules were accepted by {who}, which is no review.")));
    let all = found.rows.iter().filter(|r| r.status == "active").map(|r| Check::of(r, &label)).collect();
    Ok(Checks { all, notes })
}

impl Checks {
    /// How many checks have which outcome, the worst first and one kind in a line.
    pub fn first(&self) -> Vec<String> {
        let one = |[one, more]: [&str; 2], is: &dyn Fn(&str) -> bool| {
            let sure = |c: &Check| !is(&c.outcome) || c.holds_if.is_none();
            let and = if self.all.iter().all(sure) { "." } else { ". What has to be true for that is in the table." };
            let names: Vec<&str> = self.all.iter().filter(|c| is(&c.outcome)).map(|c| c.name.as_str()).collect();
            let says = if names.len() == 1 { one } else { more };
            let checked = if self.all.len() == 1 { "check" } else { "checks" };
            (!names.is_empty())
                .then(|| format!("{} of {} {checked} {says}: {}{and}", names.len(), self.all.len(), names.join(", ")))
        };
        let decided = ["CONFORMS", "NONCONFORMS"];
        [
            one(["does not conform", "do not conform"], &|o| o == "NONCONFORMS"),
            one(["has no decision", "have no decision"], &|o| !decided.contains(&o)),
            one(["conforms", "conform"], &|o| o == "CONFORMS"),
        ]
        .into_iter()
        .flatten()
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_lines_name_every_check_once_and_the_worst_first() {
        let check = |name: &str, outcome: &str| Check {
            name: name.to_owned(),
            part: String::new(),
            run: String::new(),
            value: String::new(),
            uncertainty: String::new(),
            limits: String::new(),
            outcome: outcome.to_owned(),
            holds_if: None,
            why: vec![],
            rests: vec![],
        };
        let all = vec![
            check("1", "CONFORMS"),
            check("2", "NOT_DECIDABLE"),
            check("3", "NONCONFORMS"),
            check("4", "INDETERMINATE"),
            check("5", "STALE"),
        ];
        let said = Checks { all, notes: vec![] }.first();
        let want = [
            "1 of 5 checks does not conform: 3.",
            "3 of 5 checks have no decision: 2, 4, 5.",
            "1 of 5 checks conforms: 1.",
        ];
        assert_eq!(said, want);
        assert!(Checks::default().first().is_empty());
    }
}
