//! TRUST.REPLAY.SELECT AC-1 .. AC-5 and REQ-001 .. REQ-005 over `fixtures/replay/select/` and
//! the TRUST.PKG.FIXTURE golden packages `fixtures/pkg/golden/points.zip` and `results.zip`.
//!
//! Every expected plan and expected error comes from the independent reference
//! `fixtures/replay/select/make_cases.py` (its own statement of the rules plus hand labels),
//! never from this crate; that script also runs its rules on the two golden packages and fails
//! unless they give exactly `points.plan.json` and `results.plan.json`. The packages are opened with the real package reader
//! (`fid_pkg::reader::PackageReader`), adapted to `select::PackageView`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Cursor;

use fid_canon::CValue;
use fid_pkg::reader::PackageReader;
use fid_types::Digest;
use fid_vreplay::compare::ResultInput;
use fid_vreplay::select::{
    plan, plan_with, ArtifactSource, InputSource, Limits, MemberInfo, PackageError, PackageView, Reason, Selected,
    Selection, NO_KERNEL_MANIFEST,
};

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/replay/select");
const GOLDEN: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/pkg/golden");

struct Reader(PackageReader<Cursor<Vec<u8>>>);

impl PackageView for Reader {
    fn evidence_tier(&self) -> String {
        self.0.manifest().evidence_tier.as_str().to_string()
    }
    fn kernel_manifest_digest(&self) -> Digest {
        self.0.manifest().kernel_manifest_digest
    }
    fn members(&self) -> Vec<MemberInfo> {
        self.0
            .manifest()
            .members
            .iter()
            .map(|m| MemberInfo { path: m.path.as_str().to_string(), sha256: m.sha256 })
            .collect()
    }
    fn read_member(&mut self, path: &str, max_bytes: u64) -> Result<Option<Vec<u8>>, PackageError> {
        self.0
            .read_member(path, max_bytes)
            .map_err(|e| PackageError { code: e.code().to_string(), detail: e.to_string() })
    }
}

struct Available(bool);

impl ArtifactSource for Available {
    fn is_available(&self, _: &Digest) -> bool {
        self.0
    }
}

fn open(rel: &str) -> Reader {
    open_at(&format!("{FIX}/{rel}"))
}

fn open_at(path: &str) -> Reader {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    Reader(PackageReader::open(Cursor::new(bytes)).unwrap_or_else(|e| panic!("{path}: {e}")))
}

fn expected(rel: &str) -> Vec<u8> {
    let path = format!("{FIX}/{rel}");
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn select(case: &str) -> Selection {
    plan(&mut open(&format!("{case}.zip")), &Available(true)).unwrap_or_else(|e| panic!("{case}: {e}"))
}

/// A TRUST.PKG.FIXTURE golden package, as AC-1 and AC-2 name it.
fn select_golden(name: &str) -> Selection {
    let path = format!("{GOLDEN}/{name}.zip");
    plan(&mut open_at(&path), &Available(true)).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// The selection must equal the reference's expected plan, byte for byte.
fn check(case: &str, variant: Option<&str>, sel: &Selection) {
    let name = match variant {
        Some(v) => format!("{case}.{v}.plan.json"),
        None => format!("{case}.plan.json"),
    };
    let want = expected(&name);
    let got = sel.canonical_json();
    assert_eq!(String::from_utf8_lossy(&got), String::from_utf8_lossy(&want), "{name}");
}

fn reason_of(sel: &Selection, id: &str) -> Option<Reason> {
    sel.results.iter().find(|r| r.record_id() == id).and_then(|r| match r {
        Selected::NotReplayable(n) => Some(n.reason),
        Selected::Replayable { .. } => None,
    })
}

fn entry_indices(sel: &Selection, id: &str) -> Vec<usize> {
    let (_, calls) = sel.plan.results.iter().find(|(r, _)| r == id).unwrap_or_else(|| panic!("{id} not planned"));
    calls.iter().map(|&k| sel.plan.calls[k].entry_index).collect()
}

fn assert_points_plan(sel: &Selection) {
    assert_eq!(sel.plan.results.len(), 3);
    assert_eq!(sel.not_replayable().count(), 0);
    assert_eq!(sel.plan.calls.len(), 3);
    for (k, c) in sel.plan.calls.iter().enumerate() {
        assert_eq!(c.algorithm_id, "fit.circle.ls@1.0.0");
        assert_eq!(c.seed, Some(0));
        assert_eq!(c.inputs.len(), 1);
        assert_eq!(c.params_bytes(), br#"{"method":"ls"}"#.to_vec());
        assert_eq!(sel.plan.results[k].1, vec![k]);
    }
}

#[test]
fn ac1_golden_points_all_replayable_with_the_expected_plan() {
    let sel = select_golden("points");
    check("points", None, &sel);
    assert_points_plan(&sel);
    let ids: Vec<&str> = sel.results.iter().map(Selected::record_id).collect();
    assert_eq!(ids, ["hole-1", "hole-2", "hole-3"]);
}

#[test]
fn ac1_stand_in_points_package_gives_the_same_plan() {
    let sel = select("points");
    check("points", None, &sel);
    assert_points_plan(&sel);
}

fn assert_results_only(sel: &Selection) {
    assert!(sel.plan.calls.is_empty());
    assert_eq!(sel.results.len(), 3);
    for r in &sel.results {
        assert_eq!(reason_of(sel, r.record_id()), Some(Reason::BasisResultsOnly));
    }
}

#[test]
fn ac2_golden_results_package() {
    // r-1 and r-2 are RESULTS_ONLY imports; r-3 claims POINTS in a results-tier package.
    let sel = select_golden("results");
    check("results", None, &sel);
    assert_results_only(&sel);
    let ids: Vec<&str> = sel.results.iter().map(Selected::record_id).collect();
    assert_eq!(ids, ["r-1", "r-2", "r-3"]);
}

#[test]
fn ac2_stand_in_results_package() {
    let sel = select("results");
    check("results", None, &sel);
    assert_results_only(&sel);
}

#[test]
fn ac3_missing_point_set() {
    let sel = select("missing-points");
    check("missing-points", None, &sel);
    assert_eq!(reason_of(&sel, "hole-2"), Some(Reason::PointsMissing));
    assert_eq!(reason_of(&sel, "hole-1"), None);
    assert_eq!(reason_of(&sel, "hole-3"), None);
    assert_eq!(sel.plan.calls.len(), 2);
}

#[test]
fn ac4_constructed_feature_plans_both_fits_once_before_the_distance() {
    let sel = select("constructed");
    check("constructed", None, &sel);
    let algs: Vec<&str> = sel.plan.calls.iter().map(|c| c.algorithm_id.as_str()).collect();
    assert_eq!(algs, ["fit.circle.ls@1.0.0", "fit.circle.ls@1.0.0", "construct.distance.pair@1.0.0"]);
    assert_eq!(entry_indices(&sel, "distance-ab"), [3, 5, 6]);
    assert_eq!(entry_indices(&sel, "circle-a"), [3]);
    assert_eq!(entry_indices(&sel, "circle-b"), [5]);
    // REQ-004: journal order, each call once.
    let idx: Vec<usize> = sel.plan.calls.iter().map(|c| c.entry_index).collect();
    assert!(idx.windows(2).all(|w| w[0] < w[1]));
}

#[test]
fn ac5_unknown_algorithm() {
    let sel = select("unknown-algo");
    check("unknown-algo", None, &sel);
    assert_eq!(reason_of(&sel, "hole-1"), Some(Reason::AlgorithmUnknown));
    assert_eq!(reason_of(&sel, "hole-2"), None);
}

#[test]
fn req001_every_reason_and_detail() {
    let sel = select("reasons");
    check("reasons", None, &sel);
    let seen: std::collections::BTreeSet<Reason> = sel.not_replayable().map(|n| n.reason).collect();
    for r in Reason::ALL {
        if r != Reason::PlanTooLarge {
            assert!(seen.contains(&r), "{r} not exercised");
        }
    }
    // REQ-003: a non-kernel step whose output is packaged is substituted.
    assert_eq!(reason_of(&sel, "substituted-non-kernel"), None);
    // Kernel outputs are recomputed even when packaged.
    assert_eq!(entry_indices(&sel, "kernel-output-recomputed"), [2, 16, 17]);
}

/// Records every digest it is asked about.
struct Spy(std::cell::RefCell<Vec<Digest>>);

impl ArtifactSource for Spy {
    fn is_available(&self, d: &Digest) -> bool {
        self.0.borrow_mut().push(*d);
        true
    }
}

#[test]
fn no_kernel_manifest_is_the_sha256_of_nothing() {
    assert_eq!(NO_KERNEL_MANIFEST.as_str(), fid_canon::digest_bytes(b"").to_string());
}

/// CORE.JRN.ENTRY reserved digest: a package naming it is refused before any artifact lookup.
#[test]
fn a_package_attesting_no_kernel_is_refused_before_any_lookup() {
    let mut pkg = open("malformed/kernel-unattested.zip");
    assert_eq!(pkg.kernel_manifest_digest(), NO_KERNEL_MANIFEST);
    let spy = Spy(Default::default());
    let err = plan(&mut pkg, &spy).unwrap_err();
    assert_eq!(err.code(), "pkg.malformed");
    assert_eq!(err.reason(), Some("kernel_unattested"));
    assert!(spy.0.borrow().is_empty(), "asked {:?}", spy.0.borrow());
}

/// A kernel call recorded under the reserved digest is `kernel_manifest_mismatch`, and the
/// reserved digest is never looked up.
#[test]
fn an_entry_attesting_no_kernel_is_a_kernel_manifest_mismatch() {
    let mut pkg = open("no-kernel.zip");
    let spy = Spy(Default::default());
    let sel = plan(&mut pkg, &spy).unwrap();
    check("no-kernel", None, &sel);
    assert_eq!(reason_of(&sel, "attested"), None);
    assert_eq!(reason_of(&sel, "unattested"), Some(Reason::KernelUnavailable));
    let n = sel.not_replayable().find(|n| n.record_id == "unattested").unwrap();
    assert!(n.detail.starts_with("kernel_manifest_mismatch:"), "{}", n.detail);
    assert!(!spy.0.borrow().contains(&NO_KERNEL_MANIFEST));
    assert!(spy.0.borrow().iter().all(|d| *d == pkg.kernel_manifest_digest()));
}

#[test]
fn kernel_artifact_unavailable() {
    let sel = plan(&mut open("points.zip"), &Available(false)).unwrap();
    check("points", Some("unavailable"), &sel);
    assert!(sel.plan.calls.is_empty());
}

#[test]
fn req005_plan_too_large_and_work_budget() {
    let small = |max_plan_calls| Limits { max_plan_calls, ..Limits::default() };
    let sel = plan_with(&mut open("constructed.zip"), &Available(true), small(2)).unwrap();
    check("constructed", Some("limit2"), &sel);
    assert_eq!(reason_of(&sel, "distance-ab"), Some(Reason::PlanTooLarge));
    let sel = plan_with(&mut open("constructed.zip"), &Available(true), small(3)).unwrap();
    check("constructed", Some("limit3"), &sel);
    let sel =
        plan_with(&mut open("points.zip"), &Available(true), Limits { work_budget: 0, ..Limits::default() }).unwrap();
    check("points", Some("budget0"), &sel);
    assert_eq!(Limits::default().max_plan_calls, 100_000);
}

#[test]
fn malformed_packages_fail_closed() {
    let CValue::Arr(cases) = fid_canon::parse(&expected("malformed.json")).unwrap() else { panic!("list") };
    assert!(!cases.is_empty());
    for c in &cases {
        let CValue::Obj(o) = c else { panic!("case") };
        let s = |k: &str| match o.get(k) {
            Some(CValue::Str(s)) => s.clone(),
            other => panic!("{k}: {other:?}"),
        };
        let name = s("name");
        let Err(err) = plan(&mut open(&format!("malformed/{name}.zip")), &Available(true)) else {
            panic!("{name}: accepted")
        };
        assert_eq!(err.code(), s("code"), "{name}: {err}");
        assert_eq!(err.reason(), Some(s("reason").as_str()), "{name}: {err}");
    }
}

#[test]
fn not_replayable_feeds_compare_with_the_select_code() {
    let sel = select("missing-points");
    let n = sel.not_replayable().next().unwrap();
    match ResultInput::from(n) {
        ResultInput::NotReplayable { record_id, reason } => {
            assert_eq!(record_id, "hole-2");
            assert_eq!(reason, "POINTS_MISSING");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn reader_errors_pass_through() {
    struct Broken;
    impl PackageView for Broken {
        fn evidence_tier(&self) -> String {
            "points".into()
        }
        fn kernel_manifest_digest(&self) -> Digest {
            Digest::TOMBSTONE
        }
        fn members(&self) -> Vec<MemberInfo> {
            vec![MemberInfo { path: "results/records.json".into(), sha256: Digest::TOMBSTONE }]
        }
        fn read_member(&mut self, _: &str, _: u64) -> Result<Option<Vec<u8>>, PackageError> {
            Err(PackageError { code: "pkg.digest_mismatch".into(), detail: "test".into() })
        }
    }
    let err = plan(&mut Broken, &Available(true)).unwrap_err();
    assert_eq!(err.code(), "pkg.digest_mismatch");
    assert_eq!(err.reason(), None);

    struct Tier(&'static str);
    impl PackageView for Tier {
        fn evidence_tier(&self) -> String {
            self.0.into()
        }
        fn kernel_manifest_digest(&self) -> Digest {
            Digest::TOMBSTONE
        }
        fn members(&self) -> Vec<MemberInfo> {
            Vec::new()
        }
        fn read_member(&mut self, _: &str, _: u64) -> Result<Option<Vec<u8>>, PackageError> {
            Ok(None)
        }
    }
    let err = plan(&mut Tier("everything"), &Available(true)).unwrap_err();
    assert_eq!(err.reason(), Some("evidence_tier"));
    let err = plan(&mut Tier("points"), &Available(true)).unwrap_err();
    assert_eq!(err.reason(), Some("records_missing"));
}

#[test]
fn a_non_kernel_re_emit_never_hides_the_kernel_step() {
    // Review probe of #421: kernel fit at 2, a non-kernel step re-emitting its output C at 4
    // (C also packaged), the distance at 5. The fit is planned and C comes from it.
    let sel = select("shadow");
    check("shadow", None, &sel);
    assert_eq!(entry_indices(&sel, "distance"), [2, 5]);
    let dist = &sel.plan.calls[1];
    assert_eq!(dist.sources[0], InputSource::Call { call: 0, output: 0 });
    assert_eq!(dist.sources[1], InputSource::Packaged(dist.inputs[1]));
    assert_eq!(sel.plan.calls[0].outputs, vec![dist.inputs[0]]);
    let Some(Selected::Replayable { substituted, .. }) = sel.results.iter().find(|r| r.record_id() == "distance")
    else {
        panic!("distance not replayable")
    };
    // The point sets stand in for their import steps and are disclosed; C is not among them.
    assert_eq!(substituted.len(), 2);
    assert!(substituted.iter().all(|(d, _)| *d != dist.inputs[0]));
}

#[test]
fn every_kernel_input_has_a_planned_or_packaged_source() {
    for case in ["points", "constructed", "reasons", "shadow", "missing-points"] {
        let sel = select(case);
        for (k, c) in sel.plan.calls.iter().enumerate() {
            assert_eq!(c.sources.len(), c.inputs.len());
            for (d, src) in c.inputs.iter().zip(&c.sources) {
                match *src {
                    InputSource::Call { call, output } => {
                        assert!(call < k, "{case}: call {k} reads a later call");
                        assert_eq!(sel.plan.calls[call].outputs[output], *d);
                    }
                    InputSource::Packaged(p) => assert_eq!(p, *d),
                }
            }
        }
    }
}

/// A package with one entry of its journal changed and hashed anew, and the records following it.
struct Edited {
    inner: Reader,
    records: Vec<u8>,
    segment: Vec<u8>,
}

impl Edited {
    fn new(line: usize, change: impl Fn(&mut std::collections::BTreeMap<String, CValue>)) -> Edited {
        let mut inner = open("points.zip");
        let mut get = |p: &str| inner.read_member(p, 1 << 24).unwrap().unwrap();
        let (records, segment) = (get("results/records.json"), get("journal/segment.jsonl"));
        let mut lines: Vec<String> = String::from_utf8(segment).unwrap().lines().map(String::from).collect();
        let CValue::Obj(mut entry) = fid_canon::parse(lines[line].as_bytes()).unwrap() else { panic!() };
        let Some(CValue::Obj(header)) = entry.get_mut("header") else { panic!() };
        let Some(CValue::Str(old)) = header.remove("hash") else { panic!() };
        change(header);
        let new = fid_canon::digest(&CValue::Obj(header.clone())).unwrap().to_string();
        header.insert("hash".into(), CValue::Str(new.clone()));
        lines[line] = String::from_utf8(fid_canon::to_canonical_bytes(&CValue::Obj(entry)).unwrap()).unwrap();
        let records = String::from_utf8(records).unwrap().replace(&old, &new).into_bytes();
        Edited { inner, records, segment: (lines.join("\n") + "\n").into_bytes() }
    }
}

impl PackageView for Edited {
    fn evidence_tier(&self) -> String {
        self.inner.evidence_tier()
    }
    fn kernel_manifest_digest(&self) -> Digest {
        self.inner.kernel_manifest_digest()
    }
    fn members(&self) -> Vec<MemberInfo> {
        self.inner.members()
    }
    fn read_member(&mut self, path: &str, max_bytes: u64) -> Result<Option<Vec<u8>>, PackageError> {
        match path {
            "results/records.json" => Ok(Some(self.records.clone())),
            "journal/segment.jsonl" => Ok(Some(self.segment.clone())),
            _ => self.inner.read_member(path, max_bytes),
        }
    }
}

fn inside<'a>(
    o: &'a mut std::collections::BTreeMap<String, CValue>,
    key: &str,
) -> &'a mut std::collections::BTreeMap<String, CValue> {
    match o.get_mut(key) {
        Some(CValue::Obj(x)) => x,
        other => panic!("{key}: {other:?}"),
    }
}

/// AC-6: the lists here are those of the published schema of an entry.
#[test]
fn ac6_the_versions_and_members_are_those_of_the_schema() {
    use fid_vreplay::select::{COMMAND_MEMBERS, ENTRY_VERSIONS, HEADER_MEMBERS, MANIFESTS_MEMBERS};
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../schema/entry.schema.json");
    let CValue::Obj(schema) = fid_canon::parse(&std::fs::read(path).unwrap()).unwrap() else { panic!() };
    let props = |o: &std::collections::BTreeMap<String, CValue>| match o.get("properties") {
        Some(CValue::Obj(p)) => p.clone(),
        other => panic!("{other:?}"),
    };
    let of = |name: &str| match props(&schema).get(name) {
        Some(CValue::Obj(o)) => o.clone(),
        other => panic!("{name}: {other:?}"),
    };
    let names = |o: std::collections::BTreeMap<String, CValue>| props(&o).into_keys().collect::<Vec<_>>();
    let versions: Vec<CValue> = ENTRY_VERSIONS.into_iter().map(CValue::Num).collect();
    assert_eq!(of("schema_version").get("enum"), Some(&CValue::Arr(versions)));
    assert_eq!(props(&schema).into_keys().collect::<Vec<_>>(), HEADER_MEMBERS);
    assert_eq!(names(of("manifests")), MANIFESTS_MEMBERS);
    assert_eq!(names(of("command")), COMMAND_MEMBERS);
}

/// AC-6: version 2, which the app writes, gives the same plan; what is not known is named and refused.
#[test]
fn ac6_an_unknown_version_or_member_is_refused() {
    let line = select("points").plan.calls[0].entry_index;
    let two = plan(
        &mut Edited::new(line, |h| {
            h.insert("schema_version".into(), CValue::Num(2.0));
            h.insert("agent_coedited".into(), CValue::Bool(true));
            let sources = CValue::Arr(vec![CValue::Str("handler".into())]);
            inside(h, "command").insert("event_sources".into(), sources);
        }),
        &Available(true),
    )
    .unwrap();
    assert_eq!((two.plan.results.len(), two.not_replayable().count()), (3, 0));

    type Change = fn(&mut std::collections::BTreeMap<String, CValue>);
    let cases: [(&str, &str, Change); 6] = [
        ("entry_version", "schema_version 99", |h| {
            h.insert("schema_version".into(), CValue::Num(99.0));
        }),
        ("shape", "schema_version is not a number", |h| {
            h.insert("schema_version".into(), CValue::Str("2".into()));
        }),
        ("unknown_member", "\"zeta\"", |h| {
            h.insert("zeta".into(), CValue::Null);
        }),
        ("unknown_member", "manifests.\"kernel_note\"", |h| {
            inside(h, "manifests").insert("kernel_note".into(), CValue::Str("development".into()));
        }),
        // It is a member of version 6 only.
        ("shape", "manifests.kernel_state", |h| {
            inside(h, "manifests").insert("kernel_state".into(), CValue::Str("development".into()));
        }),
        ("unknown_member", "command.\"zeta\"", |h| {
            inside(h, "command").insert("zeta".into(), CValue::Null);
        }),
    ];
    for (reason, words, change) in cases {
        let e = plan(&mut Edited::new(line, change), &Available(true)).unwrap_err();
        assert_eq!((e.code(), e.reason()), ("pkg.malformed", Some(reason)), "{e}");
        assert!(e.to_string().contains(words), "{words}: {e}");
    }
}
