//! `check.record_decision@1`: the decision on a result, kept in the project (D-122).
//!
//! The caller states what `check.decide_result@1` takes, and the decision is worked out again from the
//! stored result; no verdict can be handed in. A decision is about one result, which it names by its
//! digest. It is out of date as soon as that result is replaced, voided or no longer answers what the
//! characteristic asks for, and it never moves to another result.
//!
//! None is overwritten: a reader sees the one in force and every earlier one of the same
//! characteristic and run, each with who asked for it.

use super::list::short;
use crate::chars::dprof::store::parse_principal;
use crate::evidence::{verdict, HOLDS_IF, JUDGED_ON, STATED_BY, VERDICT};
use fid_canon::CValue;
use fid_io_reg::Principal;
use fid_types::Digest;
use std::collections::BTreeMap;

pub const RECORD_DECISION_COMMAND: &str = "check.record_decision@1";
/// Most decisions that a row shows. The one in force is always among them.
pub const MOST_SHOWN: usize = 20;
/// The outcome of a result that nobody has decided on.
pub const NOT_EVALUATED: &str = "NOT_EVALUATED";
/// The outcome of a decision that is out of date.
pub const STALE: &str = "STALE";

fn text(s: &str) -> CValue {
    CValue::Str(s.to_owned())
}

fn obj<const N: usize>(items: [(&str, CValue); N]) -> CValue {
    CValue::Obj(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
}

fn get<'a>(v: &'a CValue, k: &str) -> Option<&'a CValue> {
    if let CValue::Obj(o) = v {
        o.get(k)
    } else {
        None
    }
}

fn str_of<'a>(v: &'a CValue, k: &str) -> Option<&'a str> {
    match get(v, k) {
        Some(CValue::Str(s)) => Some(s),
        _ => None,
    }
}

/// A stored decision.
#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    /// The journal entry that has it.
    pub entry: Digest,
    /// Who asked for it.
    pub by: Principal,
    /// The same in words, for an assistant with its name.
    pub who: String,
    pub run: String,
    pub char: String,
    /// The digest of the result that it is about.
    pub result: Digest,
    body: CValue,
}

/// The record of a decision for the journal. `record` is the result as
/// [`super::list::committed`] gives it, `digest` its digest, `command` the check that gave it, and
/// `answer` that of `check.decide_result@1`.
pub fn event(by: Principal, record: &CValue, digest: &Digest, command: &str, answer: CValue) -> CValue {
    let of = |k: &str| get(record, k).cloned().unwrap_or(CValue::Null);
    obj([
        ("algorithm", of("algorithm")),
        ("answer", answer),
        ("char", of("characteristic")),
        ("check", text(command)),
        ("kernel_version", of("kernel_version")),
        ("principal", text(by.as_str())),
        ("result", text(digest.as_str())),
        ("run", of("run")),
    ])
}

impl Decision {
    /// The decision in this record of a journal entry, or `None` if the record is not sound.
    pub fn read(body: &CValue, entry: Digest, who: &str) -> Option<Decision> {
        let answer = get(body, "answer")?;
        str_of(answer, "outcome")?;
        str_of(answer, "rule")?;
        Some(Decision {
            entry,
            by: parse_principal(str_of(body, "principal")?)?,
            who: who.to_owned(),
            run: str_of(body, "run")?.to_owned(),
            char: str_of(body, "char")?.to_owned(),
            result: Digest::parse(str_of(body, "result")?).ok()?,
            body: body.clone(),
        })
    }

    /// The record in the journal.
    pub fn body(&self) -> &CValue {
        &self.body
    }

    /// The outcome, the rule, the limits and everything that the decision rests on, as
    /// `check.decide_result@1` gives it.
    pub fn answer(&self) -> &CValue {
        get(&self.body, "answer").unwrap_or(&CValue::Null)
    }

    fn said(&self, k: &str) -> CValue {
        get(self.answer(), k).cloned().unwrap_or(CValue::Null)
    }

    /// What the decision rests on and the program cannot check, a sentence each.
    fn judged_on(&self) -> CValue {
        match self.said(JUDGED_ON) {
            CValue::Null => CValue::Arr(Vec::new()),
            v => v,
        }
    }

    /// What has to be true for a CONFORMS or a NONCONFORMS. A decision that was stored before this was
    /// told has it in general words.
    fn holds_if(&self) -> CValue {
        match (self.said(HOLDS_IF), str_of(self.answer(), "outcome")) {
            (CValue::Null, Some("CONFORMS" | "NONCONFORMS")) => {
                text("the surface between the points is as the calculation takes it to be, and what was stated with it is right")
            }
            (said, _) => said,
        }
    }

    fn verdict(&self) -> CValue {
        let holds = self.holds_if();
        let holds = if let CValue::Str(what) = &holds { Some(what.as_str()) } else { None };
        text(&verdict(str_of(self.answer(), "outcome").unwrap_or_default(), holds))
    }

    /// The number in `{"mm": x}` or the like, as a decimal text, and its unit.
    fn number(&self, k: &str) -> (CValue, CValue) {
        match self.said(k) {
            CValue::Obj(o) => match o.first_key_value() {
                Some((unit, CValue::Num(x))) => {
                    (text(&short(&format!("{x:.12}"))), text(if unit == "number" { "1" } else { unit }))
                }
                _ => (CValue::Null, CValue::Null),
            },
            CValue::Num(x) => (text(&short(&format!("{x:.12}"))), text("1")),
            _ => (CValue::Null, CValue::Null),
        }
    }

    /// Whether the two say the same on the same terms.
    fn agrees(&self, other: &Decision) -> bool {
        ["coverage_factor", "expanded_uncertainty", "outcome", "point_error", "rule", "uncertainty_of"]
            .iter()
            .all(|k| self.said(k) == other.said(k))
    }

    fn shown(&self, state: &str, when: Option<&String>) -> CValue {
        let (expanded, unit) = self.number("expanded_uncertainty");
        obj([
            ("algorithm", get(&self.body, "algorithm").cloned().unwrap_or(CValue::Null)),
            ("basis", self.said("basis")),
            ("by", text(self.by.as_str())),
            ("coverage_factor", self.number("coverage_factor").0),
            ("entry", text(self.entry.as_str())),
            (HOLDS_IF, self.holds_if()),
            (JUDGED_ON, self.judged_on()),
            ("kernel_version", get(&self.body, "kernel_version").cloned().unwrap_or(CValue::Null)),
            ("lower", self.number("lower_limit").0),
            (STATED_BY, self.said(STATED_BY)),
            ("outcome", self.said("outcome")),
            ("point_error", self.number("point_error").0),
            ("point_error_basis", self.said("point_error_basis")),
            ("reason", self.said("reason")),
            ("result", text(self.result.as_str())),
            ("rule", self.said("rule")),
            ("state", text(state)),
            ("uncertainty", expanded),
            ("uncertainty_of", self.said("uncertainty_of")),
            ("unit", unit),
            ("upper", self.number("upper_limit").0),
            (VERDICT, self.verdict()),
            ("when", when.map_or(CValue::Null, |w| text(w))),
            ("who", text(&self.who)),
        ])
    }
}

/// Puts what was decided into the finished row of the result with this digest. `all` has the decisions
/// on its characteristic and run in the order they were made, on whichever result. Gives the place of
/// the one that counts, if there is one.
pub fn decide_row(
    row: &mut CValue,
    digest: &Digest,
    all: &[Decision],
    times: &BTreeMap<Digest, String>,
) -> Option<usize> {
    let ended = match (str_of(row, "status"), get(row, "outdated")) {
        (Some("superseded"), _) => Some("result_superseded"),
        (Some("voided"), _) => Some("result_voided"),
        (_, Some(CValue::Bool(true))) => Some("changed_after_decision"),
        _ => None,
    };
    let last = all.iter().rposition(|d| d.result == *digest);
    let force = last.filter(|_| ended.is_none());
    let state = |i: usize, d: &Decision| match d {
        _ if Some(i) == force => "in_force",
        d if d.result != *digest || ended.is_some() => "out_of_date",
        _ => "replaced",
    };
    let mut order: Vec<usize> = (0..all.len()).rev().collect();
    order.sort_by_key(|i| Some(*i) != force);
    let decided = last.and_then(|i| all.get(i));
    let others = || all.iter().enumerate().filter(|(i, _)| Some(*i) != last).map(|(_, d)| d);
    let before = others().any(|d| decided.is_none_or(|now| !now.agrees(d)));
    let changed =
        others().any(|d| d.result == *digest && decided.is_some_and(|now| now.said("rule") != d.said("rule")));
    let shown = order.iter().take(MOST_SHOWN).filter_map(|i| {
        let d = all.get(*i)?;
        Some(d.shown(state(*i, d), times.get(&d.entry)))
    });
    let mut new = vec![
        ("decided_before", CValue::Bool(before)),
        ("decisions", CValue::Arr(shown.collect())),
        ("decisions_total", CValue::Num(all.len() as f64)),
        ("rule_changed_after_measurement", CValue::Bool(changed)),
    ];
    let undecided =
        str_of(row, "reason").is_some_and(|r| ["u_missing", "no_rule_bound", "unc_no_decision"].contains(&r));
    match (decided, ended) {
        (Some(d), None) => {
            new.extend([
                ("claimed", CValue::Bool(true)),
                ("coverage_factor", d.number("coverage_factor").0),
                ("decision", d.said("outcome")),
                (HOLDS_IF, d.holds_if()),
                // With the numbers of the decision, such as the error of a point.
                (JUDGED_ON, d.judged_on()),
                ("reason", d.said("reason")),
                ("rule", d.said("rule")),
                ("uncertainty", d.number("expanded_uncertainty").0),
                ("uncertainty_calculated", CValue::Null),
                ("uncertainty_class", text("UEC-1")),
                ("uncertainty_kind", text("declared")),
                ("uncertainty_reason", CValue::Null),
            ]);
        }
        (Some(_), Some(why)) => new.extend([("decision", text(STALE)), ("reason", text(why)), ("rule", CValue::Null)]),
        (None, _) if undecided => {
            new.extend([("decision", text(NOT_EVALUATED)), ("reason", text("not_decided_yet"))]);
        }
        (None, _) => {}
    }
    if let CValue::Obj(o) = row {
        o.extend(new.into_iter().map(|(k, v)| (k.to_owned(), v)));
    }
    force
}

/// The members of a row that nobody has decided on.
pub(super) fn none() -> [(&'static str, CValue); 5] {
    [
        ("decided_before", CValue::Bool(false)),
        ("decisions", CValue::Arr(Vec::new())),
        ("decisions_total", CValue::Num(0.0)),
        (HOLDS_IF, CValue::Null),
        ("rule_changed_after_measurement", CValue::Bool(false)),
    ]
}

/// The members of a stored decision in a row, with what they mean and whether they can be null.
pub(super) const SHOWN: [(&str, bool, &str); 24] = [
    ("algorithm", true, "The method that gave the value."),
    ("basis", false, "Where the uncertainty comes from, in the words of whoever stated it."),
    ("by", false, "Who asked for the decision: human, script or agent."),
    ("coverage_factor", true, "The coverage factor, a decimal text."),
    ("entry", false, "The journal entry of the decision."),
    (HOLDS_IF, true, "What has to be true for the outcome, to be read after \"if\"."),
    (JUDGED_ON, false, "What the decision rests on and the program cannot check, a sentence each."),
    ("kernel_version", true, "The version of the kernel that gave the value."),
    ("lower", true, "The lower limit that was used, a decimal text."),
    (STATED_BY, true, "Who stated that all points are from one setup: person, script or agent."),
    ("outcome", false, "CONFORMS, NONCONFORMS, INDETERMINATE or NOT_DECIDABLE."),
    ("point_error", true, "How far a measured point can be from the surface, in mm, a decimal text."),
    ("point_error_basis", true, "Where the error of a point comes from."),
    ("reason", true, "Why there was no decision, as a code."),
    ("result", false, "The digest of the result that was decided on."),
    ("rule", false, "The decision rule."),
    ("state", false, "in_force; replaced by a later decision on the same result; or out_of_date, because the result was replaced, voided or changed."),
    ("uncertainty", true, "The expanded uncertainty that was stated, a decimal text."),
    ("uncertainty_of", true, "What the uncertainty is that of."),
    ("unit", true, "The unit of the limits and the uncertainty."),
    ("upper", true, "The upper limit that was used, with the bonus, a decimal text."),
    (VERDICT, false, "The outcome with what has to be true for it, in one line."),
    ("when", true, "When it was recorded."),
    ("who", false, "The same as by in words; an assistant with its name, if it gave one."),
];

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn digest(n: u8) -> Digest {
        Digest::from_bytes([n; 32])
    }

    fn decision(n: u8, by: Principal, result: u8, rule: &str, outcome: &str) -> Decision {
        let record = obj([("characteristic", text("char:a")), ("run", text("run"))]);
        let mm = |x: f64| obj([("mm", CValue::Num(x))]);
        let answer = obj([
            ("basis", text("certificate")),
            ("coverage_factor", CValue::Num(2.0)),
            ("expanded_uncertainty", mm(0.004)),
            (JUDGED_ON, CValue::Arr(vec![text("Between the points is no dent.")])),
            ("outcome", text(outcome)),
            ("point_error", mm(0.002)),
            ("rule", text(rule)),
        ]);
        let body = event(by, &record, &digest(result), "check.eval_flatness@1", answer);
        Decision::read(&body, digest(n), by.as_str()).unwrap()
    }

    fn row(status: &str, outdated: bool) -> CValue {
        obj([
            ("decision", text("NOT_DECIDABLE")),
            ("outdated", CValue::Bool(outdated)),
            ("reason", text("u_missing")),
            ("status", text(status)),
        ])
    }

    /// The decision, its reason, the states of the decisions shown, `decided_before` and
    /// `rule_changed_after_measurement`.
    fn read(all: &[Decision], status: &str, outdated: bool) -> (String, String, Vec<String>, bool, bool) {
        let mut row = row(status, outdated);
        decide_row(&mut row, &digest(100), all, &BTreeMap::new());
        let of = |k: &str| str_of(&row, k).unwrap_or("").to_owned();
        let Some(CValue::Arr(shown)) = get(&row, "decisions") else { return Default::default() };
        let states = shown.iter().map(|d| str_of(d, "state").unwrap().to_owned()).collect();
        let is = |k: &str| get(&row, k) == Some(&CValue::Bool(true));
        (of("decision"), of("reason"), states, is("decided_before"), is("rule_changed_after_measurement"))
    }

    fn want(
        decision: &str,
        reason: &str,
        states: &[&str],
        before: bool,
        changed: bool,
    ) -> (String, String, Vec<String>, bool, bool) {
        let states = states.iter().map(|s| (*s).to_owned()).collect();
        (decision.to_owned(), reason.to_owned(), states, before, changed)
    }

    const SIMPLE: &str = "dr:simple-acceptance@1";
    const GUARD: &str = "dr:guard-band(r=1)@1";

    #[test]
    fn what_counts_and_what_a_reader_is_told() {
        use Principal::{Agent, Human, Script};
        let first = decision(1, Script, 100, GUARD, "NOT_DECIDABLE");
        let second = decision(2, Human, 100, SIMPLE, "CONFORMS");
        let agents = decision(3, Agent, 100, SIMPLE, "CONFORMS");
        let earlier = decision(4, Human, 99, SIMPLE, "NONCONFORMS");
        let is = |all: &[&Decision]| {
            let all: Vec<Decision> = all.iter().map(|d| (*d).clone()).collect();
            read(&all, "active", false)
        };
        assert_eq!(is(&[]), want("NOT_EVALUATED", "not_decided_yet", &[], false, false));
        assert_eq!(is(&[&second]), want("CONFORMS", "", &["in_force"], false, false));
        // That of an agent counts like any other (D-072), and the same said twice is no other attempt.
        assert_eq!(is(&[&agents]), want("CONFORMS", "", &["in_force"], false, false));
        assert_eq!(is(&[&second, &agents]), want("CONFORMS", "", &["in_force", "replaced"], false, false));
        // What a check says by itself, whether its characteristic asks for an uncertainty or for a rule.
        for reason in ["no_rule_bound", "unc_no_decision"] {
            let CValue::Obj(mut o) = row("active", false) else { panic!() };
            o.insert("reason".to_owned(), text(reason));
            let mut row = CValue::Obj(o);
            decide_row(&mut row, &digest(100), &[], &BTreeMap::new());
            assert_eq!(
                (str_of(&row, "decision"), str_of(&row, "reason")),
                (Some(NOT_EVALUATED), Some("not_decided_yet"))
            );
        }
        // Another rule until it fits: both are seen.
        assert_eq!(is(&[&first, &second]), want("CONFORMS", "", &["in_force", "replaced"], true, true));
        // A decision on the result before is not taken over, and is seen.
        assert_eq!(is(&[&earlier]), want("NOT_EVALUATED", "not_decided_yet", &["out_of_date"], true, false));
        assert_eq!(is(&[&earlier, &second]), want("CONFORMS", "", &["in_force", "out_of_date"], true, false));
        // Out of date with the result.
        let one = [second.clone()];
        for (status, outdated, why) in [
            ("active", true, "changed_after_decision"),
            ("superseded", false, "result_superseded"),
            ("voided", true, "result_voided"),
        ] {
            assert_eq!(read(&one, status, outdated), want("STALE", why, &["out_of_date"], false, false));
        }
    }

    /// The row and the decision in it say what the decision rests on. Without one, the row keeps what
    /// the check said.
    #[test]
    fn a_decision_says_what_it_rests_on() {
        let said = CValue::Arr(vec![text("Between the points is no dent.")]);
        let check = CValue::Arr(vec![text("What the check said.")]);
        let with = |all: &[Decision]| {
            let CValue::Obj(mut o) = row("active", false) else { panic!() };
            o.insert(JUDGED_ON.to_owned(), check.clone());
            let mut row = CValue::Obj(o);
            decide_row(&mut row, &digest(100), all, &BTreeMap::new());
            let Some(CValue::Arr(shown)) = get(&row, "decisions") else { panic!("{row:?}") };
            let shown: Vec<_> = shown.iter().map(|d| get(d, JUDGED_ON).cloned()).collect();
            (get(&row, JUDGED_ON).cloned(), shown)
        };
        assert_eq!(with(&[]), (Some(check.clone()), vec![]));
        let one = decision(1, Principal::Human, 100, SIMPLE, "CONFORMS");
        assert_eq!(with(&[one]), (Some(said.clone()), vec![Some(said)]));
    }

    /// Many attempts do not hide the one in force, nor that there were others.
    #[test]
    fn the_one_in_force_is_always_shown() {
        let mut all: Vec<_> = (2..60).map(|n| decision(n, Principal::Agent, 100, GUARD, "NOT_DECIDABLE")).collect();
        all.push(decision(1, Principal::Human, 100, SIMPLE, "CONFORMS"));
        let (outcome, _, states, before, _) = read(&all, "active", false);
        assert_eq!((outcome.as_str(), states.len(), states[0].as_str()), ("CONFORMS", MOST_SHOWN, "in_force"));
        assert!(before, "an agent that tries rules is seen");
    }

    #[test]
    fn a_damaged_decision_is_not_read() {
        let good = decision(1, Principal::Human, 100, SIMPLE, "CONFORMS");
        for k in ["answer", "char", "principal", "result", "run"] {
            let CValue::Obj(mut o) = good.body().clone() else { return };
            o.remove(k);
            assert_eq!(Decision::read(&CValue::Obj(o), digest(1), "a person"), None, "{k}");
        }
    }
}
