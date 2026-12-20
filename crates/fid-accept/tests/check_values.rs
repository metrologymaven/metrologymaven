//! FLOW.RUNNER.CHKVAL. The fixture bus does not expose a state snapshot.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_accept::{checks::value::*, package::CheckSpec};
use fid_canon::CValue as V;
use fid_types::CommandId;
use std::collections::BTreeMap;
struct Fixture(Truth);
impl ScriptReads for Fixture {
    fn read_r0(&self, r: &BoundRead) -> Result<V, &'static str> {
        if r.command.to_string() != "gdt.get_result@1" {
            return Err(MISSING);
        }
        let V::Str(id) = &r.params else { return Err(PARAM) };
        self.0.get(id).cloned().ok_or(MISSING)
    }
}
fn doc(s: &str) -> V {
    fid_canon::parse(s.as_bytes()).unwrap()
}
fn object(s: &str) -> Truth {
    let V::Obj(o) = doc(s) else { panic!() };
    o
}
fn s(x: &str) -> V {
    V::Str(x.into())
}
fn request(k: &str) -> BoundRead {
    BoundRead { command: CommandId::parse("gdt.get_result@1").unwrap(), params: s(k) }
}
fn spec(kind: &str, params: &str) -> CheckSpec {
    CheckSpec { id: "dimensional".into(), kind: kind.into(), params: object(params) }
}
#[test]
fn si_units_limit_no_uncertainty_and_missing_command() {
    let mut data = Fixture(object(include_str!("../../../fixtures/flow/chk/three-chars/results.json")));
    let mut truth = object(include_str!("../../../fixtures/flow/chk/three-chars/truth.json"));
    let mut reads: BTreeMap<_, _> = truth.keys().map(|k| (k.clone(), request(k))).collect();
    let check = spec("value_within_u", r#"{"truth":"truth.json"}"#);
    let result = check.evaluate(&data, &reads, &truth);
    assert_eq!(result.status, Status::Pass);
    assert_eq!(result.used.len(), 3);
    assert_eq!(result.used[0].command.to_string(), "gdt.get_result@1");
    truth.insert("C1".into(), V::Num(0.001002));
    let fail = check.evaluate(&data, &reads, &truth);
    assert_eq!(fail.status, Status::Fail);
    assert_eq!(fail.items[0].item, "C1");
    data.0.insert("C1".into(), doc(r#"{"uec":"UEC-0","value_si":0.001002}"#));
    assert_eq!(check.evaluate(&data, &reads, &truth).items[0].detail, "no_uncertainty");
    reads.get_mut("C1").unwrap().command = CommandId::parse("gdt.unknown@1").unwrap();
    assert_eq!(check.evaluate(&data, &reads, &truth).status, Status::Error);
    assert_eq!(check.evaluate(&data, &BTreeMap::new(), &truth).status, Status::Error);
}
#[test]
fn value_checks_compare_real_fields_and_require_live_evidence() {
    let reads = BTreeMap::from([("A".into(), request("A"))]);
    let rows = [
        ("all_characteristics_resolved", r#"{"characteristics":[{"resolved":true}]}"#, "null", "{}"),
        ("decision_equals", r#"{"decision":"accept"}"#, r#""accept""#, r#"{"truth":"a"}"#),
        ("result_count", r#"{"results":[1,2]}"#, "null", r#"{"count":2}"#),
        ("operator_decision_equals", r#"{"operator_decision":"reject"}"#, r#""reject""#, r#"{"truth":"a"}"#),
        ("ors_case", r#"{"case":"s1"}"#, "null", r#"{"cases":["s1"]}"#),
        (
            "thickness_extrema",
            r#"{"min_si":0.03,"max_si":2}"#,
            r#"{"min_si":{"value":"30","unit":"mm"},"max_si":2}"#,
            r#"{"truth":"a"}"#,
        ),
        ("lexical_identical", r#"{"source_text":"12.050"}"#, r#""12.050""#, r#"{"artefact":"a","expected":"b"}"#),
        ("sheet_cells_equal", r#"{"formatted_cells":{"A1":"12.050"}}"#, r#"{"A1":"12.050"}"#, r#"{"artefact":"a"}"#),
        ("index_equals", r#"{"formatted_index":["12.050"]}"#, r#"["12.050"]"#, r#"{"expected":"a"}"#),
        ("basis_present", r#"{"basis":"ISO"}"#, "null", "{}"),
        ("lint_findings_equal", r#"{"findings":[]}"#, "[]", r#"{"expected":"a"}"#),
        ("no_manual_entry", r#"{"manual_entry":false}"#, "null", "{}"),
        ("requirements_equal", r#"{"requirements":["r1"]}"#, r#"["r1"]"#, r#"{"expected":"a"}"#),
        ("verify_verdict", r#"{"verdict":"intact"}"#, "null", r#"{"expected":"intact"}"#),
        ("records_equal", r#"{"records":[123]}"#, "[123]", r#"{"against":"v1"}"#),
        (
            "file_digest",
            r#"{"sha256":"sha256:0000000000000000000000000000000000000000000000000000000000000000"}"#,
            r#""sha256:0000000000000000000000000000000000000000000000000000000000000000""#,
            r#"{"artefact":"a"}"#,
        ),
    ];
    assert_eq!(rows.len() + 1, KINDS.len());
    for (kind, observed, want, params) in rows {
        let bus = Fixture(BTreeMap::from([("A".into(), doc(observed))]));
        let check = spec(kind, params);
        let truth = BTreeMap::from([("A".into(), doc(want))]);
        let result = check.evaluate(&bus, &reads, &truth);
        assert_eq!(result.status, Status::Pass, "{kind}: {result:?}");
        if want != "null" {
            assert_eq!(check.evaluate(&bus, &reads, &Truth::new()).status, Status::Error, "{kind}")
        }
        if want.contains("12.050") {
            let changed = BTreeMap::from([("A".into(), doc(&want.replace("12.050", "12.05")))]);
            assert_eq!(check.evaluate(&bus, &reads, &changed).status, Status::Fail)
        }
    }
}
