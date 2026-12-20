//! FLOW.DEADEND.CHECK, FLOW.RUNNER.GATE and FLOW.STUDY.RECORD.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use fid_accept::{
    fixes,
    gate::{self, Evidence, Night},
    package::{Assistance, Gating, InputMode, JobPackage, JournalRef, Metric, TimeTarget},
    report::Verdict,
    study::{ImportRoot, StudyError, StudyStore},
};
use fid_canon::CValue as V;
use fid_types::{Digest, PrincipalKind};
use std::collections::BTreeMap;
fn v(bytes: &[u8]) -> V {
    fid_canon::parse(bytes).unwrap()
}
fn s(value: &str) -> V {
    V::Str(value.into())
}
fn map(v: &V) -> &BTreeMap<String, V> {
    let V::Obj(o) = v else { panic!() };
    o
}
fn array(v: &V) -> &[V] {
    let V::Arr(a) = v else { panic!() };
    a
}
fn text(v: &V) -> &str {
    let V::Str(a) = v else { panic!() };
    a
}
fn json(v: &V) -> String {
    String::from_utf8(fid_canon::to_canonical_bytes(v).unwrap()).unwrap()
}
macro_rules! data {
    ($file:literal) => {
        include_bytes!(concat!("../../../fixtures/flow/", $file, ".json"))
    };
}
#[test]
fn missing_or_stale_guide_entries() {
    let ok = v(data!("fixes/manifest-ok"));
    let added = v(data!("fixes/manifest-newcode"));
    let cat = fid_fixes::load(data!("fixes/catalogue-ok")).unwrap();
    let clear = fixes::check(&ok, &cat).unwrap();
    assert_eq!(clear.exit_code(), 0);
    assert!(clear.findings.is_empty());
    let missing = fixes::check(&added, &cat).unwrap();
    assert_eq!(missing.exit_code(), 1);
    assert_eq!(map(&missing.result)["outcome"], s("failed"));
    assert_eq!(missing.findings[0].reason_code, "scan.no_overlap");
    assert_eq!(missing.findings[0].code, "FIX-MISSING");
    assert_eq!(json(&missing.result), json(&fixes::check(&added, &cat).unwrap().result));
    for (bytes, code, exit) in [
        (data!("fixes/catalogue-orphan").as_slice(), "FIX-ORPHAN", 0),
        (data!("fixes/catalogue-badcmd").as_slice(), "FIX-UNKNOWN-COMMAND", 1),
        (data!("fixes/catalogue-badarg").as_slice(), "FIX-BAD-ARG", 1),
    ] {
        let report = fixes::check(&ok, &fid_fixes::load(bytes).unwrap()).unwrap();
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].code, code);
        assert_eq!(report.exit_code(), exit);
        assert_eq!(map(&report.result)["outcome"], s(if exit == 0 { "computed" } else { "failed" }));
    }
}
#[test]
fn embedded_catalogue_is_compared_to_the_live_registry() {
    let check = fixes::check_fixes().unwrap();
    let catalog = fid_registry_build::workspace_catalogue().unwrap();
    let manifest = fid_registry_build::build_workspace(&catalog).unwrap();
    assert_eq!(map(&check.result)["manifest_digest"], s(manifest.digest.as_str()));
    let defs = fid_accept::commands::command_defs().unwrap();
    assert_eq!(defs.len(), 4);
    let import = defs.iter().find(|d| d.id == "accept.import_timing").unwrap();
    assert!(import.human_only);
    assert_eq!(import.mcp_projection.as_str(), "request_only");
}
struct File<'a>(&'a [u8]);
impl ImportRoot for File<'_> {
    fn read(&self, h: &str, max: usize) -> Result<Vec<u8>, StudyError> {
        assert_eq!(h, "root:imports/study.json");
        assert!(self.0.len() <= max);
        Ok(self.0.to_vec())
    }
}
fn import(store: &mut StudyStore, raw: &[u8]) -> Result<V, StudyError> {
    store.import_timing(PrincipalKind::Human, &File(raw), "root:imports/study.json")
}
#[test]
fn aggregate_privacy_duplicate_and_exact_replay() {
    let mut store = StudyStore::default();
    let raw = data!("study/valid");
    assert_eq!(
        store.import_timing(PrincipalKind::Agent, &File(raw), "root:imports/study.json").unwrap_err().code,
        "human_only"
    );
    assert!(store.import_timing(PrincipalKind::Human, &File(raw), "root:imports/../timing").is_err());
    let err = import(&mut store, data!("study/with-partname")).unwrap_err();
    assert_eq!((err.code, err.field.as_str()), ("study.forbidden_content", "part_name"));
    assert!(store.journal().is_empty());
    let receipt = import(&mut store, raw).unwrap();
    assert_eq!(map(&receipt)["count"], V::Num(6.));
    let summaries = store.show_study(Some("JOB.ACC.02"), None).unwrap();
    let row = map(&array(&map(&summaries)["aggregates"])[0]);
    for (key, val) in map(&v(data!("study/valid.expected"))) {
        assert_eq!(row[key], *val)
    }
    for forbidden in ["token", "a1a1", "profile", "journal_start"] {
        assert!(!json(&summaries).contains(forbidden));
        assert!(!String::from_utf8_lossy(&store.journal()[0]).contains(forbidden))
    }
    assert_eq!(import(&mut store, raw).unwrap_err().code, "study.duplicate");
    assert_eq!(store.journal().len(), 1);
    let mut replay = StudyStore::default();
    assert!(replay.replay(raw, b"{}").is_err());
    assert!(replay.journal().is_empty());
    replay.replay(raw, &store.journal()[0]).unwrap();
    assert_eq!(store.journal(), replay.journal());
    assert_eq!(summaries, replay.show_study(None, None).unwrap());
    let mut changed = v(data!("study/disagree"));
    let V::Obj(ref mut fields) = changed else { panic!() };
    fields.insert("assisted".into(), V::Bool(true));
    fields.insert("session".into(), V::Num(3.));
    let warning = import(&mut store, json(&changed).as_bytes()).unwrap();
    assert!(json(&warning).contains("time_disagreement"));
    let a = store.aggregates(None, None);
    assert_eq!(a[0].unassisted.partners, 3);
    assert_eq!(a[0].assisted.partners, 1);
}
#[test]
fn timing_forbids_extra_content_and_preserves_whole_file_atomicity() {
    for (key, val) in
        [("profile", s(&"A".repeat(65))), ("attachment", V::Arr(vec![])), ("release", V::Obj(BTreeMap::new()))]
    {
        let mut row = v(data!("study/disagree"));
        let V::Obj(ref mut fields) = row else { panic!() };
        fields.insert(key.into(), val);
        let mut store = StudyStore::default();
        let e = import(&mut store, json(&row).as_bytes()).unwrap_err();
        assert_eq!(e.code, "study.forbidden_content");
        assert!(store.journal().is_empty());
    }
}
fn package(job: &str, gating: Gating, target: f64) -> JobPackage {
    JobPackage {
        job_id: job.into(),
        variant_id: "full".into(),
        app: "report".into(),
        milestones: vec!["launch-1".into()],
        gating,
        assistance: Assistance::Unassisted,
        input_mode: InputMode::Any,
        journal: JournalRef { file: "journal.jsonl".into(), sha256: Digest::from_bytes([0; 32]) },
        datasets: vec![],
        checks: vec![],
        time_targets: vec![TimeTarget { metric: Metric::TaskS, seconds: target, verified: true }],
        kill_after: None,
        journey_map: None,
    }
}
#[test]
fn gates_use_all_variants_machines_release_and_study_aggregates() {
    let params = v(br#"{"app":"report","milestone":"launch-1"}"#);
    for (fixture, reason) in [
        (data!("gate/ok/evidence").as_slice(), None),
        (data!("gate/two-partners/evidence").as_slice(), Some("insufficient_partners")),
        (data!("gate/outlier/evidence").as_slice(), Some("partner_over_limit")),
        (data!("gate/stale/evidence").as_slice(), Some("stale_nightly")),
    ] {
        let fixture = v(fixture);
        let row = map(&fixture);
        let V::Num(target) = row["target"] else { panic!() };
        let mut store = StudyStore::default();
        import(&mut store, json(&row["records"]).as_bytes()).unwrap();
        let mut aggregates: Vec<_> = store.aggregates(None, None).iter().map(|a| a.to_value().unwrap()).collect();
        let mut packages: Vec<_> =
            array(&row["jobs"]).iter().map(|j| package(text(j), Gating::Gating, target)).collect();
        packages.push(package(text(&row["tracked"]), Gating::Tracked, target));
        let mut nights: Vec<_> = packages
            .iter()
            .map(|p| Night {
                machine: "ref".into(),
                date: text(&row["night"]).into(),
                job: p.job_id.clone(),
                variant: p.variant_id.clone(),
                verdict: if p.gating == Gating::Tracked { Verdict::Fail } else { Verdict::Pass },
            })
            .collect();
        let eval = |pkgs: &[JobPackage], history: &[Night], agg: &[V], p: &V| {
            gate::evaluate(
                &Evidence { packages: pkgs, history, aggregates: agg, release: "r1", today: text(&row["today"]) },
                p,
            )
        };
        let status = eval(&packages, &nights, &aggregates, &params).unwrap();
        let o = map(&status);
        assert_eq!(array(&o["excluded"]).len(), 1);
        assert_eq!(array(&o["jobs"]).len(), 2);
        assert_eq!(json(&status), json(&eval(&packages, &nights, &aggregates, &params).unwrap()));
        if let Some(cause) = reason {
            assert_eq!(o["status"], s("failed"));
            assert!(array(&o["causes"]).contains(&s(cause)));
            continue;
        }
        assert_eq!(o["status"], s("passed"));
        assert!(json(&eval(&[], &nights, &aggregates, &params).unwrap()).contains("no_packages"));
        let override_params = v(br#"{"app":"report","milestone":"launch-1","task_s":9999}"#);
        assert!(eval(&packages, &nights, &aggregates, &override_params).is_err());
        let mut variant = packages[0].clone();
        variant.variant_id = "other".into();
        packages.push(variant);
        let mut failure = nights[0].clone();
        failure.variant = "other".into();
        failure.verdict = Verdict::Fail;
        nights.push(failure.clone());
        assert!(json(&eval(&packages, &nights, &aggregates, &params).unwrap()).contains("job_failed"));
        failure.machine = "second".into();
        failure.verdict = Verdict::Pass;
        nights.push(failure);
        assert_eq!(map(&eval(&packages, &nights, &aggregates, &params).unwrap())["status"], s("passed"));
        let V::Obj(ref mut tamper) = aggregates[0] else { panic!() };
        tamper.insert("partners".into(), V::Num(9.));
        assert_eq!(eval(&packages, &nights, &aggregates, &params).unwrap_err(), "GATE-STUDY-FORMAT");
    }
}

#[test]
fn authenticated_commands_cannot_change_the_import_root_or_bypass_privacy() {
    use fid_accept::{
        commands::Project,
        report::AcceptanceStore,
        study::records::{IMPORT, SHOW},
    };
    use fid_bus::{
        policy::fs::Roots,
        principal::{Channel, ChannelKind, Identity, PrincipalId, SessionId, SessionKey, SessionTable},
    };
    struct TestSession(ChannelKind, SessionKey);
    impl Channel for TestSession {
        fn kind(&self) -> ChannelKind {
            self.0
        }
        fn authenticated_identity(&self) -> Option<Identity> {
            Some(Identity::new(PrincipalId::new("fixture").unwrap()))
        }
        fn session(&self) -> &SessionKey {
            &self.1
        }
    }
    let obj = |name: &str, value: &str| V::Obj(BTreeMap::from([(name.into(), s(value))]));
    let mut table = SessionTable::new();
    let mut actor = |kind, name| {
        let session = table.open_session(SessionId::new(name).unwrap()).unwrap();
        table.derive_principal(&TestSession(kind, session)).unwrap()
    };
    let gui = actor(ChannelKind::Gui, "human");
    let tool = actor(ChannelKind::Mcp, "agent");
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("fixtures/flow/study");
    let roots = Roots::from_value(&V::Arr(vec![V::Obj(BTreeMap::from([
        ("id".into(), s("imports")),
        ("kind".into(), s("import")),
        ("path".into(), s(dir.to_str().unwrap())),
        ("extensions".into(), V::Arr(vec![s("json")])),
    ]))]))
    .unwrap();
    let base = std::env::temp_dir().join(format!(
        "fid-study-commands-{}-{}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir(&base).unwrap();
    let project = Project {
        history: &AcceptanceStore::new(&base),
        imports: &roots,
        release: "r1",
        today: "2026-05-01",
        packages: &[],
    };
    let valid = obj("source", "root:imports/valid.json");
    assert_eq!(project.invoke(&tool, IMPORT, &valid).unwrap_err().code, "human_only");
    assert!(project.invoke(&gui, IMPORT, &obj("source", "root:other/valid.json")).is_err());
    let issue = project.invoke(&gui, IMPORT, &obj("source", "root:imports/with-partname.json")).unwrap_err();
    assert_eq!((issue.code, issue.field.as_deref()), ("study.forbidden_content", Some("part_name")));
    assert!(!base.join("studies").exists());
    assert_eq!(project.invoke(&gui, IMPORT, &valid).unwrap().exit_code, 0);
    let answer = project.invoke(&tool, SHOW, &obj("job", "JOB.ACC.02")).unwrap();
    let row = map(&array(&map(&answer.result)["aggregates"])[0]);
    for (key, val) in map(&v(data!("study/valid.expected"))) {
        assert_eq!(row[key], *val)
    }
    assert!(!json(&answer.result).contains("a1a1"));
    assert_eq!(StudyStore::open(project.history).unwrap().journal().len(), 1);
    std::fs::remove_dir_all(&base).unwrap();
}

#[test]
fn study_store_survives_reopen_refuses_stale_writers_and_checks_replay() {
    use fid_accept::report::AcceptanceStore;
    let base = std::env::temp_dir().join(format!(
        "fid-private-study-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    std::fs::create_dir(&base).unwrap();
    let root = base.join("acceptance/store");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(base.join("acceptance/suite.json"), b"{}").unwrap();
    let store = AcceptanceStore::new(&root);
    let mut first = StudyStore::open(&store).unwrap();
    let mut stale = StudyStore::open(&store).unwrap();
    assert!(!root.join("studies").exists());
    import(&mut first, data!("study/valid")).unwrap();
    assert_eq!(import(&mut stale, data!("study/valid")).unwrap_err().code, "conflict/head_moved");
    assert!(stale.journal().is_empty());
    let opened = StudyStore::open(&store).unwrap();
    assert_eq!(first.journal(), opened.journal());
    let cmd = std::process::Command::new(env!("CARGO_BIN_EXE_fid-accept"))
        .current_dir(&base)
        .args(["show-study", "--job", "JOB.ACC.02", "--release", "r1", "--json"])
        .output()
        .unwrap();
    assert!(cmd.status.success(), "{:?}", cmd.stderr);
    assert_eq!(v(&cmd.stdout), opened.show_study(Some("JOB.ACC.02"), Some("r1")).unwrap());
    assert!(!String::from_utf8_lossy(&cmd.stdout).contains("a1a1"));
    let batch = root.join("studies/0000000000000001.batch");
    let mut bytes = std::fs::read(&batch).unwrap();
    let i = bytes.windows(4).position(|w| w == b"a1a1").unwrap();
    bytes[i] = b'b';
    std::fs::write(batch, bytes).unwrap();
    assert!(matches!(StudyStore::open(&store), Err(StudyError { code: "replay_mismatch", .. })));
    std::fs::remove_dir_all(&base).unwrap();
}
