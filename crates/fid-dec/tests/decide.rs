//! `UNC.DEC.DEFAULT` and `UNC.DEC.BIND` on a small project in memory.
//!
//! The uncertainty of F-1, P-1 and X-1 is `uec2_lpu.json` (u = 0.8 um, U = 1.6 um, k = 2). Every
//! value is 0.009 mm against an upper limit of 0.01 mm, so by hand: z = 1 um / 0.8 um = 1.25 and
//! p = Phi(1.25) = 0.894350226333, which is below 0.95; 9 um is above 10 um - 1.6 um = 8.4 um and
//! below 10 um. One value, three rules, three outcomes.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::principal::{
    Channel, ChannelKind, Identity, OsUser, Principal, PrincipalId, PrincipalKind, SessionId, SessionKey, SessionTable,
    UpgradeGrant,
};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_dec::coverage::{guard_uncertainty, GuardU};
use fid_dec::resolve::RuleBook;
use fid_dec::*;
use fid_kunc::{Expanded, Mark, Uec0Reason, UncertaintyStatement};
use fid_registry::{Catalogue, Projection, SideEffect};
use fid_replay::ReplayOutcome;
use fid_unc::model_store::RecordedEntry;
use fid_unc::results::{to_si, Basis, Characteristic, Dialect, Quantity, ResultFacts, Results, ResultsError};
use fid_unc::uec::{Declarations, DeclareEvent, DeclareJournal, UecCtx, DECLARE_UNCERTAINTY};
use std::path::Path;

const ISO: &str = "dr:iso14253-1:2017/default@1";
/// What the results evaluated here rest on.
const UNCHECKED: &str = "Between its points the surface has no dent.";
const SIMPLE: &str = "dr:simple-acceptance@1";
const GUARD: &str = "dr:guard-band(r=1)@1";
const MAIN: &str = "main";
const AGENT_BRANCH: &str = "agent/claude-client/1";

/// The binding of `uec1_lpu_marks.json`, which people answer for.
const ANSWERED: &str = "0190a1b2-c3d4-7e5f-8a6b-1c2d3e4f5a6b";

struct TestChannel(ChannelKind, Identity, SessionKey);

impl Channel for TestChannel {
    fn kind(&self) -> ChannelKind {
        self.0
    }
    fn authenticated_identity(&self) -> Option<Identity> {
        Some(self.1.clone())
    }
    fn session(&self) -> &SessionKey {
        &self.2
    }
    fn upgrade_grant(&self) -> Option<&UpgradeGrant> {
        None
    }
}

fn principal(kind: PrincipalKind) -> Principal {
    let (channel, name) = match kind {
        PrincipalKind::Human => (ChannelKind::Gui, "alice"),
        PrincipalKind::Agent => (ChannelKind::Mcp, "helper"),
        PrincipalKind::Script => (ChannelKind::Cli, "nightly"),
        _ => (ChannelKind::Service, "svc"),
    };
    let mut table = SessionTable::new();
    let mut identity = Identity::new(PrincipalId::new(name).unwrap());
    identity.os_user = Some(OsUser::new(name).unwrap());
    let session = table.open_session(SessionId::new(name).unwrap()).unwrap();
    let p = table.derive_principal(&TestChannel(channel, identity, session)).unwrap();
    assert_eq!(p.kind(), kind);
    p
}

fn stored(name: &str) -> UncertaintyStatement {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/unc/stmt/valid").join(name);
    UncertaintyStatement::parse_canonical(std::fs::read(file).unwrap().trim_ascii_end()).unwrap()
}

/// `uec1_lpu_marks.json` with another binding and other marks.
fn marked(binding: &str, marks: Vec<Mark>) -> UncertaintyStatement {
    let mut parts = stored("uec1_lpu_marks.json").to_parts();
    parts.binding = Some(binding.into());
    parts.marks = marks;
    UncertaintyStatement::new(parts).unwrap()
}

/// F-1 (ISO GPS), P-1 (ASME), X-1 (no dialect), N-1 (ISO GPS, without uncertainty) and D-1 (ISO
/// GPS, declared uncertainty) have a result with their own ID; T-1 is transcribed with the status
/// "OK"; E-1, E-2 and E-3 have no result; L-1 is F-1 with files that give other limits, and is in no list; neither are M-1 to M-4, whose statements ([`marked`]) name marks or a binding; B-1 has a value that is no number.
struct Project;

const IDS: [&str; 19] = [
    "B-1", "D-1", "E-1", "E-2", "E-3", "F-1", "L-1", "M-1", "M-2", "M-3", "M-4", "M-5", "M-6", "M-7", "M-8", "N-1",
    "P-1", "T-1", "X-1",
];

impl Results for Project {
    fn characteristics(&self) -> Result<Vec<String>, ResultsError> {
        Ok(IDS.iter().filter(|id| **id != "L-1" && !id.starts_with('M')).map(|id| (*id).to_owned()).collect())
    }

    fn characteristic(&self, id: &str) -> Result<Characteristic, ResultsError> {
        if !IDS.contains(&id) {
            return Err(ResultsError::CharNotFound);
        }
        let dialect = match id {
            "P-1" => Some(Dialect::Asme),
            "X-1" | "T-1" => None,
            _ => Some(Dialect::IsoGps),
        };
        let results = if id.starts_with('E') { vec![] } else { vec![id.to_owned()] };
        Ok(Characteristic {
            id: id.to_owned(),
            quantity: Some(Quantity::Length),
            dialect,
            results,
            part_unclear: false,
            limits_differ: id == "L-1",
        })
    }

    fn result_beside(&self, characteristic: &str, _: &ResultFacts) -> Result<ResultFacts, ResultsError> {
        self.result(characteristic)
    }

    fn result(&self, id: &str) -> Result<ResultFacts, ResultsError> {
        let characteristic = self.characteristic(id).map_err(|_| ResultsError::ResultNotFound)?;
        if characteristic.results.is_empty() {
            return Err(ResultsError::ResultNotFound);
        }
        let c = Catalogue::geo_frame().unwrap();
        let mm = |t: &str| to_si(t, "mm", Quantity::Length, &c);
        let basis = match id {
            "T-1" => Basis::Transcribed { status: Some("OK".to_owned()) },
            _ => Basis::Evaluated { judged_on: vec![UNCHECKED.to_owned()] },
        };
        Ok(ResultFacts {
            nominal: None,
            id: id.to_owned(),
            digest: fid_types::Digest::from_bytes([0; 32]),
            known_as: vec![fid_types::Digest::from_bytes([0; 32])],
            part: String::new(),
            measurement: String::new(),
            earlier: Vec::new(),
            uncertainty_reported: false,
            characteristic,
            value: mm(if id == "B-1" { "n/a" } else { "0.009" }),
            quantity: Some(Quantity::Length),
            limits: Ok((None, Some(mm("0.01")?))),
            statement: match id {
                "N-1" | "T-1" => None,
                "D-1" => Some(stored("uec1_declared.json")),
                "M-1" => Some(stored("uec1_lpu_marks.json")),
                "M-2" => Some(marked(ANSWERED, vec![Mark::ReachesBelowZero])),
                "M-3" => Some(marked("another-binding", vec![])),
                "M-5" => Some(by_trials()),
                "M-6" => Some(not_compared()),
                "M-7" => Some(compared("unc-select@1")),
                "M-8" => Some(compared(fid_kdec::eval::LPU_SELECTION_RULE)),
                "M-4" => Some(marked(ANSWERED, vec![Mark::KernelUnreleased])),
                _ => Some(stored("uec2_lpu.json")),
            },
            missing: Uec0Reason::UMissing,
            basis,
        })
    }
}

#[derive(Default)]
struct Journal {
    events: Vec<RecordedEntry>,
    full: bool,
    kind: Option<PrincipalKind>,
}

impl DecJournal for Journal {
    fn commit(&mut self, event: &DecEvent) -> Result<(), String> {
        if self.full {
            return Err("disk full".to_owned());
        }
        let journal_entry = self.events.len() as u64 + 1;
        let principal_kind = self.kind.unwrap_or(PrincipalKind::Human);
        self.events.push(RecordedEntry { journal_entry, principal_kind, event: event.to_canonical_bytes().unwrap() });
        Ok(())
    }
}

#[derive(Default)]
struct World {
    rules: Rules,
    journal: Journal,
    ids: u32,
    unconnected: bool,
    declarations: Declarations,
}

fn book() -> RuleBook {
    RuleBook::new(vec![]).unwrap()
}

struct NoJournal;

impl DeclareJournal for NoJournal {
    fn commit(&mut self, _: &DeclareEvent) -> Result<(), String> {
        Ok(())
    }
}

impl World {
    /// Declares an uncertainty of `u` um for `id`.
    fn declare(&mut self, id: &str, u: &str) {
        self.declare_k(id, u, "2");
    }

    fn declare_k(&mut self, id: &str, u: &str, k: &str) {
        let mut ctx = UecCtx {
            principal: &principal(PrincipalKind::Human),
            branch: MAIN,
            results: &Project,
            catalogue: &Catalogue::geo_frame().unwrap(),
            declarations: &mut self.declarations,
            journal: &mut NoJournal,
        };
        let params = format!(r#"{{"char":"{id}","U":"{u}","k":"{k}","unit":"um","source":"s"}}"#);
        fid_unc::uec::dispatch(&mut ctx, DECLARE_UNCERTAINTY, &parse(params.as_bytes()).unwrap()).unwrap();
    }

    fn run(&mut self, kind: PrincipalKind, command: &str, params: &str) -> Result<CValue, DecError> {
        self.journal.kind = Some(kind);
        let ids = &mut self.ids;
        let mut new_id = || {
            *ids += 1;
            Ok(format!("binding-{ids}"))
        };
        let branch = if kind == PrincipalKind::Agent { AGENT_BRANCH } else { MAIN };
        let unconnected = self.unconnected;
        let mut ctx = DecCtx {
            model_connected: &|_, _, binding| !unconnected && binding.is_none_or(|b| b == ANSWERED),
            was_place: &|_| false,
            principal: &principal(kind),
            branch,
            results: &Project,
            declarations: &self.declarations,
            book: &book(),
            rules: &mut self.rules,
            new_id: &mut new_id,
            journal: &mut self.journal,
        };
        dispatch(&mut ctx, command, &parse(params.as_bytes()).unwrap())
    }

    fn person(&mut self, command: &str, params: &str) -> Result<CValue, DecError> {
        self.run(PrincipalKind::Human, command, params)
    }

    fn decide(&mut self, result: &str) -> CValue {
        self.run(PrincipalKind::Script, EVALUATE_RULE, &format!(r#"{{"result":"{result}"}}"#)).unwrap()
    }

    fn decide_as(&mut self, result: &str, rule: &str) -> CValue {
        self.run(PrincipalKind::Script, EVALUATE_RULE, &format!(r#"{{"result":"{result}","rule":"{rule}"}}"#)).unwrap()
    }
}

fn at<'a>(v: &'a CValue, key: &str) -> Option<&'a CValue> {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    o.get(key)
}

fn text<'a>(v: &'a CValue, key: &str) -> &'a str {
    match at(v, key) {
        Some(CValue::Str(s)) => s,
        None => "",
        other => panic!("{key}: {other:?}"),
    }
}

fn arr<'a>(v: &'a CValue, key: &str) -> &'a [CValue] {
    let Some(CValue::Arr(a)) = at(v, key) else { panic!("{key} in {v:?}") };
    a
}

/// Outcome, reason, rule and level.
fn summary(v: &CValue) -> [&str; 4] {
    [text(v, "outcome"), text(v, "reason"), text(v, "rule"), text(v, "resolved_from")]
}

fn yes(v: &CValue, key: &str) -> bool {
    at(v, key) == Some(&CValue::Bool(true))
}

// ------------------------------------------------------------------ UNC.DEC.DEFAULT

#[test]
fn default_ac1_iso_gps_has_a_default_and_asme_has_none() {
    let mut w = World::default();
    let f = w.decide("F-1");
    assert_eq!(summary(&f), ["INDETERMINATE", "", ISO, "dialect_default"]);
    let p: f64 = text(&f, "p").parse().unwrap();
    assert!((p - 0.894_350_226_333).abs() < 1e-11, "{p}");
    assert_eq!((text(&f, "value"), text(&f, "U"), text(&f, "unit")), ("9e-6", "1.6e-6", "si:m"));
    assert_eq!(summary(&w.decide("P-1")), ["NOT_DECIDABLE", "rule_missing", "", ""]);
    // Nobody said which dialect: no rule is assumed.
    assert_eq!(summary(&w.decide("X-1")), ["NOT_DECIDABLE", "rule_missing", "", ""]);
    assert_eq!(summary(&w.decide("N-1")), ["NOT_DECIDABLE", "u_missing", ISO, "dialect_default"]);
    assert!(w.journal.events.is_empty());
}

/// A decision says what its result rests on and the program cannot check. A result of another program
/// has nothing to say about that.
#[test]
fn a_decision_names_what_was_not_checked() {
    let mut w = World::default();
    w.person(SET_DEFAULT_RULE, &format!(r#"{{"rule":"{SIMPLE}","reason":"tenant policy"}}"#)).unwrap();
    let own = w.decide("P-1");
    assert_eq!(summary(&own)[0], "CONFORMS");
    assert_eq!(arr(&own, "judged_on"), [CValue::Str(UNCHECKED.to_owned())]);
    assert_eq!(arr(&w.decide("T-1"), "judged_on"), []);
}

#[test]
fn default_ac2_ac3_each_level_goes_before_the_next() {
    let mut w = World::default();
    let set = w.person(SET_DEFAULT_RULE, &format!(r#"{{"rule":"{SIMPLE}","reason":"tenant policy"}}"#)).unwrap();
    assert_eq!((text(&set, "previous"), text(&set, "rule")), ("", SIMPLE));
    // Every result it decides from now on is marked, with the rule before.
    assert_eq!(arr(&set, "marked_results").len(), 7);
    let f = w.decide("F-1");
    let [change] = arr(&f, "rule_changes") else { panic!("{f:?}") };
    assert_eq!((text(change, "old_rule"), text(change, "reason")), (ISO, "tenant policy"));
    assert_eq!(summary(&w.decide("P-1")), ["CONFORMS", "", SIMPLE, "tenant_default"]);
    // The tenant default goes before the dialect default.
    assert_eq!(summary(&w.decide("F-1")), ["CONFORMS", "", SIMPLE, "tenant_default"]);
    let change = |chars: &str, rule: &str| format!(r#"{{{chars},"rule":"{rule}","reason":"r"}}"#);
    w.person(CHANGE_RULE, &change(r#""plan_default":true"#, ISO)).unwrap();
    assert_eq!(summary(&w.decide("P-1")), ["INDETERMINATE", "", ISO, "plan_default"]);
    w.person(CHANGE_RULE, &change(r#""chars":["F-1"]"#, GUARD)).unwrap();
    assert_eq!(summary(&w.decide("F-1")), ["NONCONFORMS", "", GUARD, "char_binding"]);
    assert_eq!(summary(&w.decide("P-1")), ["INDETERMINATE", "", ISO, "plan_default"]);
}

#[test]
fn default_ac4_an_undecided_result_names_the_fix() {
    let mut w = World::default();
    let explain = |w: &mut World, r: &str| {
        w.run(PrincipalKind::Agent, EXPLAIN_DECISION, &format!(r#"{{"result":"{r}"}}"#)).unwrap()
    };
    let e = explain(&mut w, "P-1");
    assert_eq!(text(at(&e, "decision").unwrap(), "reason"), "rule_missing");
    let commands = |e: &CValue| arr(e, "fixes").iter().map(|f| text(f, "command").to_owned()).collect::<Vec<_>>();
    assert!(commands(&e).contains(&BIND_RULE.to_owned()));
    let e = explain(&mut w, "N-1");
    assert_eq!(text(at(&e, "decision").unwrap(), "reason"), "u_missing");
    assert_eq!(commands(&e), ["unc.propagate_auto@1", "unc.declare_uncertainty@1"]);
    // A decided one: what the rule asks, what it read and the risk 1 - p of accepting.
    let e = explain(&mut w, "F-1");
    assert!(commands(&e).is_empty());
    assert_eq!(arr(&e, "rule_terms"), ["kind=conformance_probability", "p_min=0.95"].map(|t| CValue::Str(t.into())));
    let d = at(&e, "decision").unwrap();
    assert_eq!((text(d, "lower_limit"), text(d, "upper_limit")), ("", "1e-5"));
    let risk: f64 = text(at(d, "risk").unwrap(), "specific_consumer").parse().unwrap();
    assert!((risk - 0.105_649_773_667).abs() < 1e-11, "{risk}");
}

#[test]
fn default_ac5_the_status_of_another_program_is_only_a_label() {
    let mut w = World::default();
    let t = w.decide("T-1");
    assert_eq!(summary(&t), ["NOT_DECIDABLE", "label_only", "dr:as-reported-by-source@1", "transcription"]);
    assert_eq!(text(&t, "source_status"), "OK");
    // A rule somebody chose decides it, as soon as there is an uncertainty.
    w.person(CHANGE_RULE, &format!(r#"{{"chars":["T-1"],"rule":"{SIMPLE}","reason":"r"}}"#)).unwrap();
    assert_eq!(summary(&w.decide("T-1")), ["NOT_DECIDABLE", "u_missing", SIMPLE, "char_binding"]);
}

/// AC-6: the reads are functions of the project and the rules.
#[test]
fn default_ac6_the_same_calls_give_the_same_bytes() {
    let run = || {
        let mut w = World::default();
        let explained = w.person(EXPLAIN_DECISION, r#"{"result":"F-1"}"#).unwrap();
        [w.decide("F-1"), w.decide("P-1"), explained].map(|v| to_canonical_bytes(&v).unwrap())
    };
    assert_eq!(run(), run());
}

#[test]
fn a_rule_can_be_tried_without_being_chosen() {
    let mut w = World::default();
    for (rule, outcome) in [(SIMPLE, "CONFORMS"), (GUARD, "NONCONFORMS"), (ISO, "INDETERMINATE")] {
        let v = w.decide_as("P-1", rule);
        assert_eq!(summary(&v), [outcome, "", rule, ""]);
        assert!(yes(&v, "what_if") && !yes(&v, "releasable"));
    }
    // A claimed U has no distribution, so there is no probability; a guard band needs U only.
    let v = w.decide("D-1");
    assert_eq!(summary(&v)[..2], ["NOT_DECIDABLE", "pdf_unavailable"]);
    let v = w.decide_as("D-1", GUARD);
    assert_eq!(text(&v, "outcome"), "NONCONFORMS");
    assert!(arr(&v, "flags").contains(&CValue::Str("claimed_uncertainty".into())));
    assert_eq!(summary(&w.decide("P-1"))[1], "rule_missing");

    let mut refused = |result: &str, rule: &str| {
        let params = format!(r#"{{"result":"{result}","rule":"{rule}"}}"#);
        w.person(EVALUATE_RULE, &params).unwrap_err().code()
    };
    assert_eq!(refused("Z-1", SIMPLE), "result_not_found");
    assert_eq!(refused("P-1", "dr:customer/acme/x@1"), "rule_not_found");
    assert_eq!(refused("P-1", "dr:simple-acceptance@2"), "rule_not_found");
    assert_eq!(refused("P-1", "dr:guard-band@1"), "invalid_rule");
    assert_eq!(refused("P-1", "simple"), "invalid_rule_id");
    assert_eq!(refused("B-1", SIMPLE), "invalid_number");
}

#[test]
fn the_rules_are_listed_with_what_they_ask() {
    let mut w = World::default();
    let all = w.person(LIST_RULE, "{}").unwrap();
    let names: Vec<&str> = arr(&all, "rules").iter().map(|r| text(r, "rule")).collect();
    assert_eq!(names, ["dr:as-reported-by-source@1", "dr:guard-band@1", ISO, SIMPLE]);
    let one = w.person(LIST_RULE, r#"{"kind":"guard_band"}"#).unwrap();
    assert_eq!(arr(&one, "rules").len(), 1);
    assert_eq!(text(&arr(&one, "rules")[0], "standard"), "JCGM 106:2012, 8.3 [unverified]");
    assert!(arr(&all, "rules").iter().all(|r| text(r, "interpretation") == "provisional"));
    assert_eq!(w.person(LIST_RULE, r#"{"kind":"best"}"#).unwrap_err().code(), "bad_params");
}

// ------------------------------------------------------------------ UNC.DEC.BIND

fn bind(chars: &str, rule: &str) -> String {
    format!(r#"{{"chars":{chars},"rule":"{rule}"}}"#)
}

#[test]
fn bind_ac1_two_characteristics_are_bound_in_one_event() {
    let mut w = World::default();
    let r = w.person(BIND_RULE, &bind(r#"["E-2","E-1"]"#, SIMPLE)).unwrap();
    let rows: Vec<_> = arr(&r, "bindings").iter().map(|b| (text(b, "characteristic"), text(b, "binding"))).collect();
    assert_eq!(rows, [("E-1", "binding-1"), ("E-2", "binding-2")]);
    assert!(text(&r, "author_kind") == "human" && arr(&r, "marked_results").is_empty());
    for id in ["E-1", "E-2"] {
        assert_eq!(w.rules.of_characteristic(id).unwrap().rule.to_string(), SIMPLE);
    }
    assert_eq!(w.journal.events.len(), 1);
}

#[test]
fn bind_ac2_ac4_a_result_asks_for_a_change_with_a_reason() {
    let mut w = World::default();
    for (command, params, code) in [
        (BIND_RULE, bind(r#"["F-1"]"#, SIMPLE), "results_exist_use_change_rule"),
        (BIND_RULE, bind(r#"["E-1","F-1"]"#, SIMPLE), "results_exist_use_change_rule"),
        (BIND_RULE, format!(r#"{{"plan_default":true,"rule":"{SIMPLE}"}}"#), "results_exist_use_change_rule"),
        (CHANGE_RULE, bind(r#"["F-1"]"#, SIMPLE), "reason_required"),
        (CHANGE_RULE, format!(r#"{{"chars":["F-1"],"rule":"{SIMPLE}","reason":"  "}}"#), "reason_required"),
        (BIND_RULE, bind(r#"["Z-1"]"#, SIMPLE), "char_not_found"),
        (BIND_RULE, bind(r#"["E-1","E-1"]"#, SIMPLE), "bad_params"),
        (BIND_RULE, bind("[]", SIMPLE), "bad_params"),
        (BIND_RULE, bind(r#"["E-1"]"#, "dr:guard-band@1"), "invalid_rule"),
        (BIND_RULE, format!(r#"{{"chars":["E-1"],"plan_default":true,"rule":"{SIMPLE}"}}"#), "bad_params"),
        (BIND_RULE, format!(r#"{{"chars":["E-1"],"rule":"{SIMPLE}","by":"bob"}}"#), "bad_params"),
    ] {
        assert_eq!(w.person(command, &params).unwrap_err().code(), code, "{command} {params}");
    }
    w.journal.full = true;
    assert_eq!(w.person(BIND_RULE, &bind(r#"["E-1"]"#, SIMPLE)).unwrap_err().code(), "journal_failed");
    assert!(w.journal.events.is_empty());
    assert_eq!(w.rules, Rules::default());
}

#[test]
fn bind_ac3_a_change_marks_every_result_in_one_event() {
    let mut w = World::default();
    let params = format!(r#"{{"chars":["F-1","P-1"],"rule":"{GUARD}","reason":"customer request"}}"#);
    let r = w.person(CHANGE_RULE, &params).unwrap();
    assert_eq!(arr(&r, "marked_results"), ["F-1", "P-1"].map(|t| CValue::Str(t.into())));
    assert_eq!(w.journal.events.len(), 1);
    for (result, old) in [("F-1", ISO), ("P-1", "")] {
        let d = w.decide(result);
        let [change] = arr(&d, "rule_changes") else { panic!() };
        assert_eq!(
            (text(change, "old_rule"), text(change, "new_rule"), text(change, "reason")),
            (old, GUARD, "customer request")
        );
        let digest = fid_types::Digest::from_bytes([0; 32]);
        assert_eq!(w.rules.marks(result, &[digest]).next().unwrap().by, "alice");
        assert_eq!(w.rules.marks(result, &[fid_types::Digest::from_bytes([1; 32])]).count(), 0, "another value");
    }
    // An event from before the digests were recorded still warns, whatever is stored now.
    let old = String::from_utf8(w.journal.events[0].event.clone()).unwrap();
    let digest = format!(r#""digests":["sha256:{}"],"#, "0".repeat(64));
    assert!(old.contains(&digest));
    let mut rules = Rules::default();
    rules.restore(&DecEvent::from_canonical_bytes(old.replace(&digest, "").as_bytes()).unwrap()).unwrap();
    assert_eq!(rules.marks("F-1", &[fid_types::Digest::from_bytes([1; 32])]).count(), 1);
    assert_eq!(w.person(CHANGE_RULE, &params).unwrap_err().code(), "rule_unchanged");
}

/// REQ-UNC.DEC.DEFAULT-007 and 008: the decision is made and flagged, and cannot be released.
#[test]
fn what_nobody_can_follow_is_flagged_and_not_released() {
    let flags = |d: &CValue| {
        arr(d, "flags")
            .iter()
            .filter(|f| matches!(f, CValue::Str(f) if f == "model_not_connected" || f == "limits_differ"))
            .cloned()
            .collect::<Vec<_>>()
    };
    let flag = |f: &str| vec![CValue::Str(f.into())];
    let mut w = World::default();
    w.person(CHANGE_RULE, &format!(r#"{{"chars":["F-1","L-1"],"rule":"{SIMPLE}","reason":"x"}}"#)).unwrap();
    let d = w.decide("F-1");
    assert!(yes(&d, "releasable") && flags(&d).is_empty());
    let d = w.decide("L-1");
    assert_eq!((text(&d, "outcome"), yes(&d, "releasable"), flags(&d)), ("CONFORMS", false, flag("limits_differ")));
    w.unconnected = true;
    let d = w.decide("F-1");
    assert_eq!(
        (text(&d, "outcome"), yes(&d, "releasable"), flags(&d)),
        ("CONFORMS", false, flag("model_not_connected"))
    );
    // A declared uncertainty has no model.
    assert!(flags(&w.decide_as("D-1", SIMPLE)).is_empty());
}

/// D-089: what is doubtful about the inputs of an uncertainty is shown with the decision and holds back its
/// release, except values below zero. The binding that the statement names is the one that is asked for.
#[test]
fn marks_of_the_uncertainty_hold_back_a_release() {
    let mut w = World::default();
    let of = |w: &mut World, id: &str| {
        let d = w.decide(id);
        let flags: Vec<String> =
            arr(&d, "flags").iter().map(|f| if let CValue::Str(f) = f { f.clone() } else { panic!() }).collect();
        let known = |f: &String| Mark::from_wire(f).is_some() || f == "model_not_connected";
        (text(&d, "outcome").to_owned(), yes(&d, "releasable"), flags.into_iter().filter(known).collect::<Vec<_>>())
    };
    w.person(CHANGE_RULE, &format!(r#"{{"chars":["M-1","M-2","M-3"],"rule":"{SIMPLE}","reason":"x"}}"#)).unwrap();
    let conforms = || "CONFORMS".to_owned();
    let all = ["correlation_not_declared", "reaches_below_zero", "value_uncertainty_unknown"];
    assert_eq!(of(&mut w, "M-1"), (conforms(), false, all.map(str::to_owned).to_vec()));
    assert_eq!(of(&mut w, "M-2"), (conforms(), true, vec!["reaches_below_zero".to_owned()]));
    assert_eq!(of(&mut w, "M-3"), (conforms(), false, vec!["model_not_connected".to_owned()]));
}

/// A Monte Carlo statement for 9 um: the interval from 8.2 um to 9.6 um covers 95 %.
fn by_trials() -> UncertaintyStatement {
    let mut parts = stored("uec1_mcm_bias.json").to_parts();
    parts.interval = parts.interval.map(|i| fid_kunc::CoverageInterval { low: 8.2e-6, high: 9.6e-6, ..i });
    UncertaintyStatement::new(parts).unwrap()
}

/// Linear propagation that nobody compared with trials.
fn not_compared() -> UncertaintyStatement {
    let mut parts = stored("uec1_lpu.json").to_parts();
    parts.binding = Some(ANSWERED.to_owned());
    parts.selection_rule = Some(fid_kdec::eval::LPU_SELECTION_RULE.to_owned());
    (parts.u_std, parts.expanded) = (Some(4e-7), Some(Expanded { value: 8e-7, k: 2.0 }));
    UncertaintyStatement::new(parts).unwrap()
}

/// Linear propagation that was compared with trials under this rule.
fn compared(rule: &str) -> UncertaintyStatement {
    let mut parts = not_compared().to_parts();
    parts.selection_rule = Some(rule.to_owned());
    parts.lpu_validated_by_mc = Some(true);
    UncertaintyStatement::new(parts).unwrap()
}

/// A straight line says nothing about the shape of the distribution, so a probability from a normal one is shown
/// with a flag and releases nothing until the comparison confirms it. The other rules do not need it.
#[test]
fn a_probability_from_an_assumed_shape_releases_nothing() {
    let mut w = World::default();
    let mut of = |rule: &str, result: &str| {
        w.person(CHANGE_RULE, &format!(r#"{{"chars":["{result}"],"rule":"{rule}","reason":"x"}}"#)).unwrap();
        let d = w.decide(result);
        let CValue::Arr(flags) = at(&d, "flags").unwrap() else { panic!() };
        assert!(at(&d, "p").is_some());
        (flags.contains(&CValue::Str("normal_assumed".into())), yes(&d, "releasable"))
    };
    assert_eq!(of(ISO, "M-6"), (true, false));
    assert_eq!(of(SIMPLE, "M-6"), (true, true));
    // The comparison of an earlier rule was easier to pass, so it counts as none.
    assert_eq!((of(ISO, "M-7"), of(ISO, "M-8")), ((true, false), (false, true)));
    assert!(!of(SIMPLE, "M-8").0, "this one was compared");
}

/// A guard band takes the farther end of the interval as U: 0.8 um, so 9 um is below 10 um - 0.8 um. A probability
/// still needs the trials.
#[test]
fn a_guard_band_works_after_a_monte_carlo_run() {
    let mut w = World::default();
    let d = w.decide_as("M-5", GUARD);
    assert_eq!(text(&d, "outcome"), "CONFORMS");
    assert!((text(&d, "u_used").parse::<f64>().unwrap() - 0.8e-6).abs() < 1e-20);
    let CValue::Arr(flags) = at(&d, "flags").unwrap() else { panic!() };
    assert!(flags.contains(&CValue::Str("u_from_interval".into())), "{flags:?}");
    assert_eq!(text(&w.decide_as("M-5", "dr:guard-band(r=1)@1"), "outcome"), "CONFORMS");
    assert_eq!(text(&w.decide_as("M-5", ISO), "reason"), "pdf_unavailable");
}

/// D-108: the uncertainty of a program that has not been released decides nothing under any rule, also not under one
/// that does not look at it. The numbers are there with the sentence, and no word or risk stands for a verdict.
#[test]
fn an_uncertainty_of_an_unreleased_program_decides_nothing() {
    let mut w = World::default();
    let asked = |w: &mut World, rule: &str| {
        let params = format!(r#"{{"result":"M-4","rule":"{rule}","risk":true}}"#);
        w.run(PrincipalKind::Script, EVALUATE_RULE, &params).unwrap()
    };
    for rule in [SIMPLE, GUARD, ISO] {
        let d = asked(&mut w, rule);
        assert_eq!((text(&d, "outcome"), text(&d, "reason")), ("NOT_DECIDABLE", "kernel_unreleased"), "{rule}");
        assert_eq!(text(&d, "notice"), "calculated by a version that has not been released");
        assert_eq!((text(&d, "U"), text(&d, "value"), text(&d, "upper_limit")), ("3e-6", "9e-6", "1e-5"));
        assert!(at(&d, "risk").is_none() && at(&d, "p").is_none() && !yes(&d, "releasable"));
        let all = String::from_utf8(to_canonical_bytes(&d).unwrap()).unwrap();
        assert!(!all.contains("CONFORMS") && !all.contains("INDETERMINATE"), "{all}");
    }
    // What helps is said, and does help: a declaration goes before such an uncertainty.
    let params = format!(r#"{{"chars":["M-4"],"rule":"{SIMPLE}","reason":"x"}}"#);
    w.person(CHANGE_RULE, &params).unwrap();
    let e = w.run(PrincipalKind::Script, EXPLAIN_DECISION, r#"{"result":"M-4"}"#).unwrap();
    let [fix] = arr(&e, "fixes") else { panic!("{e:?}") };
    assert_eq!(text(fix, "command"), "unc.declare_uncertainty@1");
    assert!(text(fix, "note").contains("another source"), "{fix:?}");
    w.declare("M-4", "0.2");
    let d = asked(&mut w, SIMPLE);
    assert_eq!((text(&d, "outcome"), text(&d, "U")), ("CONFORMS", "2e-7"));
    // The one that was not used is there with its value, so the smaller number is not taken without a word.
    let other = at(&d, "calculated_not_used").unwrap();
    assert_eq!((text(other, "U"), text(other, "k")), ("3e-6", "2.0"));
    assert_eq!(text(other, "notice"), "calculated by a version that has not been released");
    let CValue::Arr(flags) = at(&d, "flags").unwrap() else { panic!() };
    assert!(flags.contains(&CValue::Str("calculated_not_used".into())), "{flags:?}");
    // Typing in the calculated 3 um or less is no way to a release, and neither is a larger U with a k that makes the
    // standard uncertainty smaller. Only one that says more is.
    for (u, k, may) in [("0.2", "2", false), ("3", "2", false), ("4", "10", false), ("3.1", "2", true)] {
        w.declare_k("M-4", u, k);
        let d = w.decide("M-4");
        let CValue::Arr(flags) = at(&d, "flags").unwrap() else { panic!() };
        let told = flags.contains(&CValue::Str("declared_not_above_calculated".into()));
        assert_eq!((text(&d, "outcome"), yes(&d, "releasable"), told), ("CONFORMS", may, !may), "{u} {k}");
    }
    // Any other statement has no notice, and passes over nothing.
    assert!(at(&w.decide_as("M-2", SIMPLE), "calculated_not_used").is_none());
    assert!(at(&w.decide_as("M-2", SIMPLE), "notice").is_none());
}

/// D-072: a rule that an agent or a script chose counts like one of a person, and the record and the answer name who it
/// was.
#[test]
fn bind_ac5_a_rule_counts_the_same_whoever_bound_it() {
    for kind in [PrincipalKind::Agent, PrincipalKind::Script] {
        let mut w = World::default();
        let params = format!(r#"{{"chars":["F-1"],"rule":"{SIMPLE}","reason":"nightly"}}"#);
        let r = w.run(kind, CHANGE_RULE, &params).unwrap();
        assert_eq!((text(&r, "author_kind"), text(&r, "by")), (kind.as_str(), principal(kind).id().as_str()));
        let d = w.decide("F-1");
        assert_eq!((text(&d, "outcome"), text(&d, "rule_author_kind")), ("CONFORMS", kind.as_str()));
        assert!(yes(&d, "releasable"));
        assert_eq!(w.run(kind, ADOPT_RULE, r#"{"binding":"b"}"#).unwrap_err().code(), "binding_not_found");
        let adopt = r#"{"binding":"binding-1"}"#;
        w.run(kind, ADOPT_RULE, adopt).unwrap();
        assert_eq!(w.person(ADOPT_RULE, adopt).unwrap_err().code(), "not_a_proposal");
        assert_eq!(w.journal.events.len(), 2);
        let replayed = |events: &[RecordedEntry]| replay(&Rules::default(), &book(), events).0;
        assert_eq!(replayed(&w.journal.events), ReplayOutcome::Identical);
        // It says that it was no person.
        let mut forged = w.journal.events.clone();
        forged[1].principal_kind = PrincipalKind::Human;
        assert_eq!(replayed(&forged), ReplayOutcome::Divergent);
        // The bus lets them set the default too, and it asks them for the same reason as a person.
        let default = w.run(kind, SET_DEFAULT_RULE, &format!(r#"{{"rule":"{SIMPLE}"}}"#)).unwrap_err();
        assert_eq!(default.to_string(), "reason_required");
        let with_reason = format!(r#"{{"rule":"{SIMPLE}","reason":"nightly"}}"#);
        w.run(kind, SET_DEFAULT_RULE, &with_reason).unwrap();
        assert_eq!(replayed(&w.journal.events), ReplayOutcome::Identical);
        forged = w.journal.events.clone();
        forged[2].principal_kind = PrincipalKind::Human;
        assert_eq!(replayed(&forged), ReplayOutcome::Divergent);
    }
}

#[test]
fn bind_ac6_what_is_on_mcp() {
    for def in command_defs() {
        let id = format!("{}@{}", def.id, def.major);
        assert_eq!(def.mcp_projection, Projection::Exposed, "{id}");
        assert_eq!(def.side_effect == SideEffect::A0, id == SET_DEFAULT_RULE, "{id}");
        assert!(!def.human_only, "{id}");
    }
}

#[test]
fn bind_ac7_the_journal_replays_to_the_same_rules() {
    let mut w = World::default();
    w.person(BIND_RULE, &bind(r#"["E-1","E-2"]"#, SIMPLE)).unwrap();
    let change = |rule: &str| format!(r#"{{"chars":["F-1","P-1"],"rule":"{rule}","reason":"customer request"}}"#);
    w.run(PrincipalKind::Script, CHANGE_RULE, &change(GUARD)).unwrap();
    w.person(ADOPT_RULE, r#"{"binding":"binding-3"}"#).unwrap();
    w.person(SET_DEFAULT_RULE, &format!(r#"{{"rule":"{SIMPLE}","reason":"tenant policy"}}"#)).unwrap();
    w.person(CHANGE_RULE, &change(SIMPLE)).unwrap();
    let events = &w.journal.events;
    assert_eq!(events.len(), 5);
    let (outcome, rules) = replay(&Rules::default(), &book(), events);
    assert_eq!((outcome, &rules), (ReplayOutcome::Identical, &w.rules));

    let with = |i: usize, from: &str, to: &str| {
        let mut events = events.clone();
        let text = String::from_utf8(events[i].event.clone()).unwrap();
        assert!(text.contains(from), "{text}");
        events[i].event = text.replace(from, to).into_bytes();
        replay(&Rules::default(), &book(), &events).0
    };
    // Another old rule than the one that was bound, an adoption of nothing, an unknown rule.
    assert_eq!(with(4, &format!(r#""old_rule":"{GUARD}""#), r#""old_rule":null"#), ReplayOutcome::Divergent);
    assert_eq!(with(2, "binding-3", "binding-9"), ReplayOutcome::Divergent);
    assert_eq!(with(0, SIMPLE, "dr:simple-acceptance@7"), ReplayOutcome::Divergent);
    assert_eq!(with(0, "\"rule\"", "\"rulE\""), ReplayOutcome::NotReplayable);
    // A script that says it was a person, a branch it could not write, a change without its reason, a
    // mark on something else, and an old rule that is not the default of the tenant.
    assert_eq!(with(1, r#""author_kind":"script""#, r#""author_kind":"human""#), ReplayOutcome::Divergent);
    assert_eq!(with(0, r#""branch":"main""#, r#""branch":"agent/claude-client/1""#), ReplayOutcome::Divergent);
    assert_eq!(with(1, r#""reason":"customer request""#, r#""reason":" ""#), ReplayOutcome::Divergent);
    // A mark on a result of another plan than its characteristic.
    let other = r#""result":"11111111-1111-4111-8111-111111111111/F-1""#;
    assert_eq!(with(1, r#""result":"F-1""#, other), ReplayOutcome::Divergent);
    let digests = format!(r#""digests":["sha256:{}"]"#, "0".repeat(64));
    let mark = |c: &str| format!(r#""characteristic":"{c}",{digests},"old_rule":"{ISO}""#);
    assert_eq!(with(1, &mark("F-1"), &mark("X-1")), ReplayOutcome::Divergent);
    let mut w = World::default();
    w.person(SET_DEFAULT_RULE, &format!(r#"{{"rule":"{SIMPLE}","reason":"r"}}"#)).unwrap();
    w.person(CHANGE_RULE, &format!(r#"{{"chars":["F-1"],"rule":"{GUARD}","reason":"r"}}"#)).unwrap();
    let mut events = w.journal.events.clone();
    assert_eq!(replay(&Rules::default(), &book(), &events).0, ReplayOutcome::Identical);
    let text = String::from_utf8(events[1].event.clone()).unwrap();
    let forged = text.replace(&format!(r#""old_rule":"{SIMPLE}""#), &format!(r#""old_rule":"{ISO}""#));
    assert_ne!(text, forged);
    events[1].event = forged.into_bytes();
    assert_eq!(replay(&Rules::default(), &book(), &events).0, ReplayOutcome::Divergent);
}

/// A default that reaches results is a change of their rule: with a reason and a mark, or not at all.
#[test]
fn a_default_does_not_change_results_unnoticed() {
    let mut w = World::default();
    let bare = format!(r#"{{"rule":"{SIMPLE}"}}"#);
    assert_eq!(w.person(SET_DEFAULT_RULE, &bare).unwrap_err().code(), "reason_required");
    assert!(w.journal.events.is_empty());
    assert_eq!(summary(&w.decide("F-1"))[0], "INDETERMINATE");
    // Below a default of the plan it reaches nothing, and needs no reason.
    w.person(CHANGE_RULE, &format!(r#"{{"plan_default":true,"rule":"{ISO}","reason":"r"}}"#)).unwrap();
    assert!(arr(&w.person(SET_DEFAULT_RULE, &bare).unwrap(), "marked_results").is_empty());
    assert_eq!(summary(&w.decide("F-1")), ["INDETERMINATE", "", ISO, "plan_default"]);
    let (outcome, rules) = replay(&Rules::default(), &book(), &w.journal.events);
    assert_eq!((outcome, rules), (ReplayOutcome::Identical, w.rules));
}

/// An event the reader would refuse must not be committed, or no decision could be read again.
#[test]
fn a_change_too_large_for_one_event_is_refused() {
    struct Many;
    impl Results for Many {
        fn characteristics(&self) -> Result<Vec<String>, ResultsError> {
            Ok(vec!["F-1".into()])
        }
        fn characteristic(&self, _: &str) -> Result<Characteristic, ResultsError> {
            let mut c = Project.characteristic("F-1")?;
            c.results = (0..60_000).map(|i| format!("{i:0>250}")).collect();
            Ok(c)
        }
        fn result_beside(&self, characteristic: &str, _: &ResultFacts) -> Result<ResultFacts, ResultsError> {
            self.result(characteristic)
        }

        fn result(&self, _: &str) -> Result<ResultFacts, ResultsError> {
            Project.result("F-1")
        }
        fn is_transcribed(&self, _: &str) -> Result<bool, ResultsError> {
            Ok(false)
        }
    }
    let (mut rules, mut journal) = (Rules::default(), Journal::default());
    let mut ctx = DecCtx {
        model_connected: &|_, _, _| true,
        was_place: &|_| false,
        principal: &principal(PrincipalKind::Human),
        branch: MAIN,
        results: &Many,
        declarations: &Declarations::default(),
        book: &book(),
        rules: &mut rules,
        new_id: &mut || Ok("b".to_owned()),
        journal: &mut journal,
    };
    let params = format!(r#"{{"chars":["F-1"],"rule":"{GUARD}","reason":"r"}}"#);
    let refused = dispatch(&mut ctx, CHANGE_RULE, &parse(params.as_bytes()).unwrap()).unwrap_err();
    assert_eq!(refused.code(), "too_many_results");
    assert!(journal.events.is_empty());
    assert_eq!(rules, Rules::default());
}

// ------------------------------------------------------------------ the coverage of U

fn declared(value: f64, k: f64) -> UncertaintyStatement {
    let mut parts = stored("uec1_declared.json").to_parts();
    parts.expanded = Some(Expanded { value, k });
    UncertaintyStatement::new(parts).unwrap()
}

/// u = 2 um throughout, so U for k = 2 is 4 um.
#[test]
fn u_is_taken_for_k_2_where_the_declaration_allows_it() {
    let used = |k: f64, p: Option<f64>| match guard_uncertainty(&declared(2e-6 * k, k), p, None).unwrap() {
        GuardU::Known { statement, decimal } => {
            let u = statement.expanded().unwrap().value;
            assert_eq!(decimal.unwrap().to_f64().unwrap(), u);
            Some(u)
        }
        GuardU::Unknown => None,
        GuardU::None => panic!(),
    };
    for (k, p) in [
        (2.0, None),
        (1.0, None),
        (1.5, None),
        (1.0, Some(0.6827)),
        (1.0, Some(0.68)),
        (2.0, Some(0.95)),
        (2.0, Some(0.9545)),
        (1.96, Some(0.95)),
        (2.576, Some(0.99)),
        (3.0, Some(0.9973)),
        (3.0, Some(0.997)),
        // A bounded distribution needs less than the normal one; 2 u is then more than enough.
        (1.65, Some(0.95)),
    ] {
        assert_eq!(used(k, p), Some(4e-6), "k = {k}, p = {p:?}");
    }
    // Few readings: 95 % needs k = 4.303 for 2 degrees of freedom. That U is the one to use.
    assert_eq!(used(4.303, Some(0.95)), Some(2e-6 * 4.303));
    // Not known: a k above 2 without a word why, 99 % from few readings, and 90 % at k = 2.
    for (k, p) in [(3.0, None), (4.303, None), (9.925, Some(0.99)), (2.0, Some(0.90)), (2.0, Some(0.3))] {
        assert_eq!(used(k, p), None, "k = {k}, p = {p:?}");
    }
}

/// Whatever is stated, the guard band is never narrower than for `2 u`.
#[test]
fn no_way_to_state_u_makes_the_guard_band_narrower() {
    for i in 1..400_u32 {
        let k = f64::from(i) / 40.0;
        for p in [None, Some(0.68), Some(0.90), Some(0.95), Some(0.99), Some(0.997)] {
            if let GuardU::Known { statement, .. } = guard_uncertainty(&declared(2e-6 * k, k), p, None).unwrap() {
                let used = statement.expanded().unwrap().value;
                assert!(used >= 4e-6 * (1.0 - 1e-14), "k = {k}, p = {p:?}: {used}");
            }
        }
    }
}

/// An agent that a person lets write on `main` chooses rules there under its own name, and the journal replays (D-072).
/// Whether it may write there is for the router of the bus.
#[test]
fn an_agent_on_main_is_named() {
    let (mut rules, agent) = (Rules::default(), principal(PrincipalKind::Agent));
    let mut journal = Journal { kind: Some(PrincipalKind::Agent), ..Journal::default() };
    let mut ctx = DecCtx {
        model_connected: &|_, _, _| true,
        principal: &agent,
        branch: MAIN,
        results: &Project,
        declarations: &Declarations::default(),
        was_place: &|_| false,
        book: &book(),
        rules: &mut rules,
        new_id: &mut || Ok("b".to_owned()),
        journal: &mut journal,
    };
    let bound = dispatch(&mut ctx, BIND_RULE, &parse(bind(r#"["E-1"]"#, SIMPLE).as_bytes()).unwrap()).unwrap();
    assert!(!format!("{bound:?}").contains("human"), "{bound:?}");
    let default = format!(r#"{{"rule":"{SIMPLE}","reason":"nightly"}}"#);
    dispatch(&mut ctx, SET_DEFAULT_RULE, &parse(default.as_bytes()).unwrap()).unwrap();
    for e in &journal.events {
        let event = String::from_utf8(e.event.clone()).unwrap();
        assert!(event.contains(r#""author_kind":"agent""#) && event.contains(agent.id().as_str()), "{event}");
    }
    assert_eq!(replay(&Rules::default(), &book(), &journal.events).0, ReplayOutcome::Identical);
    let mut forged = journal.events.clone();
    forged[0].principal_kind = PrincipalKind::Human;
    assert_eq!(replay(&Rules::default(), &book(), &forged).0, ReplayOutcome::Divergent);
}

/// Nobody but the agent writes on its branch (CONSTITUTION §3).
#[test]
fn only_an_agent_chooses_rules_on_its_branch() {
    for (kind, branch, reason) in
        [(PrincipalKind::Script, AGENT_BRANCH, "agent_branch"), (PrincipalKind::Human, AGENT_BRANCH, "agent_branch")]
    {
        let (mut rules, mut journal) = (Rules::default(), Journal::default());
        let mut ctx = DecCtx {
            model_connected: &|_, _, _| true,
            was_place: &|_| false,
            principal: &principal(kind),
            branch,
            results: &Project,
            declarations: &Declarations::default(),
            book: &book(),
            rules: &mut rules,
            new_id: &mut || Ok("b".to_owned()),
            journal: &mut journal,
        };
        for (command, params) in [
            (BIND_RULE, bind(r#"["E-1"]"#, SIMPLE)),
            (CHANGE_RULE, format!(r#"{{"chars":["F-1"],"rule":"{SIMPLE}","reason":"r"}}"#)),
        ] {
            let e = dispatch(&mut ctx, command, &parse(params.as_bytes()).unwrap()).unwrap_err();
            assert_eq!(e, DecError::PolicyRefused { reason }, "{command} {kind:?} {branch}");
        }
        assert!(journal.events.is_empty());
    }
}
