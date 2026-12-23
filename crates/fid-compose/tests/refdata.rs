//! `UNC.RDL.AST` with the kernel of this program, on the bus.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{inspection, uncertainty, Composition, InProcessHost, ProjectRef};
use fid_kci::{AlgorithmTable, KernelCall, KernelError, KernelResult};
use fid_rdl::selftest::{Builtin, ReleaseFiles, BUILTIN_RELEASE};
use fid_store::OpenMode;
use fid_surface::{Envelope, ErrorCode, Outcome};
use fid_types::Digest;
use fid_unc::model_store::{ReleaseManifestSource, RunningKernel};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const RUN: &str = "rdl.run_selftest@1";

fn read(rel: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(rel)).unwrap()
}

/// TEST ONLY: the kernel of this program, reporting the core digest of the toy release manifest.
struct Released;

fn toy(key: &str) -> Digest {
    let doc = fid_canon::parse(&read("unc/model/graph/store/expected.json")).unwrap();
    Digest::parse(&text_at(&doc, &[key]).unwrap()).unwrap()
}

impl RunningKernel for Released {
    fn evaluate(&self, call: &KernelCall) -> Result<KernelResult, KernelError> {
        let mut out = None;
        self.with_table(&mut |table| out = Some(fid_kci::evaluate(table, call)))?;
        out.unwrap()
    }

    fn with_table(&self, run: &mut dyn FnMut(&AlgorithmTable)) -> Result<(), KernelError> {
        run(&fid_kernel::table().unwrap().with_manifest_core_digest(toy("toy_core_digest")));
        Ok(())
    }
}

impl ReleaseManifestSource for Released {
    fn release_manifest(&self) -> Result<Vec<u8>, String> {
        Ok(read("unc/model/graph/store/toy_release_manifest.json"))
    }
}

fn host_with(inputs: uncertainty::Inputs, roots: Roots) -> InProcessHost {
    let given = inspection::Inputs { uncertainty: inputs, ..Default::default() };
    let composition = Composition::workspace().unwrap().with_inspection(given);
    InProcessHost::with_host(plain_host(), PortKind::Cli, roots, composition).unwrap()
}

fn project(name: &str) -> PathBuf {
    let base = temp_dir(name);
    new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    base
}

fn on(base: &Path, inputs: uncertainty::Inputs) -> Track {
    let root = |id: &str, kind: &str, dir: PathBuf| {
        let s = |t: &str| CValue::Str(t.into());
        obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))])
    };
    let roots = Roots::from_value(&CValue::Arr(vec![
        root("work", "export", base.to_path_buf()),
        root("in", "import", base.join("in")),
    ]));
    let mut h = host_with(inputs, roots.unwrap());
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

fn ask(t: &mut Track, command: &str, params: &[(&str, &str)]) -> Envelope {
    send(t, command, obj(&params.iter().map(|(k, v)| (*k, CValue::Str((*v).into()))).collect::<Vec<_>>()))
}

fn summary(v: &CValue) -> [f64; 3] {
    let CValue::Obj(o) = v else { panic!() };
    let CValue::Obj(s) = &o["summary"] else { panic!() };
    ["passed", "failed", "not_applicable"].map(|k| {
        let CValue::Num(n) = s[k] else { panic!() };
        n
    })
}

/// AC-1 and AC-6: the kernel passes the twelve cases, one event is journaled with the digest of the
/// release manifest, and the same call gives the same record.
#[test]
fn ac1_ac6_the_kernel_passes_and_the_journal_keeps_the_record() {
    let base = project("selftest");
    let released = || uncertainty::Inputs {
        kernel: Some(Arc::new(Released)),
        release_manifest: Some(Arc::new(Released)),
        ..Default::default()
    };
    let before = journal_headers(&base.join("p")).len();
    let done = ask(&mut on(&base, released()), RUN, &[("release", BUILTIN_RELEASE)]);
    assert_eq!(done.outcome, Outcome::Committed, "{done:?}");
    let record = done.result.unwrap();
    assert_eq!(summary(&record), [12.0, 0.0, 0.0], "{record:?}");
    let manifest = toy("toy_manifest_digest").as_str().to_owned();
    assert_eq!(text_at(&record, &["kernel_manifest_digest"]), Some(manifest));
    assert_eq!(text_at(&record, &["kernel_note"]), None, "a released kernel has a digest");
    assert_eq!(text_at(&record, &["mpe_table"]).as_deref(), Some("rdl-mpe@1"));
    let headers = journal_headers(&base.join("p"));
    assert_eq!(headers.len(), before + 1);
    let entry = headers.last().unwrap();
    assert_eq!(text_at(entry, &["kind"]).as_deref(), Some("command"));
    assert_eq!(text_at(entry, &["command", "id"]).as_deref(), Some("rdl.run_selftest"));
    // The project opens again with the record in its journal.
    let again = ask(&mut on(&base, released()), RUN, &[]);
    assert_eq!(again.result.unwrap(), record);
    std::fs::remove_dir_all(base).unwrap();
}

/// AC-5: a dry run gives the record and leaves the journal as it is. Without a project it is the
/// way to check an installation. This build is no release, and the record says so.
#[test]
fn ac5_a_dry_run_leaves_the_journal() {
    let base = project("selftest-dry");
    let before = journal_headers(&base.join("p")).len();
    let command = fid_types::CommandId::parse(RUN).unwrap();
    let mut t = on(&base, uncertainty::Inputs::default());
    let id = t.submit_dry_run(command, obj(&[]), std::time::Duration::from_secs(60)).unwrap();
    t.pump(&mut ());
    let e = t.take(id).unwrap().envelope;
    assert_eq!(e.outcome, Outcome::DryRun, "{e:?}");
    // A dry run answers with the events it would commit, and the record is one of them.
    let answer = String::from_utf8(fid_canon::to_canonical_bytes(&e.result.unwrap()).unwrap()).unwrap();
    let note = r#""kernel_note":"no released version was tested: this record names no kernel manifest""#;
    assert!(answer.contains(note), "{answer}");
    drop(t);
    assert_eq!(journal_headers(&base.join("p")).len(), before);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_selection_a_release_of_the_host_and_what_is_refused() {
    let base = project("selftest-some");
    std::fs::write(base.join("in/some.txt"), "rdl:G/fit.sphere.ls/seed7/0001\n").unwrap();
    std::fs::write(base.join("in/none.txt"), "rdl:G/fit.sphere.ls/seed8/0001\n").unwrap();
    let files: Arc<dyn ReleaseFiles + Send + Sync> = Arc::new(Builtin::open().unwrap());
    let inputs = uncertainty::Inputs { releases: vec![("rdl-release-9.0.0".into(), files)], ..Default::default() };
    let mut t = on(&base, inputs);
    let one = ask(&mut t, RUN, &[("subset", "root:in/some.txt")]);
    assert_eq!(summary(&one.result.unwrap()), [1.0, 0.0, 0.0]);
    let code = |e: Envelope| (e.outcome == Outcome::Failed).then(|| e.error.unwrap().code);
    assert_eq!(code(ask(&mut t, RUN, &[("subset", "root:in/none.txt")])), Some(ErrorCode::ValidationError));
    assert_eq!(code(ask(&mut t, RUN, &[("release", "rdl-release-1.0.0")])), Some(ErrorCode::NotFound));
    // The host names it 9.0.0, but its file has another name.
    assert_eq!(code(ask(&mut t, RUN, &[("release", "rdl-release-9.0.0")])), Some(ErrorCode::ValidationError));
    assert_eq!(code(ask(&mut t, RUN, &[("mpe_table", "loose@1")])), Some(ErrorCode::ValidationError));
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn the_datasets_can_be_read_without_a_project() {
    let mut t = tracker(host_with(uncertainty::Inputs::default(), Roots::default()).into_transport());
    let CValue::Arr(rows) = ask(&mut t, "rdl.list_dataset@1", &[]).result.unwrap() else { panic!() };
    assert_eq!(rows.len(), 12);
    let shown = ask(&mut t, "rdl.show_dataset@1", &[("id", "rdl:G/fit.plane.ls/seed7/0001")]);
    assert_eq!(shown.outcome, Outcome::Computed, "{shown:?}");
    let missing = ask(&mut t, "rdl.show_dataset@1", &[("id", "rdl:G/fit.plane.ls/seed7/0009")]);
    assert_eq!(missing.error.unwrap().code, ErrorCode::NotFound);
}

const FREEZE: &str = "rdl.freeze_release@1";
const SHOW: &str = "rdl.show_release@1";
const FIXTURE: &str = "rdl-release-0.0.0-fixture.1";

/// The digest of the fixture release, as its review sheet would have it.
fn reviewed() -> String {
    text_at(&fid_canon::parse(&read("rdl/freeze/release/release.json")).unwrap(), &["suite_digest"]).unwrap()
}

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// A project with the release directory and the selection of the fixtures below its import root.
fn freezing(name: &str) -> PathBuf {
    let base = project(name);
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/rdl/freeze");
    copy(&fixtures.join("release"), &base.join("in/reviewed"));
    std::fs::copy(fixtures.join("sel_v0.txt"), base.join("in/sel.txt")).unwrap();
    base
}

fn as_roots(base: &Path) -> Roots {
    let s = |t: &str| CValue::Str(t.into());
    let root = |id: &str, kind: &str, dir: PathBuf| {
        obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))])
    };
    let roots = vec![root("work", "export", base.to_path_buf()), root("in", "import", base.join("in"))];
    Roots::from_value(&CValue::Arr(roots)).unwrap()
}

fn as_who(base: &Path, kind: PortKind, person: bool, open: bool) -> Track {
    let session = if person { confirming_host() } else { plain_host() };
    let mut h = host(session, kind, as_roots(base));
    if person {
        h.confirm_human().unwrap();
    }
    if open {
        h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    }
    tracker(h.into_transport())
}

fn freeze_as(base: &Path, person: bool, name: &str) -> Envelope {
    let digest = reviewed();
    let params = [
        ("name", name),
        ("from", "root:in/reviewed"),
        ("source_digest", &digest),
        ("result_digest", &digest),
        ("select", "root:in/sel.txt"),
    ];
    ask(&mut as_who(base, PortKind::Cli, person, true), FREEZE, &params)
}

/// An agent that asks for a release files a request, but not for one that cannot be: the command looks first.
#[test]
fn an_agent_asks_only_for_what_can_be_frozen() {
    let base = freezing("ask");
    let roots = Roots::from_value(&CValue::Arr(
        [("work", "export", base.clone()), ("in", "import", base.join("in"))]
            .map(|(id, kind, dir)| {
                let s = |t: &str| CValue::Str(t.into());
                obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))])
            })
            .into(),
    ));
    let whole = fid_compose::Composition::workspace().unwrap();
    let mut h = fid_compose::InProcessHost::with_agent(plain_host(), "claude", roots.unwrap(), whole).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let (good, made_up) = (reviewed(), format!("sha256:{}", "ab".repeat(32)));
    let mut freeze = |from: &str, digest: &str| {
        let params = [
            ("name", FIXTURE),
            ("from", from),
            ("source_digest", digest),
            ("result_digest", digest),
            ("select", "root:in/sel.txt"),
        ];
        let params = obj(&params.map(|(k, v)| (k, CValue::Str(v.into()))));
        send(&mut t, FILE_REQUEST, asked(FREEZE, params))
    };
    let before = journal_headers(&base.join("p")).len();
    for (from, digest) in [("root:in/reviewed", made_up.as_str()), ("root:in/nothing", good.as_str())] {
        let refused = freeze(from, digest);
        assert_eq!((refused.outcome.clone(), refused.request_id.clone()), (Outcome::Failed, None), "{refused:?}");
    }
    assert_eq!(journal_headers(&base.join("p")).len(), before);
    let filed = freeze("root:in/reviewed", &good);
    assert_eq!(filed.outcome, Outcome::RequestFiled, "{filed:?}");
    assert!(freezes(&base).is_empty());
    // The same for a script and a program that nobody registered.
    for (command, key) in [("script.release@1", "script"), ("program.release@1", "program")] {
        let id = if key == "script" { "none" } else { "01900000-0000-7000-8000-000000000001" };
        let params = obj(&[(key, CValue::Str(id.into())), ("expected_digest", CValue::Str(made_up.clone()))]);
        let refused = send(&mut t, FILE_REQUEST, asked(command, params));
        let code = refused.error.as_ref().map(|e| e.code.clone());
        assert_eq!((refused.outcome.clone(), code), (Outcome::Failed, Some(ErrorCode::NotFound)), "{refused:?}");
    }
}

/// The entries of `rdl.freeze_release@1`.
fn freezes(base: &Path) -> Vec<CValue> {
    let is = |h: &CValue| text_at(h, &["command", "id"]).as_deref() == Some("rdl.freeze_release");
    journal_headers(&base.join("p")).into_iter().filter(is).collect()
}

/// `UNC.RDL.FREEZE.CMD` AC-1 and AC-2 on the bus, with a test-only confirmation of the person: one
/// entry has the release, it is there after the project is opened again, and its name is taken.
#[test]
fn a_person_freezes_a_release_once() {
    let base = freezing("freeze");
    let done = freeze_as(&base, true, FIXTURE);
    assert_eq!(done.outcome, Outcome::Committed, "{done:?}");
    let result = done.result.unwrap();
    let expected = fid_canon::parse(&read("rdl/freeze/release/release.json")).unwrap();
    let suite = text_at(&expected, &["suite_digest"]);
    assert_eq!(text_at(&result, &["suite_digest"]), suite);
    assert!(matches!(&result, CValue::Obj(o) if o["count"] == CValue::Num(5.0)), "{result:?}");
    let entries = freezes(&base);
    assert_eq!(entries.len(), 1);
    assert_eq!(text_at(&entries[0], &["principal", "kind"]).as_deref(), Some("human"), "{:?}", entries[0]);

    let shown = |t: &mut Track, name: &str| ask(t, SHOW, &[("name", name)]);
    let mut t = as_who(&base, PortKind::Cli, false, true);
    let e = shown(&mut t, FIXTURE);
    let CValue::Obj(o) = e.result.unwrap() else { panic!() };
    assert_eq!((&o["release"], &o["standing"]), (&expected, &CValue::Str("frozen".into())));
    // Whoever reads it learns where the data came from.
    assert_eq!(text_at(&o["source"], &["name"]).as_deref(), Some(FIXTURE));
    assert_eq!(text_at(&result, &["source"]).as_deref(), Some(FIXTURE));
    drop(t);
    // What the program brings along says itself that nobody approved it, with a project or without.
    for open in [true, false] {
        let mut t = as_who(&base, PortKind::Cli, false, open);
        let e = shown(&mut t, BUILTIN_RELEASE);
        assert_eq!(text_at(&e.result.unwrap(), &["standing"]).as_deref(), Some("candidate"));
    }

    for name in [FIXTURE, "rdl-release-0.0.0-FIXTURE.1"] {
        let e = freeze_as(&base, true, name);
        assert_eq!(e.outcome, Outcome::Failed);
        assert!(e.error.unwrap().message.contains("release_exists"));
    }
    assert_eq!(freezes(&base).len(), 1);

    // A person can name the files by their paths, without an approved folder.
    let path = |rel: &str| base.join(rel).to_str().unwrap().to_owned();
    let (from, select) = (path("in/reviewed"), path("in/sel.txt"));
    let digest = reviewed();
    let CValue::Obj(mut covered) = expected.clone() else { panic!() };
    covered.remove("suite_digest");
    covered.insert("name".into(), CValue::Str("rdl-release-1.0.0".into()));
    let other = fid_canon::digest(&CValue::Obj(covered)).unwrap().to_string();
    let params = [
        ("name", "rdl-release-1.0.0"),
        ("from", from.as_str()),
        ("source_digest", digest.as_str()),
        ("result_digest", other.as_str()),
        ("select", select.as_str()),
    ];
    let e = ask(&mut as_who(&base, PortKind::Cli, true, true), FREEZE, &params);
    assert_eq!(e.outcome, Outcome::Committed, "{e:?}");
    assert_eq!(freezes(&base).len(), 2);
    std::fs::remove_dir_all(base).unwrap();
}

/// AC-3 and the names of candidates, as they reach the caller. Nothing is journaled.
#[test]
fn what_cannot_be_frozen_says_why() {
    let base = freezing("freeze-refused");
    let why = |name: &str| {
        let e = freeze_as(&base, true, name);
        assert_eq!(e.outcome, Outcome::Failed, "{e:?}");
        e.error.unwrap().message
    };
    assert!(why("rdl-release-0.1.0-candidate.1").contains("candidate_name"));
    assert!(why(BUILTIN_RELEASE).contains("candidate_name"));
    for (id, code) in
        [("rdl:B/fit.plane.mz/sealed/0001", "blind_not_allowed"), ("rdl:G/fit.line.ls/basic/0009", "dataset_not_found")]
    {
        std::fs::write(base.join("in/sel.txt"), format!("{id}\n")).unwrap();
        let text = why("rdl-release-1.0.0");
        assert!(text.contains(code) && text.contains(id), "{text}");
    }
    std::fs::write(base.join("in/sel.txt"), read("rdl/freeze/sel_v0.txt")).unwrap();
    let points = std::fs::read_dir(base.join("in/reviewed/inputs")).unwrap().next().unwrap().unwrap().path();
    let name = points.file_name().unwrap().to_str().unwrap().to_owned();
    std::fs::remove_file(points).unwrap();
    let text = why("rdl-release-1.0.0");
    assert!(text.contains("file_unreadable") && text.contains(&name), "{text}");
    std::fs::remove_file(base.join("in/sel.txt")).unwrap();
    let text = why("rdl-release-1.0.0");
    assert!(text.contains("select"), "{text}");
    assert!(freezes(&base).is_empty());
    std::fs::remove_dir_all(base).unwrap();
}

/// The shipped program cannot confirm that a person is there, so nobody can freeze with it yet. When
/// this fails, `REVIEW.md` in `data/rdl` and the leaf have to say how it is done.
#[test]
fn the_shipped_program_cannot_freeze_yet() {
    assert!(fid_compose::PRESENCE_PROVIDERS.is_empty());
    let sheet = include_str!("../../../data/rdl/candidate-0.1.0/REVIEW.md");
    assert!(sheet.contains("**This is not possible yet.**"));
    assert!(host(plain_host(), PortKind::Cli, Roots::default()).confirm_human().is_err());
}

/// AC-4: a script and an agent freeze, and the entry says who it was (D-072). Without a project nobody does, because
/// no journal could say it.
#[test]
fn whoever_freezes_is_named() {
    let digest = reviewed();
    let params = [
        ("name", FIXTURE),
        ("from", "root:in/reviewed"),
        ("source_digest", &digest),
        ("result_digest", &digest),
        ("select", "root:in/sel.txt"),
    ];
    for kind in ["script", "agent"] {
        let base = freezing("freeze-who");
        let mut t = if kind == "agent" { as_agent(&base) } else { as_who(&base, PortKind::Cli, false, true) };
        let e = ask(&mut t, FREEZE, &params);
        assert_eq!(e.outcome, Outcome::Committed, "{kind}: {e:?}");
        drop(t);
        let entries = freezes(&base);
        assert_eq!(entries.len(), 1);
        assert_eq!(text_at(&entries[0], &["principal", "kind"]).as_deref(), Some(kind), "{:?}", entries[0]);
        std::fs::remove_dir_all(base).unwrap();
    }
    let base = freezing("freeze-nowhere");
    let e = ask(&mut as_who(&base, PortKind::Cli, true, false), FREEZE, &params);
    assert_eq!((e.outcome, e.error.unwrap().code), (Outcome::Failed, ErrorCode::PreconditionFailed));
    assert!(freezes(&base).is_empty());
    std::fs::remove_dir_all(base).unwrap();
}

/// An agent with a name, on a branch of its own.
fn as_agent(base: &Path) -> Track {
    let program = fid_compose::Composition::workspace().unwrap();
    let mut h = fid_compose::InProcessHost::with_agent(plain_host(), "Claude", as_roots(base), program).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}
