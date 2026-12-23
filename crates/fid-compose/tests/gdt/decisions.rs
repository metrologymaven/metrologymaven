//! Decisions that are kept in the project (D-122): what counts, for which result, and what of the
//! others a reader sees.

use super::one_state::{array, case, deciding, edit, flag, Case};
use super::*;

const RECORD: &str = "check.record_decision@1";
const GUARD: &str = "dr:guard-band(r=1)@1";

/// [`deciding`] with another rule.
fn under(c: &Case, rule: &str) -> Vec<(&'static str, CValue)> {
    let mut params = deciding(&c.char, &c.run);
    for (k, v) in &mut params {
        if *k == "rule" {
            *v = s(rule);
        }
    }
    params
}

fn rows(t: &mut Track) -> Vec<CValue> {
    array(&ok(t, "gdt.list_results@1", &[]), "results")
}

fn states(row: &CValue) -> Vec<String> {
    array(row, "decisions").iter().map(|d| id(d, "state")).collect()
}

fn marks(row: &CValue) -> Vec<String> {
    array(row, "marks").into_iter().map(|m| if let CValue::Str(m) = m { m } else { panic!("{m:?}") }).collect()
}

/// The outcome in the list and its reason.
fn shown(row: &CValue) -> (String, Option<String>) {
    (id(row, "decision"), text_at(row, &["reason"]))
}

/// A trial leaves nothing behind and says so. A recorded decision is in the list with all that it rests
/// on, also for the next session, and is the same as the trial.
#[test]
fn a_recorded_decision_is_in_the_list_and_a_trial_is_not() {
    let c = case("gdt-dec-list");
    let mut t = open(&c.base, true);
    c.check(&mut t);
    let undecided = ("NOT_EVALUATED".to_owned(), Some("not_decided_yet".to_owned()));
    assert_eq!(shown(&rows(&mut t)[0]), undecided);

    let trial = ok(&mut t, "check.decide_result@1", &deciding(&c.char, &c.run));
    assert_eq!((id(&trial, "outcome").as_str(), flag(&trial, "stored")), ("CONFORMS", false));
    assert!(id(&trial, "stored_note").contains("check.record_decision"), "{trial:?}");
    assert_eq!(shown(&rows(&mut t)[0]), undecided);

    let kept = ok(&mut t, RECORD, &deciding(&c.char, &c.run));
    assert!(flag(&kept, "stored"), "{kept:?}");
    let holds = id(&kept, "holds_if");
    assert_eq!(
        holds,
        "the surface between the points only leans, bows and twists, and what was stated with it is right"
    );
    for k in ["outcome", "holds_if", "reason", "rule", "value", "upper_limit", "judged_on", "one_setup_stated_by"] {
        assert_eq!(member(&kept, &[k]), member(&trial, &[k]), "{k}");
    }
    let before = rows(&mut t);
    drop(t);
    let mut t = open(&c.base, false);
    let [row] = &rows(&mut t)[..] else { panic!() };
    assert_eq!(*row, before[0]);
    assert_eq!(shown(row), ("CONFORMS".to_owned(), None));
    let is = |v: &CValue, all: &[(&str, &str)]| {
        for (k, want) in all {
            assert_eq!(text_at(v, &[k]).as_deref(), Some(*want), "{k} {v:?}");
        }
    };
    let rule = "dr:simple-acceptance@1";
    is(
        row,
        &[
            ("holds_if", &holds),
            ("uncertainty", "0.0002"),
            ("uncertainty_kind", "declared"),
            ("coverage_factor", "2"),
            ("rule", rule),
        ],
    );
    assert!(flag(row, "claimed") && !flag(row, "decided_before") && !flag(row, "rule_changed_after_measurement"));
    assert!(!marks(row).contains(&"uncertainty_unknown".to_owned()), "{row:?}");
    let [one] = &array(row, "decisions")[..] else { panic!("{row:?}") };
    is(
        one,
        &[
            ("state", "in_force"),
            ("by", "human"),
            ("outcome", "CONFORMS"),
            ("rule", rule),
            ("upper", "0.012"),
            ("uncertainty", "0.0002"),
            ("point_error", "0.0001"),
            ("basis", "certificate of the machine"),
            ("point_error_basis", "test certificate of the machine, 20.1 degC"),
            ("one_setup_stated_by", "person"),
            ("result", &id(row, "digest")),
        ],
    );
    assert!(
        id(one, "when").ends_with('Z') && !id(one, "algorithm").is_empty() && !id(one, "kernel_version").is_empty()
    );
}

/// Nobody hands in an outcome, and nothing is recorded without saying where the error of a point comes
/// from.
#[test]
fn an_outcome_cannot_be_handed_in() {
    let c = case("gdt-dec-given");
    let mut t = open(&c.base, true);
    c.check(&mut t);
    let mut params = deciding(&c.char, &c.run);
    params.push(("outcome", s("CONFORMS")));
    assert_eq!(send(&mut t, RECORD, obj(&params)).outcome, Outcome::Failed);
    params.pop();
    params.retain(|(k, _)| *k != "point_error_basis");
    refused(&mut t, RECORD, &params, "point_error_basis");
    assert_eq!(states(&rows(&mut t)[0]), Vec::<String>::new());
}

/// Nobody tries rules until one fits without it being seen; the same decision twice is one.
#[test]
fn every_attempt_stays_visible() {
    let c = case("gdt-dec-rules");
    let mut t = open(&c.base, true);
    c.check(&mut t);
    // With U = 3 um a value of 10 um is too close to a limit of 12 um; with 0.2 um it is not.
    let mut wide = under(&c, GUARD);
    wide[3].1 = obj(&[("mm", CValue::Num(0.003))]);
    assert_eq!(id(&ok(&mut t, RECORD, &wide), "outcome"), "NOT_DECIDABLE");
    assert_eq!(shown(&rows(&mut t)[0]).0, "NOT_DECIDABLE");
    ok(&mut t, RECORD, &deciding(&c.char, &c.run));
    let again = ok(&mut t, RECORD, &deciding(&c.char, &c.run));
    assert!(id(&again, "stored_note").contains("no second one was added"), "{again:?}");
    let [row] = &rows(&mut t)[..] else { panic!() };
    assert_eq!((shown(row).0.as_str(), states(row)), ("CONFORMS", vec!["in_force".to_owned(), "replaced".to_owned()]));
    assert_eq!(member(row, &["decisions_total"]), CValue::Num(2.0));
    for mark in ["decided_before", "rule_changed_after_measurement"] {
        assert!(marks(row).contains(&mark.to_owned()), "{mark} {row:?}");
    }
    // Undo takes the call that added nothing back, then the last decision, and the one before counts again.
    let back = obj(&[("steps", CValue::Num(2.0))]);
    assert_eq!(send(&mut t, "journal.undo@1", back).outcome, Outcome::Committed);
    assert_eq!(shown(&rows(&mut t)[0]).0, "NOT_DECIDABLE");
}

/// A decision is about one result. After a change of the characteristic it is out of date, and after
/// the next check the new result has none, whatever the old one had.
#[test]
fn a_decision_never_moves_to_another_result() {
    let c = case("gdt-dec-stale");
    let mut t = open(&c.base, true);
    c.check(&mut t);
    ok(&mut t, RECORD, &deciding(&c.char, &c.run));
    edit(&mut t, &c.char, "0.014");
    let stale = |why: &str| ("STALE".to_owned(), Some(why.to_owned()));
    assert_eq!(shown(&rows(&mut t)[0]), stale("changed_after_decision"));
    // The limits of the check are not those of now, so there is nothing to record yet.
    refused(&mut t, RECORD, &deciding(&c.char, &c.run), "result_out_of_date");

    c.check(&mut t);
    let [old, new] = &rows(&mut t)[..] else { panic!() };
    assert_eq!((id(old, "status").as_str(), shown(old)), ("superseded", stale("result_superseded")));
    assert_eq!(shown(new), ("NOT_EVALUATED".to_owned(), Some("not_decided_yet".to_owned())));
    assert_eq!(states(new), ["out_of_date"]);
    assert!(flag(new, "decided_before"), "{new:?}");
    ok(&mut t, RECORD, &deciding(&c.char, &c.run));
    let [_, new] = &rows(&mut t)[..] else { panic!() };
    assert_eq!((shown(new).0.as_str(), states(new)), ("CONFORMS", vec!["in_force".into(), "out_of_date".into()]));
}

/// A dry run stores nothing, and a script may record, which the list says.
#[test]
fn a_script_records_under_its_own_name() {
    let c = case("gdt-dec-script");
    let mut t = open(&c.base, false);
    c.check(&mut t);
    ok(&mut t, RECORD, &deciding(&c.char, &c.run));
    let [row] = &rows(&mut t)[..] else { panic!() };
    let one = &array(row, "decisions")[0];
    assert_eq!((id(one, "by"), id(one, "state")), ("script".to_owned(), "in_force".to_owned()));
    assert_eq!(id(one, "one_setup_stated_by"), "script");
    assert!(marks(row).contains(&"one_setup_by_script".to_owned()));
}

/// Without a rule in the call, the default of the plan counts, and the answer says so and who gave it.
#[test]
fn the_default_rule_of_the_plan_counts_where_none_is_named() {
    let c = case("gdt-dec-bound");
    let mut t = open(&c.base, false);
    let open_rule: Vec<_> = deciding(&c.char, &c.run).into_iter().filter(|(k, _)| *k != "rule").collect();
    // The commands for rules know a plan as soon as one of its runs has a stage.
    ok(&mut t, "project.add_stage@1", &[("run", s(&c.run)), ("label", s("1"))]);
    ok(&mut t, "decide.bind_rule@1", &[("plan", s(&c.plan)), ("plan_default", CValue::Bool(true)), ("rule", s(GUARD))]);
    drop(t);
    let mut t = open(&c.base, true);
    c.check(&mut t);
    let kept = ok(&mut t, RECORD, &open_rule);
    assert_eq!(id(&kept, "rule"), GUARD);
    let from = id(&kept, "rule_from");
    assert!(from.starts_with("the default of the plan, by a script"), "{from}");
    // The same limits as with the rule named, and no word about another one.
    let named = ok(&mut t, "check.decide_result@1", &under(&c, GUARD));
    assert_eq!(id(&named, "rule_from"), "named with the decision");
    let about = |v: &CValue| array(v, "notice").iter().filter(|l| format!("{l:?}").contains("rule")).count();
    for k in ["outcome", "upper_limit", "expanded_uncertainty"] {
        assert_eq!(member(&kept, &[k]), member(&named, &[k]), "{k}");
    }
    assert_eq!((about(&kept), about(&named)), (0, 0));
    // Another rule can be named, and the answer says that it is another one.
    let other = ok(&mut t, "check.decide_result@1", &under(&c, "dr:simple-acceptance@1"));
    assert_eq!((id(&other, "rule"), about(&other)), ("dr:simple-acceptance@1".into(), 1));

    // Where nobody gave one, the answer says what to do.
    let c = case("gdt-dec-unbound");
    let mut t = open(&c.base, true);
    c.check(&mut t);
    let open_rule: Vec<_> = deciding(&c.char, &c.run).into_iter().filter(|(k, _)| *k != "rule").collect();
    refused(&mut t, RECORD, &open_rule, "rule_missing");
}
