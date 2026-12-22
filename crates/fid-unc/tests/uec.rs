//! `UNC.UEC.DECL` and `UNC.UEC.EXPL` on a small project in memory. Expected numbers are labelled by
//! hand: 0.004 mm is 4e-6 m. Statements come from `fixtures/unc/stmt/valid/`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_bus::principal::{
    Channel, ChannelKind, Identity, OsUser, Principal, PrincipalId, PrincipalKind, SessionId, SessionKey, SessionTable,
    UpgradeGrant,
};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_kunc::{EvidenceClass, Method, Uec0Reason, UncertaintyStatement};
use fid_registry::{Catalogue, Projection};
use fid_replay::ReplayOutcome;
use fid_unc::results::{to_si, Basis, Characteristic, Quantity, ResultFacts, Results, ResultsError};
use fid_unc::uec::{
    command_defs, dispatch, replay, Declarations, DeclareEvent, DeclareJournal, UecCtx, UecError, DECLARE_UNCERTAINTY,
    EXPLAIN_RESULT, SHOW_STATEMENT,
};
use std::collections::BTreeMap;
use std::path::Path;

const MAIN: &str = "main";
const AGENT_BRANCH: &str = "agent/claude-client/1";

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

fn principal(kind: PrincipalKind, name: &str) -> Principal {
    let channel = match kind {
        PrincipalKind::Human => ChannelKind::Gui,
        PrincipalKind::Agent => ChannelKind::Mcp,
        PrincipalKind::Script => ChannelKind::Cli,
        _ => ChannelKind::Service,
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
    let bytes = std::fs::read(file).unwrap();
    UncertaintyStatement::parse_canonical(bytes.trim_ascii_end()).unwrap()
}

/// `uec2_mcm.json` with eight contributors; the shares are eighths and sixteenths, two of them equal.
const SHARES: [(&str, f64); 8] = [
    ("c1", 0.0625),
    ("c2", 0.25),
    ("c3", 0.125),
    ("c4", 0.3125),
    ("c5", 0.125),
    ("c6", 0.0625),
    ("c7", 0.03125),
    ("c8", 0.03125),
];

fn eight() -> UncertaintyStatement {
    let CValue::Obj(mut o) = parse(stored("uec2_mcm.json").canonical_json()).unwrap() else { panic!() };
    let hex = |x: f64| CValue::Str(format!("{:016x}", x.to_bits()));
    let rows = SHARES.iter().map(|(id, share)| {
        CValue::Obj(BTreeMap::from([
            ("input_id".to_owned(), CValue::Str((*id).to_owned())),
            ("u_contrib".to_owned(), hex(1e-6)),
            ("variance_share".to_owned(), hex(*share)),
        ]))
    });
    o.insert("contributors".to_owned(), CValue::Arr(rows.collect()));
    UncertaintyStatement::parse_canonical(&to_canonical_bytes(&CValue::Obj(o)).unwrap()).unwrap()
}

/// `uec1_lpu_marks.json` (U = 3 um) as a program that is not released gives it.
fn unreleased() -> UncertaintyStatement {
    let mut parts = stored("uec1_lpu_marks.json").to_parts();
    parts.marks = vec![fid_kunc::Mark::KernelUnreleased];
    UncertaintyStatement::new(parts).unwrap()
}

/// C-001 is a diameter without a result, "Hole 7 %" an angle; R0, R1 and R2 are results.
struct Project;

fn characteristic(id: &str, quantity: Option<Quantity>, results: &[&str]) -> Characteristic {
    let results = results.iter().map(|r| (*r).to_owned()).collect();
    Characteristic { id: id.to_owned(), quantity, dialect: None, results, part_unclear: false, limits_differ: false }
}

impl Results for Project {
    fn characteristics(&self) -> Result<Vec<String>, ResultsError> {
        Ok(["C-001", "C-R0", "C-R1", "C-R2", "Hole 7 %"].map(str::to_owned).to_vec())
    }

    fn characteristic(&self, id: &str) -> Result<Characteristic, ResultsError> {
        match id {
            "C-001" | "C-R0" | "C-R1" | "C-R2" | "C-R3" => {
                let r = id.strip_prefix("C-").filter(|r| r.starts_with('R'));
                Ok(characteristic(id, Some(Quantity::Length), r.as_slice()))
            }
            "Hole 7 %" => Ok(characteristic(id, None, &[])),
            _ => Err(ResultsError::CharNotFound),
        }
    }

    fn result_beside(&self, characteristic: &str, _: &ResultFacts) -> Result<ResultFacts, ResultsError> {
        self.result(characteristic)
    }

    fn result(&self, id: &str) -> Result<ResultFacts, ResultsError> {
        let (statement, missing) = match id {
            "R0" => (None, Uec0Reason::InstrumentMissing),
            "R1" => (Some(stored("uec1_declared.json")), Uec0Reason::UMissing),
            "R2" => (Some(eight()), Uec0Reason::UMissing),
            "R3" => (Some(unreleased()), Uec0Reason::UMissing),
            _ => return Err(ResultsError::ResultNotFound),
        };
        Ok(ResultFacts {
            id: id.to_owned(),
            digest: fid_types::Digest::from_bytes([0; 32]),
            known_as: vec![],
            part: String::new(),
            measurement: String::new(),
            uncertainty_reported: false,
            characteristic: self.characteristic(&format!("C-{id}"))?,
            value: to_si("25.01", "mm", Quantity::Length, &catalogue()),
            quantity: Some(Quantity::Length),
            limits: Ok((None, None)),
            statement,
            missing,
            basis: Basis::Evaluated,
        })
    }
}

fn catalogue() -> Catalogue {
    Catalogue::geo_frame().unwrap()
}

#[derive(Default)]
struct Journal {
    events: Vec<Vec<u8>>,
    full: bool,
}

impl DeclareJournal for Journal {
    fn commit(&mut self, event: &DeclareEvent) -> Result<(), String> {
        if self.full {
            return Err("disk full".to_owned());
        }
        self.events.push(event.to_canonical_bytes().unwrap());
        Ok(())
    }
}

#[derive(Default)]
struct World {
    declarations: Declarations,
    journal: Journal,
}

impl World {
    fn run(&mut self, p: &Principal, branch: &str, command: &str, params: &str) -> Result<CValue, UecError> {
        let catalogue = catalogue();
        let mut ctx = UecCtx {
            principal: p,
            branch,
            results: &Project,
            catalogue: &catalogue,
            declarations: &mut self.declarations,
            journal: &mut self.journal,
        };
        dispatch(&mut ctx, command, &parse(params.as_bytes()).unwrap())
    }

    fn declare(&mut self, params: &str) -> Result<CValue, UecError> {
        self.run(&principal(PrincipalKind::Human, "alice"), MAIN, DECLARE_UNCERTAINTY, params)
    }

    fn read(&mut self, command: &str, params: &str) -> Result<CValue, UecError> {
        self.run(&principal(PrincipalKind::Script, "bot"), MAIN, command, params)
    }
}

fn at<'a>(v: &'a CValue, key: &str) -> &'a CValue {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    o.get(key).unwrap_or_else(|| panic!("no {key} in {v:?}"))
}

fn text<'a>(v: &'a CValue, key: &str) -> &'a str {
    let CValue::Str(s) = at(v, key) else { panic!("{key}") };
    s
}

const CERT: &str = r#"{"char":"C-001","U":"0.004","k":"2","unit":"mm","source":"gauge cert 123"}"#;

// ------------------------------------------------------------------ UNC.UEC.DECL

#[test]
fn decl_ac1_a_declaration_is_a_uec1_statement_with_its_author() {
    let mut w = World::default();
    let r = w.declare(CERT).unwrap();
    assert_eq!((text(&r, "class"), at(&r, "proposal")), ("UEC-1", &CValue::Bool(false)));
    let declared = w.declarations.get("C-001").unwrap();
    let s = &declared.statement;
    assert_eq!((s.class(), s.method(), s.unit()), (EvidenceClass::Uec1, Some(Method::Declared), Some("si:m")));
    let e = s.expanded().unwrap();
    assert_eq!((e.value.to_bits(), e.k.to_bits()), (4e-6_f64.to_bits(), 2.0_f64.to_bits()));
    // Nothing is derived from U and k.
    assert_eq!((s.u_std(), s.interval()), (None, None));
    assert_eq!(s.provenance().principal.as_deref(), Some("alice"));
    assert_eq!(s.model().unwrap().id, "um:declared/C-001");
    assert_eq!(s.model().unwrap().semver, "1.0.0");
    assert!(s.is_claimed());
    assert_eq!(declared.source, "gauge cert 123");
    assert_eq!(s.digest().as_str(), text(&r, "statement_digest"));
    assert_eq!(w.journal.events.len(), 1);
    // Without k it is 2, and the declaration says that nobody gave it.
    let mut other = World::default();
    other.declare(r#"{"char":"C-001","U":"0.004","unit":"mm","source":"gauge cert 123"}"#).unwrap();
    let assumed = other.declarations.get("C-001").unwrap();
    assert_eq!(assumed.statement.expanded(), s.expanded());
    assert!(assumed.k_assumed && !declared.k_assumed);
    assert_ne!(assumed.statement.digest(), s.digest());
    let event = String::from_utf8(other.journal.events[0].clone()).unwrap();
    assert!(event.contains(r#""k_assumed":true"#), "{event}");
}

#[test]
fn decl_ac2_ac3_a_bad_number_or_unit_commits_nothing() {
    let mut w = World::default();
    let long = "x".repeat(2001);
    let long = format!(r#"{{"char":"C-001","U":"1","unit":"mm","source":"{long}"}}"#);
    for (params, code) in [
        (r#"{"char":"C-001","U":"-1","unit":"mm","source":"s"}"#, "invalid_number"),
        (r#"{"char":"C-001","U":"0","unit":"mm","source":"s"}"#, "invalid_number"),
        (r#"{"char":"C-001","U":"NaN","unit":"mm","source":"s"}"#, "invalid_number"),
        (r#"{"char":"C-001","U":"1e400","unit":"mm","source":"s"}"#, "invalid_number"),
        (r#"{"char":"C-001","U":"1","k":"0","unit":"mm","source":"s"}"#, "invalid_number"),
        (r#"{"char":"C-001","U":"1","coverage_p":"1","unit":"mm","source":"s"}"#, "invalid_number"),
        (r#"{"char":"C-001","U":"1","unit":"deg","source":"s"}"#, "unit_mismatch"),
        (r#"{"char":"C-001","U":"1","unit":"furlong","source":"s"}"#, "unit_mismatch"),
        (r#"{"char":"C-002","U":"1","unit":"mm","source":"s"}"#, "char_not_found"),
        (r#"{"char":"C-001","U":"1","unit":"mm","source":"s","author":"bob"}"#, "bad_params"),
        (r#"{"char":"C-001","U":1,"unit":"mm","source":"s"}"#, "bad_params"),
        (long.as_str(), "source_too_long"),
    ] {
        assert_eq!(w.declare(params).unwrap_err().code(), code, "{}", params.get(..80.min(params.len())).unwrap());
    }
    w.journal.full = true;
    assert_eq!(w.declare(CERT).unwrap_err().code(), "journal_failed");
    assert!(w.journal.events.is_empty());
    assert_eq!(w.declarations, Declarations::default());
}

/// A degree is π / 180 rad: 1 deg is 0.017453292519943295, the nearest binary64.
#[test]
fn an_angle_in_degrees_and_a_name_with_spaces() {
    let mut w = World::default();
    w.declare(r#"{"char":"Hole 7 %","U":"1","unit":"deg","source":"\u0007 \"x\""}"#).unwrap();
    let s = &w.declarations.get("Hole 7 %").unwrap().statement;
    assert_eq!(s.unit(), Some("si:rad"));
    assert_eq!(s.expanded().unwrap().value.to_bits(), 0.017453292519943295_f64.to_bits());
    assert_eq!(s.model().unwrap().id, "um:declared/Hole%207%20%25");
}

#[test]
fn decl_ac4_what_an_agent_or_a_script_declares_is_a_proposal() {
    for (kind, branch) in [(PrincipalKind::Agent, AGENT_BRANCH), (PrincipalKind::Script, MAIN)] {
        let mut w = World::default();
        let r = w.run(&principal(kind, "helper"), branch, DECLARE_UNCERTAINTY, CERT).unwrap();
        assert_eq!(at(&r, "proposal"), &CValue::Bool(true));
        let p = w.declarations.get("C-001").unwrap().statement.provenance().clone();
        assert!(p.proposal && p.adopted_by.is_none());
        let other = if branch == MAIN { AGENT_BRANCH } else { MAIN };
        let refused = w.run(&principal(kind, "helper"), other, DECLARE_UNCERTAINTY, CERT).unwrap_err();
        assert_eq!(refused.code(), "policy_refused");
        assert_eq!(w.journal.events.len(), 1);
    }
    let mut w = World::default();
    let service = w.run(&principal(PrincipalKind::Service, "svc"), MAIN, DECLARE_UNCERTAINTY, CERT);
    assert_eq!(service.unwrap_err().code(), "policy_refused");
    let def = command_defs().into_iter().find(|d| d.id == "unc.declare_uncertainty").unwrap();
    assert_eq!(def.mcp_projection, Projection::Exposed);
}

#[test]
fn decl_ac5_ac6_a_second_declaration_names_the_first_and_both_replay() {
    let mut w = World::default();
    let first = w.declare(CERT).unwrap();
    let second = w.declare(r#"{"char":"C-001","U":"0.005","unit":"mm","source":"new"}"#).unwrap();
    assert_eq!(text(&second, "supersedes"), text(&first, "statement_digest"));
    assert_eq!(w.journal.events.len(), 2);
    let (outcome, state) = replay(&Declarations::default(), &catalogue(), &w.journal.events);
    assert_eq!((outcome, &state), (ReplayOutcome::Identical, &w.declarations));
    // Out of order, with other numbers, or cut short.
    let swapped: Vec<_> = w.journal.events.iter().rev().cloned().collect();
    assert_eq!(replay(&Declarations::default(), &catalogue(), &swapped).0, ReplayOutcome::Divergent);
    let forged = String::from_utf8(w.journal.events[0].clone()).unwrap().replace("0.004", "0.003").into_bytes();
    assert_eq!(replay(&Declarations::default(), &catalogue(), &[forged]).0, ReplayOutcome::Divergent);
    let cut = w.journal.events[0][1..].to_vec();
    assert_eq!(replay(&Declarations::default(), &catalogue(), &[cut]).0, ReplayOutcome::NotReplayable);
}

// ------------------------------------------------------------------ UNC.UEC.EXPL

fn keys(v: &CValue, out: &mut Vec<String>) {
    match v {
        CValue::Obj(o) => o.iter().for_each(|(k, v)| {
            out.push(k.clone());
            keys(v, out);
        }),
        CValue::Arr(a) => a.iter().for_each(|v| keys(v, out)),
        _ => {}
    }
}

#[test]
fn expl_ac1_a_result_without_uncertainty_has_a_reason_a_fix_and_no_number() {
    let mut w = World::default();
    let e = w.read(EXPLAIN_RESULT, r#"{"result":"R0"}"#).unwrap();
    assert_eq!((text(&e, "label"), text(&e, "reason")), ("not evaluated", "instrument_missing"));
    let CValue::Arr(fixes) = at(&e, "fixes") else { panic!() };
    let commands: Vec<&str> = fixes.iter().map(|f| text(f, "command")).collect();
    assert_eq!(commands, ["unc.bind_instrument_model@1"]);
    let mut names = Vec::new();
    keys(&e, &mut names);
    keys(&w.read(SHOW_STATEMENT, r#"{"result":"R0"}"#).unwrap(), &mut names);
    assert!(["U", "u_std", "interval", "expanded", "k"].iter().all(|n| !names.iter().any(|k| k == n)), "{names:?}");
}

#[test]
fn expl_ac2_the_largest_contributors_come_first_with_their_stored_shares() {
    let mut w = World::default();
    let rows = |w: &mut World, params: &str| -> Vec<(String, f64)> {
        let e = w.read(EXPLAIN_RESULT, params).unwrap();
        let CValue::Arr(rows) = at(&e, "contributors") else { panic!() };
        rows.iter().map(|r| (text(r, "input").to_owned(), text(r, "variance_share").parse().unwrap())).collect()
    };
    let want = |ids: &[&str]| -> Vec<(String, f64)> {
        ids.iter().map(|id| ((*id).to_owned(), SHARES.iter().find(|(i, _)| i == id).unwrap().1)).collect()
    };
    assert_eq!(rows(&mut w, r#"{"result":"R2","top":3}"#), want(&["c4", "c2", "c3"]));
    assert_eq!(rows(&mut w, r#"{"result":"R2"}"#), want(&["c4", "c2", "c3", "c5", "c1"]));
    for top in ["0", "101", "2.5"] {
        let refused = w.read(EXPLAIN_RESULT, &format!(r#"{{"result":"R2","top":{top}}}"#)).unwrap_err();
        assert_eq!(refused.code(), "top_out_of_range");
    }
}

#[test]
fn expl_ac3_ac4_the_statement_is_shown_as_stored_and_an_unknown_result_is_named() {
    let mut w = World::default();
    let shown = w.read(SHOW_STATEMENT, r#"{"result":"R1"}"#).unwrap();
    assert_eq!(to_canonical_bytes(&shown).unwrap(), stored("uec1_declared.json").canonical_json());
    let e = w.read(EXPLAIN_RESULT, r#"{"result":"R1"}"#).unwrap();
    assert_eq!((text(&e, "label"), text(at(&e, "method"), "U")), ("declared", "4e-6"));
    for command in [SHOW_STATEMENT, EXPLAIN_RESULT] {
        assert_eq!(w.read(command, r#"{"result":"R9"}"#).unwrap_err().code(), "result_not_found");
    }
    assert!(w.journal.events.is_empty());
}

/// D-108: the answer about a declared uncertainty has the calculated one beside it, with both values and the sentence.
#[test]
fn a_calculated_uncertainty_that_was_not_used_is_shown() {
    let mut w = World::default();
    let before = w.read(EXPLAIN_RESULT, r#"{"result":"R3"}"#).unwrap();
    let CValue::Obj(o) = &before else { panic!() };
    assert!(!o.contains_key("calculated_not_used"), "{before:?}");
    w.declare(r#"{"char":"C-R3","U":"1","unit":"um","source":"s"}"#).unwrap();
    let e = w.read(EXPLAIN_RESULT, r#"{"result":"R3"}"#).unwrap();
    assert_eq!((text(&e, "label"), text(at(&e, "method"), "U")), ("declared", "1e-6"));
    let other = at(&e, "calculated_not_used");
    assert_eq!((text(other, "U"), text(other, "k"), text(other, "method")), ("3e-6", "2.0", "LPU"));
    assert_eq!(text(other, "notice"), "calculated by a version that has not been released");
    assert_eq!(text(other, "statement_digest"), unreleased().digest().as_str());
}

/// AC-5: the reads are functions of the project and the declarations.
#[test]
fn expl_ac5_the_same_calls_give_the_same_bytes() {
    let run = || {
        let mut w = World::default();
        [
            (EXPLAIN_RESULT, r#"{"result":"R0"}"#),
            (EXPLAIN_RESULT, r#"{"result":"R2","top":3}"#),
            (SHOW_STATEMENT, r#"{"result":"R1"}"#),
        ]
        .map(|(c, p)| to_canonical_bytes(&w.read(c, p).unwrap()).unwrap())
    };
    assert_eq!(run(), run());
}

#[test]
fn a_declaration_never_replaces_an_evaluated_uncertainty() {
    let mut w = World::default();
    for id in ["C-R0", "C-R1", "C-R2"] {
        w.declare(&format!(r#"{{"char":"{id}","U":"1","unit":"um","source":"s"}}"#)).unwrap();
    }
    let class = |w: &World, r: &str| {
        let s = w.declarations.statement_of(&Project.result(r).unwrap()).unwrap();
        (s.method(), s.expanded().map(|e| e.value))
    };
    assert_eq!(class(&w, "R0"), (Some(Method::Declared), Some(1e-6)));
    assert_eq!(class(&w, "R1"), (Some(Method::Declared), Some(1e-6)));
    assert_eq!(class(&w, "R2").0, Some(Method::Mcm));
    // Only what a program that is not released calculated gives way (D-108), and it counts as long as nobody has
    // declared anything.
    let mut result = Project.result("R2").unwrap();
    let trial = unreleased();
    result.statement = Some(trial.clone());
    assert_eq!(Declarations::default().statement_of(&result).unwrap(), trial);
    result.characteristic = Project.result("R1").unwrap().characteristic;
    assert_eq!(w.declarations.statement_of(&result).unwrap().method(), Some(Method::Declared));
    // Whoever gets the declared one gets the other one too, and only then.
    assert_eq!(w.declarations.in_force(&result).unwrap().not_used, Some(trial));
    assert_eq!(Declarations::default().in_force(&result).unwrap().not_used, None);
    for r in ["R0", "R1", "R2"] {
        assert_eq!(w.declarations.in_force(&Project.result(r).unwrap()).unwrap().not_used, None, "{r}");
    }
}

/// D-118: a declaration of a script takes the place of nothing that a person declared or that was calculated. It is
/// shown beside it.
#[test]
fn a_declared_proposal_pushes_nothing_aside() {
    let mut w = World::default();
    let bot = principal(PrincipalKind::Script, "bot");
    let of = |c: &str, u: &str| format!(r#"{{"char":"{c}","U":"{u}","unit":"um","source":"s"}}"#);
    let script = |w: &mut World, c: &str| w.run(&bot, MAIN, DECLARE_UNCERTAINTY, &of(c, "0.1")).unwrap();
    // Without anything else a proposal is what there is.
    assert_eq!(at(&script(&mut w, "C-R0"), "in_force"), &CValue::Bool(true));
    let first = w.declare(&of("C-R0", "5")).unwrap();
    assert!(!text(&first, "supersedes").is_empty());
    let second = script(&mut w, "C-R0");
    assert_eq!(at(&second, "in_force"), &CValue::Bool(false));
    let CValue::Obj(o) = &second else { panic!() };
    assert!(!o.contains_key("supersedes"));
    let e = w.read(EXPLAIN_RESULT, r#"{"result":"R0"}"#).unwrap();
    assert_eq!((text(at(&e, "method"), "U"), text(at(&e, "proposed"), "U")), ("5e-6", "1e-7"));
    // The 3 um that a program calculated which is not released stays as well.
    script(&mut w, "C-R3");
    let e = w.read(EXPLAIN_RESULT, r#"{"result":"R3"}"#).unwrap();
    assert_eq!((text(at(&e, "method"), "U"), text(at(&e, "proposed"), "U")), ("3e-6", "1e-7"));
    // The events alone give the same, and a person ends the matter.
    let (outcome, again) = replay(&Declarations::default(), &catalogue(), &w.journal.events);
    assert_eq!((outcome, &again), (ReplayOutcome::Identical, &w.declarations));
    w.declare(&of("C-R0", "2")).unwrap();
    let e = w.read(EXPLAIN_RESULT, r#"{"result":"R0"}"#).unwrap();
    let CValue::Obj(o) = &e else { panic!() };
    assert!(text(at(&e, "method"), "U") == "2e-6" && !o.contains_key("proposed"));
}

/// Earlier versions let a script's declaration take the place of a person's, so the next one named that as superseded.
/// Such journals still load, and by the rules of today: person, script, person; and person, script, script.
#[test]
fn journals_of_earlier_versions_still_load() {
    let of = |u: &str| format!(r#"{{"char":"C-R0","U":"{u}","unit":"um","source":"s"}}"#);
    let bot = principal(PrincipalKind::Script, "bot");
    for last_is_a_person in [true, false] {
        let mut w = World::default();
        w.declare(&of("5")).unwrap();
        w.run(&bot, MAIN, DECLARE_UNCERTAINTY, &of("0.1")).unwrap();
        match last_is_a_person {
            true => w.declare(&of("2")).unwrap(),
            false => w.run(&bot, MAIN, DECLARE_UNCERTAINTY, &of("0.2")).unwrap(),
        };
        // Each event as it was written then: it names the one before.
        let mut before: Option<fid_types::Digest> = None;
        let mut old = Vec::new();
        for bytes in &w.journal.events {
            let CValue::Obj(mut event) = parse(bytes).unwrap() else { panic!() };
            let CValue::Obj(statement) = &event["statement"] else { panic!() };
            let made = to_canonical_bytes(&CValue::Obj(statement.clone())).unwrap();
            let mut parts = UncertaintyStatement::parse_canonical(&made).unwrap().to_parts();
            parts.provenance.supersedes = before;
            let made = UncertaintyStatement::new(parts).unwrap();
            before = Some(made.digest());
            event.insert("statement".into(), parse(made.canonical_json()).unwrap());
            old.push(to_canonical_bytes(&CValue::Obj(event)).unwrap());
        }
        let (outcome, state) = replay(&Declarations::default(), &catalogue(), &old);
        assert_eq!(outcome, ReplayOutcome::Identical, "{last_is_a_person}");
        let u = |s: &UncertaintyStatement| s.expanded().unwrap().value;
        let in_force = u(&state.get("C-R0").unwrap().statement);
        let proposed = state.proposed("C-R0").map(u);
        assert_eq!((in_force, proposed), if last_is_a_person { (2e-6, None) } else { (5e-6, Some(2e-7)) });
        // Anything else is still refused.
        old.swap(1, 2);
        assert_eq!(replay(&Declarations::default(), &catalogue(), &old).0, ReplayOutcome::Divergent);
    }
}

/// A script's 0.1 um goes before the uncertainty that the results file claims, which is shown beside it. A person who
/// declares one has seen the file.
#[test]
fn a_proposal_does_not_hide_a_claimed_uncertainty() {
    let of = r#"{"char":"C-R1","U":"0.1","unit":"um","source":"s"}"#;
    let mut w = World::default();
    let claimed = Project.result("R1").unwrap().statement.unwrap();
    assert!(claimed.is_claimed());
    w.run(&principal(PrincipalKind::Script, "bot"), MAIN, DECLARE_UNCERTAINTY, of).unwrap();
    let now = |w: &World| w.declarations.in_force(&Project.result("R1").unwrap()).unwrap();
    assert_eq!((now(&w).statement.expanded().unwrap().value, now(&w).not_used), (1e-7, Some(claimed)));
    w.declare(of).unwrap();
    assert_eq!(now(&w).not_used, None);
}

/// 1 in is 0.0254 m exactly; a limit in degrees has no exact decimal.
#[test]
fn a_value_becomes_the_exact_decimal_of_its_si_unit() {
    let c = catalogue();
    let si = |t: &str, u: &str, q| to_si(t, u, q, &c).map(|s| (s.decimal.to_string(), s.nearest));
    let same = |t: &str| (fid_num::kdec::Decimal::parse(t).unwrap().to_string(), t.parse::<f64>().unwrap());
    assert_eq!(si("1", "in", Quantity::Length).unwrap(), same("0.0254"));
    assert_eq!(si("-12.5", "um", Quantity::Length).unwrap(), same("-0.0000125"));
    assert_eq!(si("0.1", "rad", Quantity::Angle).unwrap(), same("0.1"));
    assert_eq!(si("1", "deg", Quantity::Angle), Err(ResultsError::UnitNotExact));
    assert_eq!(si("1", "mm", Quantity::Angle), Err(ResultsError::UnitUnknown));
    assert_eq!(si("1,5", "mm", Quantity::Length), Err(ResultsError::NotANumber));
}
