//! AGENT.PROPOSE.SHOW. The fixtures use the independent IMPACT journal builder
//! and store the attach command's actual committed args and result in the CAS.
//! Reproduce with fixtures/agent/propose/show-complete/make_fixtures.py --check.
#![allow(clippy::unwrap_used, clippy::panic)]

#[path = "propose_show/project.rs"]
mod project;

use fid_agent::show::{invoke_show_brief_cli, invoke_show_brief_mcp, show_brief};
use fid_agent::{command_defs, compute_impact};
use fid_bus::error::{BusError, Detail, ValidationReason};
use fid_bus::unit::Normalised;
use fid_bus::validate::{Compiled, Hooks, RefLookup};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_journal::diff::DiffOptions;
use fid_journal::PrincipalKind;
use fid_mcp::taint::Untrusted;
use fid_types::{Digest, SideEffect};
use project::{arr, fixture, obj, Project, BRANCH, C1, C3};

const PARAMS: &[u8] = br#"{"branch":"agent/s1"}"#;

struct NoHooks;

impl Hooks for NoHooks {
    fn literal(&self, _: &str, _: &CValue) -> Result<Normalised, BusError> {
        Err(BusError::Validation(ValidationReason::UnitMismatch, Detail::new("no quantities")))
    }

    fn entity(&self, _: &str) -> RefLookup {
        RefLookup::Missing
    }
}

#[test]
fn registry_validates_every_verdict_and_wrapped_fields() {
    let def = fid_agent::show_brief_command_def().unwrap();
    let params = Compiled::compile(&def.params_schema).unwrap();
    params.evaluate(&parse(PARAMS).unwrap(), &NoHooks).unwrap();
    let schema = Compiled::compile(&def.result_schema).unwrap();
    for name in ["complete/project", "stale/project", "missing/project", "missing/fields-missing", "mismatch/project"] {
        let result = parse(&cli(&fixture(name))).unwrap();
        schema.evaluate(&result, &NoHooks).unwrap();
        let rendered = fid_mcp::taint::taint_value(&result, &def.result_schema);
        assert_eq!(obj(&rendered)["verdict"], obj(&result)["verdict"]);
        assert_eq!(obj(&rendered)["brief"], obj(&result)["brief"]);
    }
}

fn s(value: &str) -> CValue {
    CValue::Str(value.to_string())
}

fn cli(p: &Project) -> Vec<u8> {
    invoke_show_brief_cli(&p.view(), PrincipalKind::Human, &["--branch", BRANCH, "--json"]).unwrap()
}

/// Compare each surface to the direct call and compare the entire impact against the
/// actual current project, independently of which attach or verdict the reader picked.
fn check(p: &Project, verdict: &str) -> CValue {
    let opts = DiffOptions::default();
    let bytes = cli(p);
    let result = parse(&bytes).unwrap();
    assert_eq!(to_canonical_bytes(&result).unwrap(), bytes);
    assert_eq!(invoke_show_brief_mcp(&p.view(), PARAMS).unwrap(), bytes);
    assert_eq!(show_brief(&p.view(), BRANCH, &opts).unwrap().to_value(), result);
    let fields = obj(&result);
    assert_eq!(fields["verdict"], s(verdict));
    let impact = compute_impact(&p.view(), BRANCH, &opts).unwrap();
    assert_eq!(fields["impact"], impact.to_value());
    let changed = arr(&obj(&fields["impact"])["characteristics"]);
    assert_eq!(changed.len(), 1);
    assert_eq!(obj(&changed[0])["characteristic"], s(C1));
    result
}

#[test]
fn ac1_complete_despite_an_interleaved_main_edit() {
    let p = fixture("complete/project");
    let result = check(&p, "complete");
    let fields = obj(&result);
    assert!(arr(&fields["mismatches"]).is_empty());
    assert_eq!(arr(&obj(&fields["brief"])["claimed_characteristics"]), [s(C1)]);
    // Sequence 4 on main is the stream predecessor. The actual binding is sequence 3.
    let header = parse(&p.rows[4].header).unwrap();
    assert_eq!(obj(&header)["logical_parent"], s(&p.rows[2].hash));
    assert_eq!(p.rows[3].branch, "main");
    assert_eq!(obj(&fields["impact"])["source_head"], s(&p.rows[4].hash));
}

#[test]
fn ac2_a_w1_note_stales_the_brief_even_without_a_characteristic_change() {
    let p = fixture("stale/project");
    let result = check(&p, "stale");
    let fields = obj(&result);
    assert!(arr(&fields["mismatches"]).is_empty());
    assert_eq!(obj(&fields["impact"])["source_head"], s(&p.rows[5].hash));
    assert_eq!(obj(&fields["impact"])["entry_count"], CValue::Num(3.0));
    assert_eq!(Untrusted::from_value(&obj(&fields["brief"])["goal"]), Some("Recheck the flatness of face A."));
}

#[test]
fn ac3_missing_brief_still_shows_the_current_impact() {
    let result = check(&fixture("missing/project"), "brief_missing");
    assert_eq!(obj(&result)["brief"], CValue::Null);
}

#[test]
fn ac4_disagreement_does_not_change_completeness() {
    let result = check(&fixture("mismatch/project"), "complete");
    let mismatch = |id: &str, kind: &str| CValue::Obj([("id".into(), s(id)), ("kind".into(), s(kind))].into());
    assert_eq!(
        arr(&obj(&result)["mismatches"]),
        [mismatch(C3, "claimed_not_changed"), mismatch(C1, "changed_not_claimed")]
    );
}

#[test]
fn ac5_mcp_marks_each_free_text_item_once_and_preserves_plain_enums_and_ids() {
    let p = fixture("complete/project");
    let bytes = invoke_show_brief_mcp(&p.view(), PARAMS).unwrap();
    let result = parse(&bytes).unwrap();
    let fields = obj(&result);
    let brief = obj(&fields["brief"]);
    assert_eq!(Untrusted::from_value(&brief["goal"]), Some("Recheck the flatness of face A."));
    assert_eq!(Untrusted::from_value(&brief["client"]), Some("synthetic-client"));
    assert_eq!(Untrusted::from_value(&brief["model"]), Some("synthetic-model"));
    for (key, expected) in [
        ("rationale", vec!["Use the updated scan.", "Compare the decision with the baseline."]),
        ("assumptions", vec!["The fixture stayed in place."]),
        ("confidence_reasons", vec!["Only one scan is available."]),
    ] {
        let actual: Vec<_> = arr(&brief[key]).iter().map(|v| Untrusted::from_value(v).unwrap()).collect();
        assert_eq!(actual, expected, "{key}");
    }
    assert_eq!(brief["confidence"], s("medium"));
    assert_eq!(arr(&brief["claimed_characteristics"]), [s(C1)]);
    assert_eq!(Untrusted::from_value(&arr(&brief["skills_used"])[0]), Some("skill.inspect.flatness@1"));
    assert_eq!(fields["verdict"], s("complete"));
    assert_eq!(obj(&fields["impact"])["branch"], s(BRANCH));
}

#[test]
fn ac6_r0_d0_reads_are_repeatable_and_leave_the_record_journal_unchanged() {
    let defs = command_defs().unwrap();
    let def = defs.iter().find(|d| format!("{}@{}", d.id, d.major) == "agent.show_brief@1").unwrap();
    assert_eq!(def.side_effect, SideEffect::R0);
    assert_eq!(def.determinism.as_str(), "D0");
    let p = fixture("complete/project");
    let before = (p.rows.clone(), p.branches.clone(), p.objects.clone());
    let first = cli(&p);
    assert_eq!(first, cli(&p));
    assert_eq!(first, invoke_show_brief_mcp(&p.view(), PARAMS).unwrap());
    assert_eq!((p.rows, p.branches, p.objects), before);
}

#[test]
fn latest_attached_brief_is_revalidated_without_falling_back_to_an_older_valid_one() {
    let mut project = fixture("missing/fields-missing");
    let result = check(&project, "fields_missing");
    let fields = obj(&result);
    assert_eq!(fields["brief"], CValue::Null);
    assert!(arr(&fields["mismatches"]).is_empty());
    assert_eq!(arr(&fields["fields_missing"]), [s("goal"), s("rationale")]);
    project.rows.pop().unwrap();
    check(&project, "complete");
}

#[test]
fn unknown_branch_is_a_refusal_on_all_surfaces() {
    let p = fixture("complete/project");
    let main = show_brief(&p.view(), "main", &DiffOptions::default()).unwrap_err();
    assert_eq!(main.code(), "unknown_branch");
    let args = ["--branch", "agent/unknown", "--json"];
    let params = br#"{"branch":"agent/unknown"}"#;
    for error in [
        show_brief(&p.view(), "agent/unknown", &DiffOptions::default()).unwrap_err(),
        invoke_show_brief_cli(&p.view(), PrincipalKind::Human, &args).unwrap_err(),
        invoke_show_brief_mcp(&p.view(), params).unwrap_err(),
    ] {
        assert_eq!(error.code(), "unknown_branch");
    }
}

#[test]
fn a_genuine_payload_from_another_attach_does_not_open_this_headers_commitment() {
    let mut target = fixture("complete/project");
    let mut other = fixture("mismatch/project");
    let digest = Digest::parse(&other.rows[4].refs[0].1).unwrap();
    let payload = other.objects.remove(&digest).unwrap();
    assert_eq!(target.objects.put(payload), digest);
    target.rows[4].refs = other.rows[4].refs.clone();
    assert!(show_brief(&target.view(), BRANCH, &DiffOptions::default()).is_err());
}
