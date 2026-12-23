//! From a results file to a decision: import, declare an uncertainty, choose a rule, decide,
//! explain. Each call opens the project again, so everything comes back from the journal.
//!
//! By hand: C01 is 10.004 mm with limits 9.99 and 10.01 mm and U = 0.004 mm, so a guard band with
//! r = 1 accepts 9.994 to 10.006 and C01 conforms. C02 is 10.008 mm: it is within the limits, and
//! outside the guard band.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::{Envelope, ErrorCode, Outcome};
use std::path::{Path, PathBuf};

const GUARD: &str = "dr:guard-band(r=1)@1";
const SIMPLE: &str = "dr:simple-acceptance@1";
const CSV: &str = "characteristic_id;actual;unit;lsl;usl;status;nominal\n\
                   C01;10,004;mm;9,99;10,01;OK;10\n\
                   C02;10,008;mm;9,99;10,01;OK;10\n";
const MAP: &str = r#"{"schema":"colmap@1","id":"example.results","version":"1.0.0","layout":"long",
"dialect":{"delimiter":"semicolon","decimal_mark":",","header":true,"quote":"rfc4180","encoding":"utf-8","line_ending":"lf"},
"columns":[{"field":"characteristic_id","header":"characteristic_id","required":true},
{"field":"actual","header":"actual","required":true},{"field":"unit","header":"unit","required":true},
{"field":"lower_limit","header":"lsl","required":false},{"field":"upper_limit","header":"usl","required":false},
{"field":"status","header":"status","required":false},{"field":"nominal","header":"nominal","required":false}]}"#;

fn s(t: &str) -> CValue {
    CValue::Str(t.into())
}

struct Project(PathBuf);

impl Project {
    fn new(name: &str) -> Project {
        Project::with(name, CSV)
    }

    fn with(name: &str, csv: &str) -> Project {
        let p = Project::empty(name);
        std::fs::write(p.0.join("in/results.csv"), csv).unwrap();
        p.import();
        p
    }

    fn empty(name: &str) -> Project {
        let base = temp_dir(name);
        new_project(&base);
        std::fs::create_dir(base.join("in")).unwrap();
        std::fs::write(base.join("in/map.json"), MAP).unwrap();
        Project(base)
    }

    fn import(&self) {
        let params = [
            ("source", s("root:in/results.csv")),
            ("map", s("root:in/map.json")),
            ("source_software", s("Other CMM")),
            ("source_version", s("1")),
            ("create_missing", CValue::Bool(true)),
        ];
        let done = self.script("import.results_csv@1", &params);
        assert_eq!(done.outcome, Outcome::Committed, "{done:?}");
    }

    /// A new part with a revision, a plan, a run and a stage; the IDs of plan and stage.
    fn stage(&self, part: &str) -> (String, String) {
        let make = |command: &str, params: &[(&str, CValue)], name: &str| text(&self.done(true, command, params), name);
        let part = make("project.create_part@1", &[("label", s(part))], "part");
        let revision = make("project.create_revision@1", &[("part", s(&part)), ("label", s("A"))], "revision");
        self.stage_of(&revision)
    }

    /// A new plan of a revision with a run and a stage; the IDs of plan and stage.
    fn stage_of(&self, revision: &str) -> (String, String) {
        let make = |command: &str, params: &[(&str, CValue)], name: &str| text(&self.done(true, command, params), name);
        let plan = make("project.create_plan@1", &[("revision", s(revision))], "plan");
        let run = make("project.create_run@1", &[("plan", s(&plan)), ("revision", s(revision))], "run");
        let stage = make("project.add_stage@1", &[("run", s(&run)), ("label", s(&format!("S-{plan}")))], "stage");
        (plan, stage)
    }

    fn call(&self, person: bool, command: &str, params: &[(&str, CValue)]) -> Envelope {
        let root = |id: &str, kind: &str, dir: &Path| {
            obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))])
        };
        let roots = Roots::from_value(&CValue::Arr(vec![
            root("work", "export", &self.0),
            root("in", "import", &self.0.join("in")),
        ]));
        let session = if person { confirming_host() } else { plain_host() };
        let mut h = host(session, PortKind::Cli, roots.unwrap());
        if person {
            h.confirm_human().unwrap();
        }
        h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
        send(&mut tracker(h.into_transport()), command, obj(params))
    }

    fn script(&self, command: &str, params: &[(&str, CValue)]) -> Envelope {
        self.call(false, command, params)
    }

    fn done(&self, person: bool, command: &str, params: &[(&str, CValue)]) -> CValue {
        let e = self.call(person, command, params);
        assert!(matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{command} {e:?}");
        e.result.unwrap()
    }

    /// The command entries of the journal. Each confirmed person adds an entry of another kind.
    fn commands(&self) -> usize {
        let headers = journal_headers(&self.0.join("p"));
        headers.iter().filter(|h| text_at(h, &["kind"]).as_deref() == Some("command")).count()
    }

    fn decide(&self, id: &str) -> CValue {
        self.done(false, "decide.evaluate_rule@1", &[("result", s(id))])
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn declare(id: &str, u: &str, unit: &str) -> [(&'static str, CValue); 4] {
    [("char", s(id)), ("U", s(u)), ("unit", s(unit)), ("source", s("gauge cert 123"))]
}

fn change(ids: &[&str], reason: Option<&str>) -> Vec<(&'static str, CValue)> {
    let chars = CValue::Arr(ids.iter().map(|i| s(i)).collect());
    let mut out = vec![("chars", chars), ("rule", s(GUARD))];
    out.extend(reason.map(|r| ("reason", s(r))));
    out
}

fn text(v: &CValue, key: &str) -> String {
    text_at(v, &[key]).unwrap_or_default()
}

fn flag(v: &CValue, key: &str) -> bool {
    matches!(v, CValue::Obj(o) if o[key] == CValue::Bool(true))
}

fn refused(e: Envelope) -> (ErrorCode, String) {
    assert_eq!(e.outcome, Outcome::Failed, "{e:?}");
    let why = format!("{} {}", detail(&e, "detail").unwrap_or_default(), e.error.as_ref().unwrap().message);
    (e.error.unwrap().code, why)
}

#[test]
fn an_imported_result_gets_an_uncertainty_a_rule_and_a_decision() {
    let p = Project::new("decide");
    // What the other program said is a label, and there is no uncertainty.
    let d = p.decide("C01");
    assert_eq!((text(&d, "outcome"), text(&d, "reason")), ("NOT_DECIDABLE".into(), "label_only".into()));
    assert_eq!(text(&d, "source_status"), "OK");
    let e = p.done(false, "unc.explain_result@1", &[("result", s("C01"))]);
    assert_eq!((text(&e, "label"), text(&e, "reason")), ("not evaluated".into(), "u_missing".into()));

    for id in ["C01", "C02"] {
        let r = p.done(true, "unc.declare_uncertainty@1", &declare(id, "0.004", "mm"));
        assert_eq!(text(&r, "author_kind"), "human");
    }
    let statement = p.done(false, "unc.show_statement@1", &[("result", s("C01"))]);
    assert_eq!((text(&statement, "class"), text(&statement, "method")), ("UEC-1".into(), "DECLARED".into()));

    // There are results already, so the rule is changed, with a reason.
    let (_, why) = refused(p.call(true, "decide.bind_rule@1", &change(&["C01"], None)));
    assert!(why.contains("results_exist_use_change_rule"), "{why}");
    let (code, why) = refused(p.call(true, "decide.change_rule@1", &change(&["C01"], None)));
    assert_eq!(code, ErrorCode::ValidationError, "{why}");
    assert!(why.contains("reason_required"), "{why}");
    let before = p.commands();
    assert!(before > 0);
    p.done(true, "decide.change_rule@1", &change(&["C01", "C02"], Some("customer request")));
    assert_eq!(p.commands(), before + 1);

    let d = p.decide("C01");
    assert_eq!((text(&d, "outcome"), text(&d, "rule")), ("CONFORMS".into(), GUARD.into()));
    assert_eq!((text(&d, "resolved_from"), text(&d, "U")), ("char_binding".into(), "4e-6".into()));
    assert_eq!((text(&d, "value"), text(&d, "unit")), ("0.010004".into(), "si:m".into()));
    assert!(flag(&d, "releasable"));
    let CValue::Obj(o) = &d else { panic!() };
    // A claim stays a claim.
    assert!(
        matches!(&o["flags"], CValue::Arr(f) if f.contains(&s("claimed_uncertainty")) && f.contains(&s("k_assumed")))
    );
    let e = p.done(false, "decide.explain_decision@1", &[("result", s("C02"))]);
    assert_eq!(text_at(&e, &["decision", "outcome"]).unwrap(), "NONCONFORMS");

    // Another rule to try, and the way back.
    let what_if = [("result", s("C02")), ("rule", s("dr:simple-acceptance@1"))];
    assert_eq!(text(&p.done(false, "decide.evaluate_rule@1", &what_if), "outcome"), "CONFORMS");
    p.done(true, "journal.undo@1", &[]);
    assert_eq!(text(&p.decide("C01"), "reason"), "label_only");
}

/// D-072: a rule and an uncertainty by a script are enough for a decision that can be released, and it names the script.
#[test]
fn what_a_script_chooses_counts_and_names_it() {
    let p = Project::new("decide-script");
    let declared = p.done(false, "unc.declare_uncertainty@1", &declare("C01", "4", "um"));
    assert_eq!(text(&declared, "author_kind"), "script");
    let r = p.done(false, "decide.change_rule@1", &change(&["C01"], Some("nightly")));
    assert_eq!(text(&r, "author_kind"), "script");
    let CValue::Obj(o) = &r else { panic!() };
    let CValue::Arr(bindings) = &o["bindings"] else { panic!() };
    let binding = text(&bindings[0], "binding");
    let d = p.decide("C01");
    assert_eq!((text(&d, "outcome"), text(&d, "rule_author_kind")), ("CONFORMS".into(), "script".into()));
    assert!(flag(&d, "releasable"));
    // Adopting it is a record that nothing waits for.
    p.done(false, "decide.adopt_rule@1", &[("binding", s(&binding))]);
    let again = p.done(true, "unc.declare_uncertainty@1", &declare("C01", "1", "um"));
    assert_eq!(text(&again, "supersedes"), text(&declared, "statement_digest"));
    let CValue::Obj(d) = p.decide("C01") else { panic!() };
    assert_eq!((text(&d["replaced"], "author_kind"), text(&d["replaced"], "U")), ("script".into(), "4e-6".into()));
}

/// The first thing an agent does in a project may be this: its branch comes with the entry.
#[test]
fn an_agent_begins_with_an_uncertainty() {
    let p = Project::new("decide-agent");
    let program = fid_compose::Composition::workspace().unwrap();
    let open = || {
        let roots = roots("work", "export", &p.0);
        let mut h = fid_compose::InProcessHost::with_agent(plain_host(), "Claude", roots, program.clone()).unwrap();
        h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
        tracker(h.into_transport())
    };
    let mut t = open();
    let mut ask = |command: &str, params: &[(&str, CValue)]| {
        let e = send(&mut t, command, obj(params));
        assert_eq!(e.error, None, "{command}");
        e.result.unwrap()
    };
    assert_eq!(text(&ask("unc.declare_uncertainty@1", &declare("C01", "4", "um")), "author_kind"), "agent");
    let CValue::Obj(changed) = ask("decide.change_rule@1", &change(&["C01"], Some("nightly"))) else { panic!() };
    assert_eq!(text(&CValue::Obj(changed), "author_kind"), "agent");
    assert!(flag(&ask("decide.evaluate_rule@1", &[("result", s("C01"))]), "releasable"));
}

#[test]
fn a_wrong_call_changes_nothing_and_says_why() {
    let p = Project::new("decide-refused");
    let before = p.commands();
    assert!(before > 0);
    let what_if = |id: &str| [("result", s(id)), ("rule", s(GUARD))];
    for (command, params, want) in [
        ("unc.declare_uncertainty@1", declare("C01", "-1", "mm").to_vec(), "invalid_number"),
        ("unc.declare_uncertainty@1", declare("C01", "1", "deg").to_vec(), "unit_mismatch"),
        ("unc.declare_uncertainty@1", declare("C99", "1", "mm").to_vec(), "char_not_found"),
        ("unc.explain_result@1", vec![("result", s("C99"))], "result_not_found"),
        ("decide.evaluate_rule@1", what_if("C99").to_vec(), "result_not_found"),
        ("decide.change_rule@1", vec![("rule", s(GUARD)), ("reason", s("r"))], "bad_params"),
    ] {
        let (_, why) = refused(p.call(true, command, &params));
        assert!(why.contains(want), "{command}: {why}");
    }
    assert_eq!(p.commands(), before);
    // A second file with the same characteristic: one result has to be named.
    std::fs::write(p.0.join("in/results.csv"), CSV.replace("10,004", "10,005")).unwrap();
    p.import();
    let (_, why) = refused(p.script("decide.evaluate_rule@1", &what_if("C01")));
    assert!(why.contains("result_ambiguous"), "{why}");
}

/// `UNC.DEC.BIND` AC-6: an agent learns of every command of the domain, also of the one that sets the default (D-072).
#[test]
fn what_an_agent_is_told_of() {
    let transport = host(plain_host(), PortKind::Mcp, Roots::default()).into_transport();
    let listed = send(&mut tracker(transport), "registry.list_commands@1", obj(&[("domain", s("decide"))]));
    let CValue::Obj(o) = listed.result.unwrap() else { panic!() };
    let CValue::Arr(rows) = &o["commands"] else { panic!("{o:?}") };
    let names: Vec<String> = rows.iter().map(|r| text(r, "id")).collect();
    let has = |n: &str| names.iter().any(|id| id.contains(n));
    assert!(has("decide.bind_rule") && has("decide.change_rule"), "{names:?}");
    assert!(has("decide.adopt_rule") && has("decide.set_default_rule"), "{names:?}");
}

/// The case of the review: 10.0079 mm against 10.01 mm with u = 2 um. For k = 2 the guard band ends
/// at 10.006 mm, so it does not conform, however the uncertainty is written down.
#[test]
fn one_knowledge_gives_one_decision_and_a_value_on_the_limit_is_on_it() {
    let p = Project::with(
        "decide-coverage",
        "characteristic_id;actual;unit;lsl;usl;status\nC01;10,0079;mm;9,99;10,01;OK\n\
         C02;25,01;mm;24,99;25,01;OK\nC03;10,01;mm;10,01;10,03;OK\nC04;10,006;mm;9,99;10,01;OK\nC05;10,0100001;mm;9,99;10,01;OK\n",
    );
    let guard = [("result", s("C01")), ("rule", s(GUARD))];
    for (u, unit, k, cover) in [
        ("0.004", "mm", "2", None),
        ("0.002", "mm", "1", None),
        ("2", "um", "1", Some("0.6827")),
        ("3.92", "um", "1.96", Some("0.95")),
        ("0.006", "mm", "3", Some("0.9973")),
    ] {
        let mut declared = declare("C01", u, unit).to_vec();
        declared.push(("k", s(k)));
        declared.extend(cover.map(|c| ("coverage_p", s(c))));
        p.done(true, "unc.declare_uncertainty@1", &declared);
        let d = p.done(false, "decide.evaluate_rule@1", &guard);
        assert_eq!((text(&d, "outcome"), text(&d, "u_used")), ("NONCONFORMS".into(), "4e-6".into()), "{u} {k}");
        assert_eq!(text(&d, "k").parse::<f64>().unwrap(), k.parse::<f64>().unwrap());
        assert_eq!(
            (text(&d, "coverage_p"), text(&d, "interpretation")),
            (cover.unwrap_or("").into(), "provisional".into())
        );
    }
    // k = 3 without a word why: it may come from few readings, so there is no side to state.
    let mut unknown = declare("C01", "0.006", "mm").to_vec();
    unknown.push(("k", s("3")));
    p.done(true, "unc.declare_uncertainty@1", &unknown);
    let d = p.done(false, "decide.evaluate_rule@1", &guard);
    assert_eq!((text(&d, "outcome"), text(&d, "u_used")), ("INDETERMINATE".into(), String::new()));
    // Outside the limits no uncertainty helps, known or not.
    let mut outside = declare("C05", "0.006", "mm").to_vec();
    outside.push(("k", s("3")));
    p.done(true, "unc.declare_uncertainty@1", &outside);
    let o = p.done(false, "decide.evaluate_rule@1", &[("result", s("C05")), ("rule", s(GUARD))]);
    assert_eq!((text(&o, "outcome"), text(&o, "u_used")), ("NONCONFORMS".into(), String::new()));
    let CValue::Obj(o) = &d else { panic!() };
    for f in ["coverage_unknown", "claimed_uncertainty"] {
        assert!(matches!(&o["flags"], CValue::Arr(a) if a.contains(&s(f))), "{f}: {d:?}");
    }

    // On a limit of the tolerance, and on the end of the guard band.
    for (id, rule) in [("C02", "dr:simple-acceptance@1"), ("C03", "dr:simple-acceptance@1"), ("C04", GUARD)] {
        p.done(true, "unc.declare_uncertainty@1", &declare(id, "0.004", "mm"));
        let d = p.done(false, "decide.evaluate_rule@1", &[("result", s(id)), ("rule", s(rule))]);
        assert_eq!(text(&d, "outcome"), "CONFORMS", "{id}: {d:?}");
    }
}

/// `UNC.DEC.BIND` AC-1 and AC-2 on a real plan: the rule and the uncertainty are there before the
/// first result, and the result that comes is decided by them.
#[test]
fn a_rule_is_bound_to_a_planned_characteristic_before_it_is_measured() {
    let p = Project::empty("decide-plan");
    let plan = r#"{"$form":"qif-json/lossless@1","DiameterCharacteristicItem":{"@id":42,"Name":"Bore","CharacteristicNominalId":{"$value":1}}}"#;
    std::fs::write(p.0.join("in/plan.json"), plan).unwrap();
    p.done(false, "import.qif_json@1", &[("source", s("root:in/plan.json")), ("unit", s("mm"))]);
    let bind = [("chars", CValue::Arr(vec![s("42")])), ("rule", s(GUARD))];
    let before = p.commands();
    p.done(true, "decide.bind_rule@1", &bind);
    assert_eq!(p.commands(), before + 1);
    // The plan says it is a diameter.
    let (_, why) = refused(p.call(true, "unc.declare_uncertainty@1", &declare("42", "1", "deg")));
    assert!(why.contains("unit_mismatch"), "{why}");
    p.done(true, "unc.declare_uncertainty@1", &declare("42", "0.004", "mm"));
    let other = [("chars", CValue::Arr(vec![s("43")])), ("rule", s(GUARD))];
    assert!(refused(p.call(true, "decide.bind_rule@1", &other)).1.contains("char_not_found"));
    assert!(refused(p.script("decide.evaluate_rule@1", &[("result", s("42"))])).1.contains("result_not_found"));

    std::fs::write(p.0.join("in/results.csv"), CSV.replace("C01", "42")).unwrap();
    p.import();
    let d = p.decide("42");
    assert_eq!((text(&d, "outcome"), text(&d, "resolved_from")), ("CONFORMS".into(), "char_binding".into()));
    let CValue::Obj(o) = &d else { panic!() };
    assert_eq!(o["rule_changes"], CValue::Arr(vec![]));
    let before = p.commands();
    assert!(refused(p.call(true, "decide.bind_rule@1", &bind)).1.contains("results_exist_use_change_rule"));
    assert_eq!(p.commands(), before);
}

/// A characteristic ID in a file is that of the plan of the run. It may have that plan before it, but
/// not another one, and two documents that count from 1 do not say which of theirs it is.
#[test]
fn imported_results_go_by_the_plan_of_their_run() {
    let p = Project::empty("exchange-plan");
    // Each file has another value: the same file a second time is refused.
    let files = std::cell::Cell::new(0);
    let import = |id: &str, create: bool| {
        files.set(files.get() + 1);
        let file = format!("characteristic_id;actual;unit\n{id};3,{};mm\n", 50 + files.get());
        std::fs::write(p.0.join("in/results.csv"), file).unwrap();
        let params = [
            ("source", s("root:in/results.csv")),
            ("map", s("root:in/map.json")),
            ("source_software", s("Gauge")),
            ("create_missing", CValue::Bool(create)),
        ];
        p.script("import.results_csv@1", &params)
    };
    let (one, stage_1) = p.stage("P1");
    let (two, stage_2) = p.stage("P2");
    for (plan, stage) in [(&one, &stage_1), (&two, &stage_2)] {
        p.done(true, "project.set_active_stage@1", &[("stage", s(stage))]);
        assert!(refused(import("7", false)).1.contains("characteristic_not_found"));
        let done = import(&format!("{plan}/7"), true);
        assert_eq!(done.outcome, Outcome::Committed, "{done:?}");
        // It is the 7 of this plan now, with and without the plan before it.
        for id in ["7".to_owned(), format!("{plan}/7")] {
            let done = import(&id, false);
            assert_eq!(done.outcome, Outcome::Committed, "{id} {done:?}");
        }
    }
    assert!(refused(import(&format!("{one}/7"), false)).1.contains("characteristic_not_found"));

    for (file, name) in [("bore", "Bore"), ("pin", "Pin")] {
        let plan = format!(
            r#"{{"$form":"qif-json/lossless@1","DiameterCharacteristicItem":{{"@id":42,"Name":"{name}","CharacteristicNominalId":{{"$value":1}}}}}}"#
        );
        std::fs::write(p.0.join(format!("in/{file}.json")), plan).unwrap();
        p.done(false, "import.qif_json@1", &[("source", s(&format!("root:in/{file}.json"))), ("unit", s("mm"))]);
        let sent = import("42", false);
        if name == "Bore" {
            assert_eq!(sent.outcome, Outcome::Committed, "{sent:?}");
        } else {
            assert!(refused(sent).1.contains("characteristic_ambiguous"));
        }
    }
}

/// A hint names a command this program has.
#[test]
fn every_suggested_command_exists() {
    let known = fid_compose::Composition::workspace().unwrap().majors();
    let reasons =
        [fid_kunc::Uec0Reason::ModelMissing, fid_kunc::Uec0Reason::InstrumentMissing, fid_kunc::Uec0Reason::UMissing];
    let of_uec = reasons.into_iter().flat_map(fid_unc::uec::fix_commands);
    let of_dec = fid_dec::evaluate::FIXES.iter().flat_map(|(_, commands)| *commands);
    for command in of_uec.chain(of_dec) {
        assert!(known.iter().any(|k| k == command), "{command}");
    }
}

/// The same file imported into two stages gives two results with one ID. It means the one of the
/// active stage, and never the other one silently.
#[test]
fn one_result_id_in_two_stages_means_that_of_the_active_one() {
    let csv = "characteristic_id;before;after;third;unit;lsl;usl;status\nC01;10,004;10,020;10,006;mm;9,99;10,01;OK\n";
    let p = Project::empty("decide-stages");
    std::fs::write(p.0.join("in/results.csv"), csv).unwrap();
    let map = |column: &str, id: &str| {
        let map = MAP.replace(r#""header":"actual""#, &format!(r#""header":"{column}""#));
        std::fs::write(p.0.join("in/map.json"), map.replace("example.results", id)).unwrap();
    };
    let make = |command: &str, params: &[(&str, CValue)], name: &str| text(&p.done(true, command, params), name);
    let part = make("project.create_part@1", &[("label", s("P"))], "part");
    let revision = make("project.create_revision@1", &[("part", s(&part)), ("label", s("A"))], "revision");
    let plan = make("project.create_plan@1", &[("revision", s(&revision))], "plan");
    let run = make("project.create_run@1", &[("plan", s(&plan)), ("revision", s(&revision))], "run");
    let activate = |label: &str| {
        let stage = make("project.add_stage@1", &[("run", s(&run)), ("label", s(label))], "stage");
        p.done(true, "project.set_active_stage@1", &[("stage", s(&stage))]);
    };
    activate("A");
    map("before", "example.before");
    p.import();
    let id = text(&p.done(false, "decide.evaluate_rule@1", &[("result", s("C01")), ("rule", s(SIMPLE))]), "result");
    activate("B");
    map("after", "example.after");
    p.import();
    p.done(true, "unc.declare_uncertainty@1", &declare("C01", "0.001", "mm"));
    for name in ["C01", &id] {
        let d = p.done(false, "decide.evaluate_rule@1", &[("result", s(name)), ("rule", s(SIMPLE))]);
        assert_eq!((text(&d, "value"), text(&d, "outcome")), ("0.01002".into(), "NONCONFORMS".into()), "{name}");
        // A person reads it in their units, with a unit at every number.
        let read = fid_cli::units::readable(&d, None, Default::default());
        assert_eq!((text(&read, "value"), text(&read, "upper_limit")), ("10.02 mm".into(), "10.01 mm".into()));
    }
    let changed = p.done(true, "decide.change_rule@1", &change(&["C01"], Some("r")));
    let CValue::Obj(o) = &changed else { panic!() };
    assert_eq!(o["marked_results"], CValue::Arr(vec![s(&id)]));
    let marks = || {
        let d = p.done(false, "decide.evaluate_rule@1", &[("result", s("C01"))]);
        let CValue::Obj(o) = &d else { panic!() };
        let CValue::Arr(changes) = &o["rule_changes"] else { panic!() };
        changes.len()
    };
    assert_eq!(marks(), 1);
    // The same file once more with a third column has the ID again and a value that was not there at the change.
    activate("C");
    map("third", "example.third");
    p.import();
    assert_eq!(marks(), 0);
}

/// Importing the file again does not make a new measurement of it: the mark of the changed rule stays, whoever is
/// named as the source, and also if the limits are left out.
#[test]
fn a_file_imported_again_keeps_the_mark_of_a_changed_rule() {
    let p = Project::empty("decide-again");
    let map = MAP.replace(r#""decimal_mark":",""#, r#""decimal_mark":".""#);
    std::fs::write(p.0.join("in/map.json"), &map).unwrap();
    let csv = "characteristic_id;actual;unit;lsl;usl;status;nominal\nC02;10.008;mm;9.99;10.01;OK;10\n";
    std::fs::write(p.0.join("in/results.csv"), csv).unwrap();
    let make = |command: &str, params: &[(&str, CValue)], name: &str| text(&p.done(true, command, params), name);
    let part = make("project.create_part@1", &[("label", s("P"))], "part");
    let revision = make("project.create_revision@1", &[("part", s(&part)), ("label", s("A"))], "revision");
    let plan = make("project.create_plan@1", &[("revision", s(&revision))], "plan");
    let run = make("project.create_run@1", &[("plan", s(&plan)), ("revision", s(&revision))], "run");
    let activate = |label: &str| {
        let stage = make("project.add_stage@1", &[("run", s(&run)), ("label", s(label))], "stage");
        p.done(true, "project.set_active_stage@1", &[("stage", s(&stage))]);
    };
    let decided = || {
        let d = p.done(false, "decide.evaluate_rule@1", &[("result", s("C02"))]);
        let CValue::Obj(o) = &d else { panic!() };
        let CValue::Arr(changes) = &o["rule_changes"] else { panic!() };
        (text(&d, "result"), text(&d, "outcome"), changes.len())
    };
    activate("A");
    p.import();
    p.done(true, "unc.declare_uncertainty@1", &declare("C02", "0.004", "mm"));
    for (rule, outcome, marks) in [(GUARD, "NONCONFORMS", 1), (SIMPLE, "CONFORMS", 2)] {
        let change = [("chars", CValue::Arr(vec![s("C02")])), ("rule", s(rule)), ("reason", s("r"))];
        p.done(true, "decide.change_rule@1", &change);
        assert_eq!((decided().1.as_str(), decided().2), (outcome, marks));
    }
    let (id, ..) = decided();
    activate("B");
    p.import();
    assert_eq!(decided(), (id.clone(), "CONFORMS".into(), 2));
    // Without the upper limit there is another decision, but no other measurement.
    let open = map.replace(r#",{"field":"upper_limit","header":"usl","required":false}"#, "");
    assert_ne!(open, map);
    activate("C");
    std::fs::write(p.0.join("in/map.json"), open.replace("example.results", "example.open")).unwrap();
    p.import();
    assert_eq!((decided().0, decided().2), (id.clone(), 2));
    let same_value = || {
        let CValue::Obj(e) = p.done(false, "unc.explain_result@1", &[("result", s("C02"))]) else { panic!() };
        e["same_value_from"].clone()
    };
    assert_eq!(same_value(), CValue::Arr(vec![]));
    // Another word for the status makes another file and another result. The explanation says that the value was there before.
    activate("D");
    std::fs::write(p.0.join("in/results.csv"), csv.replace("OK", "ok")).unwrap();
    p.import();
    assert!(decided().0 != id && decided().2 == 0);
    let before = fid_kci::kci::sha256_digest(csv.as_bytes());
    assert_eq!(same_value(), CValue::Arr(vec![s(before.as_str())]));
    // Whatever its ID is, the change stands at the characteristic: twice after one result.
    let of_characteristic = || {
        let CValue::Obj(d) = p.done(false, "decide.explain_decision@1", &[("result", s("C02"))]) else { panic!() };
        let CValue::Obj(d) = &d["decision"] else { panic!() };
        let CValue::Arr(all) = &d["characteristic_changes"] else { panic!() };
        let CValue::Arr(flags) = &d["flags"] else { panic!() };
        assert_eq!(flags.contains(&s("rule_changed_after_results")), !all.is_empty());
        all.iter()
            .map(|c| {
                let CValue::Obj(row) = c else { panic!() };
                (text(c, "new_rule"), row["results"].clone())
            })
            .collect::<Vec<_>>()
    };
    let both = [GUARD, SIMPLE].map(|r| (r.to_owned(), CValue::Num(1.0))).to_vec();
    assert_eq!(of_characteristic(), both);
    // The unchanged file with a map that takes a column for the part has another ID again.
    let part = map.replace(r#""columns":["#, r#""columns":[{"field":"part_id","header":"status","required":true},"#);
    let part = part.replace(",\n{\"field\":\"status\",\"header\":\"status\",\"required\":false}", "");
    assert!(part.contains("part_id") && !part.contains(r#""field":"status""#));
    activate("E");
    std::fs::write(p.0.join("in/results.csv"), csv).unwrap();
    std::fs::write(p.0.join("in/map.json"), part.replace("example.results", "example.part")).unwrap();
    p.import();
    assert!(decided().0 != id && decided().2 == 0);
    assert_eq!(of_characteristic(), both);
}

/// Two parts whose plans both have a characteristic C01. What is declared or chosen for one says
/// nothing about the other: its uncertainty would otherwise give the second a false CONFORMS.
#[test]
fn a_characteristic_of_one_part_is_not_that_of_another() {
    let p = Project::empty("decide-parts");
    let [first, second] = ["P1", "P2"].map(|part| p.stage(part));
    let [(plan_1, stage_1), (plan_2, stage_2)] = [&first, &second];
    let import = |stage: &str, value: &str| {
        p.done(true, "project.set_active_stage@1", &[("stage", s(stage))]);
        std::fs::write(p.0.join("in/results.csv"), CSV.replace("10,004", value)).unwrap();
        p.import();
    };
    import(stage_1, "10,004");
    // Half a micrometre, for the part that is measured so well.
    let declared = p.done(true, "unc.declare_uncertainty@1", &declare("C01", "0.0005", "mm"));
    assert_eq!(text(&declared, "characteristic"), format!("{plan_1}/C01"));
    p.done(true, "decide.change_rule@1", &change(&["C01"], Some("r")));
    import(stage_2, "10,0095");

    // The plain ID is in two plans now. The one in the active stage is not picked.
    let (one, two) = (format!("{plan_1}/C01"), format!("{plan_2}/C01"));
    for (command, params) in [
        ("decide.evaluate_rule@1", vec![("result", s("C01"))]),
        ("unc.explain_result@1", vec![("result", s("C01"))]),
        ("unc.declare_uncertainty@1", declare("C01", "0.004", "mm").to_vec()),
        ("decide.change_rule@1", change(&["C01"], Some("r"))),
    ] {
        let (code, why) = refused(p.call(true, command, &params));
        assert_eq!(code, ErrorCode::ValidationError, "{why}");
        assert!(why.contains("in_several_plans") && why.contains(&one) && why.contains(&two), "{command}: {why}");
    }
    let d = p.decide(&two);
    assert_eq!((text(&d, "outcome"), text(&d, "reason")), ("NOT_DECIDABLE".into(), "label_only".into()));
    let try_guard = |id: &str| p.done(false, "decide.evaluate_rule@1", &[("result", s(id)), ("rule", s(GUARD))]);
    assert_eq!(text(&try_guard(&two), "reason"), "u_missing");
    // With what belongs to it: 10.0095 is above 10.01 - 0.004.
    p.done(true, "unc.declare_uncertainty@1", &declare(&two, "0.004", "mm"));
    assert_eq!((text(&try_guard(&two), "outcome"), text(&try_guard(&two), "U")), ("NONCONFORMS".into(), "4e-6".into()));

    // The default of a plan reaches its own results only, and has to say which plan.
    let default = |plan: Option<&str>| {
        let mut params = vec![("plan_default", CValue::Bool(true)), ("rule", s(SIMPLE)), ("reason", s("r"))];
        params.extend(plan.map(|x| ("plan", s(x))));
        p.call(true, "decide.change_rule@1", &params)
    };
    assert!(refused(default(None)).1.contains("in_several_plans"));
    assert!(refused(default(Some("11111111-1111-4111-8111-111111111111"))).1.contains("plan_not_found"));
    let CValue::Obj(changed) = default(Some(plan_2)).result.unwrap() else { panic!() };
    let CValue::Arr(marked) = &changed["marked_results"] else { panic!() };
    assert_eq!(marked.len(), 2, "{marked:?}");
    assert!(marked.iter().all(|m| matches!(m, CValue::Str(m) if m.starts_with(plan_2.as_str()))));
    assert_eq!(text(&p.decide(&two), "resolved_from"), "plan_default");
    p.done(true, "project.set_active_stage@1", &[("stage", s(stage_1))]);
    let d = p.decide(&one);
    assert_eq!(
        (text(&d, "outcome"), text(&d, "U"), text(&d, "resolved_from")),
        ("CONFORMS".into(), "5e-7".into(), "char_binding".into())
    );
    let other = p.decide(&format!("{plan_1}/C02"));
    assert_eq!(
        (text(&other, "resolved_from"), text(&other, "rule")),
        ("transcription".into(), "dr:as-reported-by-source@1".into())
    );

    // Once the second stage is removed, its results are no results and the plain ID means one again.
    p.done(true, "project.remove_stage@1", &[("stage", s(stage_2))]);
    assert_eq!(text(&p.decide("C01"), "characteristic"), one);
    assert!(refused(p.script("decide.evaluate_rule@1", &[("result", s(&two))])).1.contains("result_not_found"));
}

/// QIF documents number their characteristics from 1. Two plans of one part, each with a 42.
#[test]
fn two_plans_of_one_part_do_not_share_a_number() {
    let p = Project::empty("decide-plans");
    let part = text(&p.done(true, "project.create_part@1", &[("label", s("P"))]), "part");
    let revision = [("part", s(&part)), ("label", s("A"))];
    let revision = text(&p.done(true, "project.create_revision@1", &revision), "revision");
    let plans = [p.stage_of(&revision), p.stage_of(&revision)];
    let document = |kind: &str| {
        format!(
            r#"{{"$form":"qif-json/lossless@1","{kind}CharacteristicItem":{{"@id":42,"Name":"N","CharacteristicNominalId":{{"$value":1}}}}}}"#
        )
    };
    for ((plan, stage), kind) in plans.iter().zip(["Diameter", "Radius"]) {
        p.done(true, "project.set_active_stage@1", &[("stage", s(stage))]);
        std::fs::write(p.0.join("in/plan.json"), document(kind)).unwrap();
        p.done(false, "import.qif_json@1", &[("source", s("root:in/plan.json")), ("unit", s("mm"))]);
        let id = format!("{plan}/42");
        let params = [("chars", CValue::Arr(vec![s(&id)])), ("rule", s(GUARD))];
        if kind == "Diameter" {
            p.done(true, "decide.bind_rule@1", &params);
            p.done(true, "unc.declare_uncertainty@1", &declare(&id, "0.0005", "mm"));
        }
    }
    for result in [
        p.call(true, "unc.declare_uncertainty@1", &declare("42", "0.004", "mm")),
        p.call(true, "decide.bind_rule@1", &[("chars", CValue::Arr(vec![s("42")])), ("rule", s(GUARD))]),
    ] {
        assert!(refused(result).1.contains("in_several_plans"));
    }
    // A result of the second plan, whose stage is the active one.
    std::fs::write(p.0.join("in/results.csv"), CSV.replace("C01", "42")).unwrap();
    p.import();
    let d = p.decide(&format!("{}/42", plans[1].0));
    assert_eq!((text(&d, "reason"), text(&d, "resolved_from")), ("label_only".into(), "transcription".into()));
}

/// What is measured before there is a run stays apart from the parts that come later, even when the run
/// of the first one takes the stage over.
#[test]
fn what_came_before_the_first_run_is_not_that_of_a_part() {
    let p = Project::new("decide-adopt");
    p.done(true, "unc.declare_uncertainty@1", &declare("C01", "0.0005", "mm"));
    p.done(true, "decide.change_rule@1", &change(&["C01"], Some("r")));
    let before = text(&p.decide("C01"), "characteristic");
    let (plan, stage) = p.stage("P1");
    let d = p.decide("C01");
    assert_eq!((text(&d, "outcome"), text(&d, "characteristic")), ("CONFORMS".into(), before.clone()));

    // The stage of the new part is active and has nothing yet: the plain ID does not reach back.
    p.done(true, "project.set_active_stage@1", &[("stage", s(&stage))]);
    let commands = p.commands();
    for (command, params) in [
        ("unc.declare_uncertainty@1", declare("C01", "0.0001", "mm").to_vec()),
        ("decide.change_rule@1", change(&["C01"], Some("r"))),
    ] {
        let (_, why) = refused(p.call(true, command, &params));
        assert!(why.contains("in_other_plan") && why.contains(&before), "{command}: {why}");
    }
    assert_eq!(p.commands(), commands);
    std::fs::write(p.0.join("in/results.csv"), CSV.replace("10,004", "10,0095")).unwrap();
    p.import();
    let d = p.decide(&format!("{plan}/C01"));
    assert_eq!((text(&d, "reason"), text(&d, "resolved_from")), ("label_only".into(), "transcription".into()));
}

/// A project without data has no plan whose default could be set: the first real stage would replace it
/// and the rule would be lost without a word.
#[test]
fn an_empty_project_has_no_plan_default() {
    let p = Project::empty("decide-empty");
    let default = [("plan_default", CValue::Bool(true)), ("rule", s(GUARD))];
    assert!(refused(p.call(true, "decide.bind_rule@1", &default)).1.contains("plan_not_found"));
    let (plan, stage) = p.stage("P1");
    p.done(true, "project.set_active_stage@1", &[("stage", s(&stage))]);
    let CValue::Obj(bound) = p.done(true, "decide.bind_rule@1", &default) else { panic!() };
    let CValue::Arr(rows) = &bound["bindings"] else { panic!() };
    assert_eq!(text(&rows[0], "plan"), plan);
    std::fs::write(p.0.join("in/results.csv"), CSV).unwrap();
    p.import();
    assert_eq!(text(&p.decide("C01"), "resolved_from"), "plan_default");
}

/// Files that come in before there is a run may be of two parts, each with a C01. What is declared for
/// one reaches the other, so the decision says that the part is unclear and cannot be released.
#[test]
fn files_of_unclear_parts_are_flagged() {
    let p = Project::new("decide-unclear");
    p.done(true, "unc.declare_uncertainty@1", &declare("C01", "0.0005", "mm"));
    let unclear = |d: &CValue| matches!(d, CValue::Obj(o) if matches!(&o["flags"], CValue::Arr(f) if f.contains(&s("part_unclear"))));
    let rule = |id: &str| [("result", s(id)), ("rule", s(SIMPLE))];
    // Nobody gave k, and the explanation says so.
    let CValue::Obj(e) = p.done(false, "unc.explain_result@1", &[("result", s("C01"))]) else { panic!() };
    assert!(flag(&e["method"], "k_assumed"), "{e:?}");
    let one = p.done(false, "decide.evaluate_rule@1", &rule("C01"));
    assert!(!unclear(&one), "{one:?}");
    std::fs::write(p.0.join("in/results.csv"), CSV.replace("10,004", "10,0095")).unwrap();
    p.import();
    // Each result by its own ID, because C01 has two now.
    let (_, why) = refused(p.script("decide.evaluate_rule@1", &rule("C01")));
    assert!(why.contains("result_ambiguous"), "{why}");
    let again = p.done(false, "decide.evaluate_rule@1", &rule(&text(&one, "result")));
    assert!(unclear(&again) && !flag(&again, "releasable"), "{again:?}");
}

/// A decision names its uncertainty statement by the digest. A report has to find the exact bytes later:
/// after the project was opened again, and also when a later declaration took the place of that one.
#[test]
fn the_statement_of_a_decision_is_found_by_its_digest() {
    let p = Project::new("decide-statement");
    p.done(true, "unc.declare_uncertainty@1", &declare("C01", "0.0005", "mm"));
    let decided = |id: &str| {
        text(&p.done(false, "decide.evaluate_rule@1", &[("result", s(id)), ("rule", s(SIMPLE))]), "statement_digest")
    };
    let (first, none) = (decided("C01"), decided("C02"));
    p.done(true, "unc.declare_uncertainty@1", &declare("C01", "0.0007", "mm"));
    let second = decided("C01");
    assert_ne!(first, second);
    // Every call opens the project again.
    for digest in [&first, &second, &none] {
        let found = p.done(false, "unc.show_statement@1", &[("digest", s(digest))]);
        assert_eq!(&fid_canon::digest(&found).unwrap().to_string(), digest);
    }
    assert_eq!(p.done(false, "unc.show_statement@1", &[("result", s("C01"))]), {
        p.done(false, "unc.show_statement@1", &[("digest", s(&second))])
    });
    let nowhere = format!("sha256:{}", "0".repeat(64));
    assert!(refused(p.script("unc.show_statement@1", &[("digest", s(&nowhere))])).1.contains("statement_not_found"));
    let both = [("digest", s(&first)), ("result", s("C01"))];
    for wrong in [&both[..], &[]] {
        assert!(refused(p.script("unc.show_statement@1", wrong)).1.contains("either result or digest"));
    }
}

/// Files of one plan are for one part. If they give different limits, one of them is for something else,
/// and the uncertainty and the rule of the plan may not be for it.
#[test]
fn files_of_one_plan_with_other_limits_are_flagged() {
    let p = Project::empty("decide-limits");
    let (_, stage) = p.stage("P1");
    p.done(true, "project.set_active_stage@1", &[("stage", s(&stage))]);
    let import = |csv: String| {
        std::fs::write(p.0.join("in/results.csv"), csv).unwrap();
        p.import();
    };
    let decide = |id: &str| p.done(false, "decide.evaluate_rule@1", &[("result", s(id)), ("rule", s(SIMPLE))]);
    let differ = |d: &CValue| matches!(d, CValue::Obj(o) if matches!(&o["flags"], CValue::Arr(f) if f.contains(&s("limits_differ"))));
    import(CSV.to_owned());
    p.done(true, "unc.declare_uncertainty@1", &declare("C01", "0.0005", "mm"));
    let first = text(&decide("C01"), "result");
    // A second measurement of the part: another value and the same limits.
    import(CSV.replace("10,004", "10,005"));
    assert!(!differ(&decide(&first)));
    import(CSV.replace("10,004", "10,006").replace("10,01", "10,02"));
    let d = decide(&first);
    assert!(differ(&d) && !flag(&d, "releasable"), "{d:?}");
}

/// A file without a limit that another file of the plan gives does not get a part released that the other
/// file fails.
#[test]
fn a_missing_limit_is_another_limit() {
    let p = Project::empty("decide-limit-missing");
    let (_, stage) = p.stage("P1");
    p.done(true, "project.set_active_stage@1", &[("stage", s(&stage))]);
    let import = |csv: String| {
        std::fs::write(p.0.join("in/results.csv"), csv).unwrap();
        p.import();
    };
    let bad = CSV.replace("C01;10,004;mm;9,99", "C01;9,98;mm;9,99");
    import(bad.replace("9,98;mm;9,99", "9,98;mm;"));
    p.done(true, "unc.declare_uncertainty@1", &declare("C01", "0.0005", "mm"));
    let decide = |id: &str| p.done(false, "decide.evaluate_rule@1", &[("result", s(id)), ("rule", s(SIMPLE))]);
    let first = text(&decide("C01"), "result");
    let differ = |id: &str| matches!(decide(id), CValue::Obj(o) if matches!(&o["flags"], CValue::Arr(f) if f.contains(&s("limits_differ"))));
    assert_eq!(text(&decide(&first), "outcome"), "CONFORMS");
    // Nothing to say while no file has a lower limit.
    import(bad.replace("9,98;mm;9,99", "9,97;mm;"));
    assert!(!differ(&first));
    import(bad);
    assert!(differ(&first) && !flag(&decide(&first), "releasable"));
    // A decision with limits says what they were not compared with, whether they differ or not.
    assert_eq!(text(&decide(&first), "limits_checked"), "result_files_only");
}

/// A second small uncertainty after a small one does not hide the large one before it, nor does a way in small steps,
/// and what the decision rests on has a name.
#[test]
fn the_largest_earlier_uncertainty_stays_in_sight() {
    let p = Project::new("decide-largest");
    p.done(true, "unc.declare_uncertainty@1", &declare("C01", "10", "um"));
    for (step, u) in ["5.1", "2.6", "1.4", "0.8", "0.8"].into_iter().enumerate() {
        let mut params = declare("C01", u, "um");
        params[3].1 = s(&format!("source {step}"));
        let done = p.done(false, "unc.declare_uncertainty@1", &params);
        let d = p.done(false, "decide.evaluate_rule@1", &[("result", s("C01")), ("rule", s(GUARD))]);
        for answer in [&done, &d, &p.done(false, "unc.explain_result@1", &[("result", s("C01"))])] {
            let CValue::Obj(o) = answer else { panic!() };
            assert_eq!(
                (text(&o["replaced"], "U"), text(&o["replaced"], "author_kind")),
                ("1e-5".into(), "human".into())
            );
            let CValue::Arr(warnings) = &o["warnings"] else { panic!() };
            assert_eq!(warnings.len(), usize::from(step > 0), "{u}");
        }
    }
    let d = p.decide("C01");
    assert_eq!(text(&d, "uncertainty_author_kind"), "script");
    assert!(!text(&d, "uncertainty_by").is_empty());
}

/// A rule that is changed while a stage is removed leaves the same trace as one that is changed before: the results
/// can come back with the file.
#[test]
fn a_rule_changed_while_the_results_were_removed_is_marked() {
    let p = Project::empty("decide-removed");
    std::fs::write(p.0.join("in/map.json"), MAP).unwrap();
    std::fs::write(p.0.join("in/results.csv"), CSV).unwrap();
    let make = |command: &str, params: &[(&str, CValue)], name: &str| text(&p.done(true, command, params), name);
    let part = make("project.create_part@1", &[("label", s("P"))], "part");
    let revision = make("project.create_revision@1", &[("part", s(&part)), ("label", s("A"))], "revision");
    let plan = make("project.create_plan@1", &[("revision", s(&revision))], "plan");
    let run = make("project.create_run@1", &[("plan", s(&plan)), ("revision", s(&revision))], "run");
    let add = |label: &str| {
        let stage = make("project.add_stage@1", &[("run", s(&run)), ("label", s(label))], "stage");
        p.done(true, "project.set_active_stage@1", &[("stage", s(&stage))]);
        stage
    };
    let of_plan = |rule: &str| vec![("plan_default", CValue::Bool(true)), ("rule", s(rule))];
    let first = add("A");
    p.done(true, "decide.bind_rule@1", &of_plan(GUARD));
    p.import();
    assert_eq!(text(&p.decide("C01"), "rule"), GUARD);
    add("B");
    p.done(true, "project.remove_stage@1", &[("stage", s(&first))]);
    let (_, why) = refused(p.call(true, "decide.bind_rule@1", &of_plan(SIMPLE)));
    assert!(why.contains("results_exist_use_change_rule") && why.contains("removed"), "{why}");
    let reason = [of_plan(SIMPLE), vec![("reason", s("too strict"))]].concat();
    p.done(true, "decide.change_rule@1", &reason);
    p.import();
    let d = p.decide("C01");
    let CValue::Obj(o) = &d else { panic!() };
    let count = |key: &str| if let CValue::Arr(a) = &o[key] { a.len() } else { panic!() };
    assert_eq!((text(&d, "rule"), count("rule_changes"), count("characteristic_changes")), (SIMPLE.into(), 1, 1));
    assert_eq!(text(&d, "rule_author_kind"), "human");
    assert!(!text(&d, "rule_by").is_empty());
}
