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
const CSV: &str = "characteristic_id;actual;unit;lsl;usl;status\n\
                   C01;10,004;mm;9,99;10,01;OK\n\
                   C02;10,008;mm;9,99;10,01;OK\n";
const MAP: &str = r#"{"schema":"colmap@1","id":"example.results","version":"1.0.0","layout":"long",
"dialect":{"delimiter":"semicolon","decimal_mark":",","header":true,"quote":"rfc4180","encoding":"utf-8","line_ending":"lf"},
"columns":[{"field":"characteristic_id","header":"characteristic_id","required":true},
{"field":"actual","header":"actual","required":true},{"field":"unit","header":"unit","required":true},
{"field":"lower_limit","header":"lsl","required":false},{"field":"upper_limit","header":"usl","required":false},
{"field":"status","header":"status","required":false}]}"#;

fn s(t: &str) -> CValue {
    CValue::Str(t.into())
}

struct Project(PathBuf);

impl Project {
    fn new(name: &str) -> Project {
        let base = temp_dir(name);
        new_project(&base);
        std::fs::create_dir(base.join("in")).unwrap();
        std::fs::write(base.join("in/results.csv"), CSV).unwrap();
        std::fs::write(base.join("in/map.json"), MAP).unwrap();
        let p = Project(base);
        p.import();
        p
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
        assert!(!flag(&r, "proposal"));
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
    assert!(matches!(&o["flags"], CValue::Arr(f) if f.contains(&s("claimed_uncertainty"))));
    let e = p.done(false, "decide.explain_decision@1", &[("result", s("C02"))]);
    assert_eq!(text_at(&e, &["decision", "outcome"]).unwrap(), "NONCONFORMS");

    // Another rule to try, and the way back.
    let what_if = [("result", s("C02")), ("rule", s("dr:simple-acceptance@1"))];
    assert_eq!(text(&p.done(false, "decide.evaluate_rule@1", &what_if), "outcome"), "CONFORMS");
    p.done(true, "journal.undo@1", &[]);
    assert_eq!(text(&p.decide("C01"), "reason"), "label_only");
}

#[test]
fn what_a_script_chooses_waits_for_a_person() {
    let p = Project::new("decide-script");
    assert!(flag(&p.done(false, "unc.declare_uncertainty@1", &declare("C01", "4", "um")), "proposal"));
    let r = p.done(false, "decide.change_rule@1", &change(&["C01"], Some("nightly")));
    assert!(flag(&r, "proposal"));
    let CValue::Obj(o) = &r else { panic!() };
    let CValue::Arr(bindings) = &o["bindings"] else { panic!() };
    let binding = text(&bindings[0], "binding");
    let d = p.decide("C01");
    assert_eq!(text(&d, "outcome"), "CONFORMS");
    assert!(!flag(&d, "releasable"));
    let adopt = [("binding", s(&binding))];
    assert_eq!(refused(p.script("decide.adopt_rule@1", &adopt)).0, ErrorCode::PolicyRefused);
    p.done(true, "decide.adopt_rule@1", &adopt);
    // The uncertainty is still that of the script.
    assert!(!flag(&p.decide("C01"), "releasable"));
    let again = p.done(true, "unc.declare_uncertainty@1", &declare("C01", "4", "um"));
    assert!(!text(&again, "supersedes").is_empty());
    assert!(flag(&p.decide("C01"), "releasable"));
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

/// `UNC.DEC.BIND` AC-6: an agent learns of binding and changing a rule, not of what people do.
#[test]
fn an_agent_is_not_told_of_the_commands_for_people() {
    let transport = host(plain_host(), PortKind::Mcp, Roots::default()).into_transport();
    let listed = send(&mut tracker(transport), "registry.list_commands@1", obj(&[("domain", s("decide"))]));
    let CValue::Obj(o) = listed.result.unwrap() else { panic!() };
    let CValue::Arr(rows) = &o["commands"] else { panic!("{o:?}") };
    let names: Vec<String> = rows.iter().map(|r| text(r, "id")).collect();
    let has = |n: &str| names.iter().any(|id| id.contains(n));
    assert!(has("decide.bind_rule") && has("decide.change_rule"), "{names:?}");
    assert!(!has("decide.adopt_rule") && !has("decide.set_default_rule"), "{names:?}");
}
