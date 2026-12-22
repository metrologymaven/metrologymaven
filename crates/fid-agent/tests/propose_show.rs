//! Acceptance criteria of spec node AGENT.PROPOSE.SHOW against the results of
//! `fixtures/agent/propose/make_show_fixtures.py`, which is written without this crate. AC-6 (nothing is written)
//! needs the bus: `crates/fid-compose/tests/proposals.rs`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_agent::{show_brief, show_brief_command_def, Attached, ImpactError, ImpactProject, MemoryObjects, SHOW_BRIEF};
use fid_canon::{parse, to_canonical_bytes, CValue};
use fid_journal::branch::{BranchEvent, BranchName, Branches, EntryOrigin, EventSource, MAIN};
use fid_journal::diff::DiffOptions;
use fid_journal::verify::StoredEntry;
use fid_journal::PrincipalKind;
use fid_mcp::taint::taint_value;
use fid_types::{Digest, SideEffect};
use std::collections::BTreeMap;
use std::path::Path;

const BRANCH: &str = "agent/s1";

fn get<'a>(v: &'a CValue, k: &str) -> &'a CValue {
    match v {
        CValue::Obj(o) => &o[k],
        other => panic!("{other:?}"),
    }
}

fn text(v: &CValue, k: &str) -> String {
    match get(v, k) {
        CValue::Str(s) => s.clone(),
        other => panic!("{k}: {other:?}"),
    }
}

fn list<'a>(v: &'a CValue, k: &str) -> &'a [CValue] {
    match get(v, k) {
        CValue::Arr(a) => a,
        other => panic!("{k}: {other:?}"),
    }
}

fn seq(v: &CValue) -> i64 {
    match get(v, "seq") {
        CValue::Num(n) => *n as i64,
        other => panic!("{other:?}"),
    }
}

fn file(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/agent/propose").join(name)).unwrap()
}

/// What `agent.show_brief@1` gives for `branch` of a fixture project, after `change` to its attach entries.
fn shown(name: &str, branch: &str, change: impl FnOnce(&mut Vec<Attached>)) -> Result<CValue, ImpactError> {
    let f = parse(&file(&format!("{name}/project.json"))).unwrap();
    let digest = |v: &CValue, k: &str| Digest::parse(&text(v, k)).unwrap();
    let rows: Vec<StoredEntry> = list(&f, "entries")
        .iter()
        .map(|e| {
            let header = text(e, "header").into_bytes();
            StoredEntry {
                seq: seq(e),
                hash: text(e, "hash"),
                stream: text(e, "stream"),
                branch: text(e, "branch"),
                kind: text(e, "kind"),
                prev_hash: Some(text(e, "prev_hash")),
                header_len: header.len() as u64,
                header,
                refs: Vec::new(),
            }
        })
        .collect();
    let mut branches = Branches::genesis(Digest::parse(&rows[0].hash).unwrap());
    for b in list(&f, "branches").iter().filter(|b| text(b, "name") != MAIN) {
        let name = BranchName::parse(&text(b, "name")).unwrap();
        let origin = EntryOrigin {
            kind: PrincipalKind::Agent,
            command: "gdt.eval_flatness".into(),
            major: 1,
            class: SideEffect::W2,
            branch: name.as_str().into(),
            source: EventSource::BusRoute,
            human_assertion: None,
        };
        branches.apply(&origin, &BranchEvent::Created { name, from: digest(b, "created_from") }).unwrap();
    }
    let mut objects = MemoryObjects::new();
    let (CValue::Obj(all), CValue::Obj(classes)) = (get(&f, "objects"), get(&f, "commands")) else { panic!() };
    for (d, bytes) in all {
        let CValue::Str(bytes) = bytes else { panic!() };
        objects.insert(Digest::parse(d).unwrap(), bytes.clone().into_bytes());
    }
    let commands: BTreeMap<String, SideEffect> =
        classes.keys().map(|k| (k.clone(), SideEffect::parse(&text(get(&f, "commands"), k)).unwrap())).collect();
    let mut attached: Vec<Attached> = list(&f, "attached")
        .iter()
        .map(|a| Attached {
            seq: seq(a),
            bound_head: Some(digest(a, "bound_head")),
            brief: Some(get(a, "brief").clone()),
        })
        .collect();
    change(&mut attached);
    let project =
        ImpactProject { stream: "record", rows: &rows, branches: &branches, objects: &objects, commands: &commands };
    show_brief(&project, branch, &attached, &DiffOptions::default()).map(|s| s.to_value())
}

fn golden(name: &str) -> CValue {
    let made = shown(name, BRANCH, |_| ()).unwrap();
    let want = String::from_utf8(file(&format!("{name}/show.json"))).unwrap();
    assert_eq!(String::from_utf8(to_canonical_bytes(&made).unwrap()).unwrap(), want.trim_end(), "{name}");
    made
}

#[test]
fn ac1_a_brief_at_the_head_that_claims_the_changes_is_complete() {
    let v = golden("show-complete");
    assert_eq!((text(&v, "verdict").as_str(), list(&v, "mismatches").len()), ("complete", 0));
}

#[test]
fn ac2_a_command_after_the_brief_makes_it_stale() {
    assert_eq!(text(&golden("show-stale"), "verdict"), "stale");
    // A new brief is current, and the command before it is what it describes.
    assert_eq!(text(&golden("show-replaced"), "verdict"), "complete");
}

#[test]
fn ac3_without_a_brief_it_is_missing() {
    let v = golden("show-missing");
    assert_eq!((text(&v, "verdict").as_str(), get(&v, "brief")), ("brief_missing", &CValue::Null));
}

#[test]
fn ac4_claims_and_impact_that_differ_are_listed_both_ways() {
    let v = golden("show-mismatch");
    let kinds: Vec<String> = list(&v, "mismatches").iter().map(|m| text(m, "kind")).collect();
    assert_eq!(kinds, ["claimed_not_changed", "changed_not_claimed"]);
    assert_eq!(text(&v, "verdict"), "complete");
}

#[test]
fn ac5_only_the_texts_of_the_agent_are_untrusted() {
    let v = golden("show-complete");
    let marked = taint_value(&v, &show_brief_command_def().unwrap().result_schema);
    let wrapped = |v: &CValue| matches!(v, CValue::Obj(o) if o.get("untrusted") == Some(&CValue::Bool(true)));
    let brief = get(&marked, "brief");
    for key in ["goal", "client", "model"] {
        assert!(wrapped(get(brief, key)), "{key}");
    }
    for key in ["rationale", "assumptions", "confidence_reasons"] {
        assert!(!list(brief, key).is_empty() && list(brief, key).iter().all(wrapped), "{key}");
    }
    assert_eq!(text(&marked, "verdict"), "complete");
    // Of the impact, only names that somebody gave are marked, such as that of a characteristic.
    let (was, is) = (get(&v, "impact"), get(&marked, "impact"));
    for key in ["added", "classes", "entry_count", "interpretation", "moves", "source_head", "target_head"] {
        assert_eq!(get(is, key), get(was, key), "{key}");
    }
    let row = &list(is, "characteristics")[0];
    assert!(wrapped(get(row, "characteristic")));
    assert_eq!((text(row, "change").as_str(), text(row, "new_outcome").as_str()), ("changed", "NONCONFORMS"));
}

#[test]
fn a_stored_brief_that_does_not_pass_the_schema_names_its_fields() {
    let v = golden("show-fields");
    assert_eq!((text(&v, "verdict").as_str(), get(&v, "brief")), ("fields_missing", &CValue::Null));
    // The content of the entry was removed from the journal.
    let v = shown("show-complete", BRANCH, |a| a[0].brief = None).unwrap();
    assert_eq!(
        (text(&v, "verdict").as_str(), list(&v, "fields")),
        ("fields_missing", &[CValue::Str("brief".into())][..])
    );
}

#[test]
fn a_brief_bound_to_nothing_is_an_error_and_no_verdict() {
    let odd = Digest::parse(&format!("sha256:{}", "0".repeat(64))).unwrap();
    let e = shown("show-complete", BRANCH, |a| a[0].bound_head = Some(odd)).unwrap_err();
    assert_eq!(e.bus_code(), ("internal", "invariant_violated"));
    assert_eq!(shown("show-complete", "agent/none", |_| ()).unwrap_err().code(), "unknown_branch");
    assert_eq!(shown("show-complete", MAIN, |_| ()).unwrap_err().code(), "no_target");
    assert_eq!(SHOW_BRIEF, "agent.show_brief@1");
}
