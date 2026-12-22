//! `UNC.RDL.AST` with the kernel of this program, on the bus.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{inspection, uncertainty, Composition, InProcessHost, ProjectRef};
use fid_kci::{KernelCall, KernelError, KernelResult};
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
        fid_kci::evaluate(&fid_kernel::table().unwrap().with_manifest_core_digest(toy("toy_core_digest")), call)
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
