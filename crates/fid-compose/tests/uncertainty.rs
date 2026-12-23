//! The uncertainty and reference-suite commands on a real project over the bus: what `fid-unc`,
//! `fid-unc-inst` and `fid-ors` do with a host behind them. Digests come from the fixtures that the
//! independent reference scripts of those crates wrote.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::{parse, CValue};
use fid_compose::{inspection, uncertainty, Composition, InProcessHost, ProjectRef};
use fid_hal_idl::DeviceInstance;
use fid_kci::{AlgorithmTable, CardRegistry, KernelCall, KernelError, KernelResult};
use fid_store::OpenMode;
use fid_surface::{Envelope, ErrorCode, Outcome};
use fid_types::Digest;
use fid_unc::model_store::{ReleaseManifestSource, RunningKernel};
use fid_unc_inst::{DeviceDirectory, DeviceRecord};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const TRACKER: &str = "im:tracker-example@1.0.0";

fn fixtures(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(rel)
}

fn read(rel: &str) -> Vec<u8> {
    std::fs::read(fixtures(rel)).unwrap()
}

fn expected(rel: &str, key: &str) -> String {
    text_at(&parse(&read(rel)).unwrap(), &[key]).unwrap()
}

/// A project folder with the approved import folder `in` beside the project.
fn project(name: &str, files: &[&str]) -> PathBuf {
    let base = temp_dir(name);
    new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    for f in files {
        std::fs::copy(fixtures(f), base.join("in").join(Path::new(f).file_name().unwrap())).unwrap();
    }
    base
}

/// The project folder as the root `work` and the import folder as the root `in`.
fn folders(base: &Path) -> Roots {
    let root = |id: &str, kind: &str, path: PathBuf| {
        let path = CValue::Str(path.to_string_lossy().into_owned());
        obj(&[("id", CValue::Str(id.into())), ("kind", CValue::Str(kind.into())), ("path", path)])
    };
    Roots::from_value(&CValue::Arr(vec![
        root("work", "export", base.to_path_buf()),
        root("in", "import", base.join("in")),
    ]))
    .unwrap()
}

/// A session of `kind` on the project, with `inputs` from the host.
fn session(base: &Path, kind: PortKind, inputs: uncertainty::Inputs) -> Track {
    let given = inspection::Inputs { uncertainty: inputs, ..Default::default() };
    let composition = Composition::workspace().unwrap().with_inspection(given);
    let mut h = InProcessHost::with_host(plain_host(), kind, folders(base), composition).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

fn script(base: &Path) -> Track {
    session(base, PortKind::Cli, uncertainty::Inputs::default())
}

fn ask(t: &mut Track, command: &str, params: &[(&str, &str)]) -> Envelope {
    send(t, command, obj(&params.iter().map(|(k, v)| (*k, CValue::Str((*v).into()))).collect::<Vec<_>>()))
}

fn done(e: Envelope, outcome: &Outcome) -> CValue {
    assert_eq!(&e.outcome, outcome, "{e:?}");
    e.result.unwrap()
}

/// The code and the text of a refusal.
fn refused(e: Envelope) -> (ErrorCode, String) {
    assert_eq!(e.outcome, Outcome::Failed, "{e:?}");
    let detail = detail(&e, "detail").unwrap_or_default();
    let error = e.error.unwrap();
    (error.code, format!("{} {detail}", error.message))
}

fn text(v: &CValue, key: &str) -> String {
    text_at(v, &[key]).unwrap()
}

fn import(t: &mut Track, file: &str) -> Envelope {
    ask(t, "unc.import_instrument_model@1", &[("file", &format!("root:in/{file}"))])
}

#[test]
fn an_instrument_model_is_imported_shown_after_reopening_and_undone() {
    let base = project(
        "unc-inst",
        &["unc/inst/tracker_example.json", "unc/inst/tracker_example_conflict.json", "unc/inst/arm_example.json"],
    );
    let mut t = script(&base);
    let stored = done(import(&mut t, "tracker_example.json"), &Outcome::Committed);
    assert_eq!((text(&stored, "model"), text(&stored, "outcome")), (TRACKER.into(), "stored".into()));
    assert_eq!(text(&stored, "author_kind"), "script");
    let digest = text(&stored, "digest");
    assert!(std::fs::read_to_string(fixtures("unc/inst/digests.txt")).unwrap().contains(&digest));

    // The same content again stores nothing; other content under the same id is refused.
    assert_eq!(text(&done(import(&mut t, "tracker_example.json"), &Outcome::Committed), "outcome"), "already_stored");
    let (code, why) = refused(import(&mut t, "tracker_example_conflict.json"));
    assert_eq!(code, ErrorCode::Conflict, "{why}");
    assert!(why.contains("version_conflict"), "{why}");
    drop(t);

    // The document is in the project: the file it came from is not needed any more.
    std::fs::remove_file(base.join("in/tracker_example.json")).unwrap();
    let mut t = script(&base);
    let shown = done(ask(&mut t, "unc.show_instrument_model@1", &[("id", TRACKER)]), &Outcome::Computed);
    assert_eq!(text(&shown, "canonical").into_bytes(), read("unc/inst/tracker_example.canonical.json"));
    assert_eq!(text(&shown, "digest"), digest);

    done(import(&mut t, "arm_example.json"), &Outcome::Committed);
    ask(&mut t, "journal.undo@1", &[]);
    ask(&mut t, "unc.show_instrument_model@1", &[("id", TRACKER)]).result.unwrap();
    let arm = text_at(&parse(&read("unc/inst/arm_example.json")).unwrap(), &["id"]);
    let arm = arm.unwrap_or_else(|| "im:arm-example@1.0.0".into());
    let (code, why) = refused(ask(&mut t, "unc.show_instrument_model@1", &[("id", &arm)]));
    assert_eq!(code, ErrorCode::NotFound, "{why}");
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}

/// A folder outside the root, a raw path and another kind of file.
#[test]
fn a_model_file_comes_only_from_an_approved_root() {
    let base = project("unc-files", &["unc/inst/tracker_example.json"]);
    std::fs::copy(base.join("in/tracker_example.json"), base.join("in/tracker.txt")).unwrap();
    let raw = base.join("in/tracker_example.json").to_string_lossy().into_owned();
    let mut t = script(&base);
    let before = journal_headers(&base.join("p")).len();
    for (file, want) in [
        (raw.as_str(), ErrorCode::RawPathRefused),
        ("root:other/tracker_example.json", ErrorCode::PolicyRefused),
        ("root:in/../x.json", ErrorCode::RootEscape),
        ("root:in/tracker.txt", ErrorCode::PolicyRefused),
    ] {
        let (code, why) = refused(ask(&mut t, "unc.import_instrument_model@1", &[("file", file)]));
        assert_eq!(code, want, "{file}: {why}");
        assert!(!why.contains(&raw), "{why}");
    }
    assert_eq!(journal_headers(&base.join("p")).len(), before);
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}

/// The stand-in tracker of `fid-unc-inst`.
struct StandIn;

impl DeviceDirectory for StandIn {
    fn device(&self, device: &str) -> Result<Option<DeviceRecord>, String> {
        let instance = DeviceInstance::from_json(&read("unc/inst/standin/sim-tracker-1.instance.json")).unwrap();
        let descriptor = read("unc/inst/standin/sim-tracker-1.profile.json");
        Ok((device == "sim-tracker-1").then_some(DeviceRecord { instance, descriptor }))
    }
}

#[test]
fn a_model_is_bound_to_the_project_and_to_a_device() {
    let base = project("unc-bind", &["unc/inst/tracker_example.json"]);
    let with_device = || uncertainty::Inputs { devices: Some(Arc::new(StandIn)), ..Default::default() };
    let mut t = session(&base, PortKind::Cli, with_device());
    let bind = |t: &mut Track, target: (&str, CValue)| {
        send(t, "unc.bind_instrument_model@1", obj(&[("model", CValue::Str(TRACKER.into())), target]))
    };
    let device = || ("device", CValue::Str("sim-tracker-1".into()));
    assert_eq!(refused(bind(&mut t, device())).0, ErrorCode::NotFound);
    done(import(&mut t, "tracker_example.json"), &Outcome::Committed);
    let of_project = done(bind(&mut t, ("project", CValue::Bool(true))), &Outcome::Committed);
    assert_eq!((text(&of_project, "target"), text(&of_project, "outcome")), ("project".into(), "bound".into()));
    let bound = done(bind(&mut t, device()), &Outcome::Committed);
    for key in ["descriptor_digest", "device_instance_digest"] {
        assert_eq!(text(&bound, key), expected("unc/inst/expected.json", key));
    }
    assert_eq!(refused(bind(&mut t, ("device", CValue::Str("sim-tracker-2".into())))).0, ErrorCode::NotFound);
    drop(t);
    // Reopened, with the evidence of the device read back from the journal.
    let mut t = session(&base, PortKind::Cli, with_device());
    assert_eq!(text(&done(bind(&mut t, device()), &Outcome::Committed), "outcome"), "already_bound");
    drop(t);
    // Without a directory, no device can be named.
    let (code, why) = refused(bind(&mut script(&base), device()));
    assert_eq!(code, ErrorCode::PreconditionFailed, "{why}");
    assert!(why.contains("device_unavailable"), "{why}");
    std::fs::remove_dir_all(base).unwrap();
}

struct Release;

impl ReleaseManifestSource for Release {
    fn release_manifest(&self) -> Result<Vec<u8>, String> {
        Ok(read("unc/model/graph/store/toy_release_manifest.json"))
    }
}

/// TEST ONLY: a kernel that reports the core digest of the toy manifest.
struct Toy;

impl RunningKernel for Toy {
    fn evaluate(&self, call: &KernelCall) -> Result<KernelResult, KernelError> {
        let mut out = None;
        self.with_table(&mut |table| out = Some(fid_kci::evaluate(table, call)))?;
        out.unwrap()
    }

    fn with_table(&self, run: &mut dyn FnMut(&AlgorithmTable)) -> Result<(), KernelError> {
        let core = Digest::parse(&expected("unc/model/graph/store/expected.json", "toy_core_digest")).unwrap();
        let table = AlgorithmTable::new(Vec::new(), CardRegistry::default()).unwrap();
        run(&table.with_manifest_core_digest(core));
        Ok(())
    }
}

fn released() -> uncertainty::Inputs {
    uncertainty::Inputs { kernel: Some(Arc::new(Toy)), release_manifest: Some(Arc::new(Release)), ..Default::default() }
}

const MODEL_FILE: &str = "unc/model/graph/bore_ls.json";

#[test]
fn a_model_is_stored_and_validated_against_the_kernel() {
    let base = project("unc-model", &[MODEL_FILE]);
    let file = [("file", "root:in/bore_ls.json")];
    // A kernel of the host without a manifest is refused. Only the kernel of the program itself can be used
    // without one (D-108), and that does not have the operators of this model.
    let unset = || uncertainty::Inputs { kernel: Some(Arc::new(Toy)), ..Default::default() };
    let mut t = session(&base, PortKind::Cli, unset());
    for command in ["unc.create_model@1", "unc.validate_model@1"] {
        let (code, why) = refused(ask(&mut t, command, &file));
        assert_eq!(code, ErrorCode::PreconditionFailed, "{why}");
        assert!(why.contains("kernel_manifest_unavailable"), "{why}");
    }
    drop(t);
    let mut t = script(&base);
    let checked = done(ask(&mut t, "unc.validate_model@1", &file), &Outcome::Computed);
    assert!(matches!(&checked, CValue::Obj(o) if o["valid"] == CValue::Bool(false)), "{checked:?}");
    let (code, why) = refused(ask(&mut t, "unc.create_model@1", &file));
    assert_eq!(code, ErrorCode::ValidationError, "{why}");
    drop(t);

    let mut t = session(&base, PortKind::Cli, released());
    let checked = done(ask(&mut t, "unc.validate_model@1", &file), &Outcome::Computed);
    assert!(matches!(&checked, CValue::Obj(o) if o["valid"] == CValue::Bool(true)), "{checked:?}");
    let stored = done(ask(&mut t, "unc.create_model@1", &file), &Outcome::Committed);
    assert_eq!(text(&stored, "outcome"), "stored");
    assert_eq!(text(&stored, "digest"), text(&checked, "digest"));
    let inline = String::from_utf8(read(MODEL_FILE)).unwrap();
    let again = done(ask(&mut t, "unc.create_model@1", &[("inline", &inline)]), &Outcome::Committed);
    assert_eq!(text(&again, "outcome"), "already_stored");
    let (code, _) = refused(ask(&mut t, "unc.create_model@1", &[("inline", "{}")]));
    assert_eq!(code, ErrorCode::ValidationError);
    drop(t);

    // A stored model can be read without a released kernel.
    let model = text(&stored, "model");
    let shown = done(ask(&mut script(&base), "unc.show_model@1", &[("ref", &model)]), &Outcome::Computed);
    assert_eq!(text(&shown, "digest"), text(&stored, "digest"));
    std::fs::remove_dir_all(base).unwrap();
}

/// The bus routes an agent to a branch of its own, and a session without one writes nothing.
#[test]
fn an_agent_does_not_write_a_model_to_the_working_branch() {
    let base = project("unc-agent", &["unc/inst/tracker_example.json"]);
    let mut t = session(&base, PortKind::Mcp, uncertainty::Inputs::default());
    let (code, why) = refused(import(&mut t, "tracker_example.json"));
    assert_eq!(code, ErrorCode::PolicyRefused, "{why}");
    drop(t);
    assert_eq!(
        refused(ask(&mut script(&base), "unc.show_instrument_model@1", &[("id", TRACKER)])).0,
        ErrorCode::NotFound
    );
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn the_reference_suites_of_the_host_are_listed_and_checked_without_a_project() {
    let mut suites = fid_ors::SuiteStore::new();
    let mut cases: Vec<_> =
        std::fs::read_dir(fixtures("ors/trace/good_suite/cases")).unwrap().map(|e| e.unwrap().path()).collect();
    cases.sort();
    let cases: Vec<Vec<u8>> = cases.iter().map(|p| std::fs::read(p).unwrap()).collect();
    let refs: Vec<&[u8]> = cases.iter().map(Vec::as_slice).collect();
    let suite = fid_ors::Suite::from_json(&read("ors/trace/good_suite/suite.json"), &refs).unwrap();
    let handle = suite.handle();
    suites.install(suite).unwrap();
    let session = |suites| {
        let given = inspection::Inputs {
            uncertainty: uncertainty::Inputs { suites, ..Default::default() },
            ..Default::default()
        };
        let composition = Composition::workspace().unwrap().with_inspection(given);
        tracker(
            InProcessHost::with_host(plain_host(), PortKind::Cli, Roots::default(), composition)
                .unwrap()
                .into_transport(),
        )
    };
    let mut t = session(suites);
    let CValue::Arr(listed) = done(ask(&mut t, "rdl.list_suite@1", &[]), &Outcome::Computed) else { panic!() };
    assert_eq!(listed.len(), 1);
    let report = done(ask(&mut t, "rdl.check_suite@1", &[("suite", &handle)]), &Outcome::Computed);
    assert!(matches!(&report, CValue::Obj(o) if o.contains_key("findings")), "{report:?}");
    assert_eq!(refused(ask(&mut t, "rdl.check_suite@1", &[("suite", "ors-other@1.0.0")])).0, ErrorCode::NotFound);
    // No suite is shipped yet.
    let none = done(ask(&mut session(fid_ors::SuiteStore::new()), "rdl.list_suite@1", &[]), &Outcome::Computed);
    assert_eq!(none, CValue::Arr(vec![]));
}

/// `UNC.INST.MPE.DERIVE` AC-1 to AC-3 on the bus, with an invented table of the host.
#[test]
fn an_instrument_model_is_derived_from_a_datasheet() {
    let base = project("unc-mpe", &["unc/inst/mpe/datasheet_example.json", "unc/inst/mpe/datasheet_missing.json"]);
    let maps = [("example", "map_example.json"), ("example-draft", "map_draft.json")]
        .map(|(id, f)| (format!("mpe-map/{id}@1.0.0"), read(&format!("unc/inst/mpe/{f}"))));
    let inputs = || uncertainty::Inputs { mpe_maps: maps.clone().into(), ..Default::default() };
    let mut t = session(&base, PortKind::Cli, inputs());
    let params = |map: &str, file: &str| {
        obj(&[("map", CValue::Str(format!("mpe-map/{map}@1.0.0"))), ("values", CValue::Str(format!("root:in/{file}")))])
    };
    let derive = |t: &mut Track, map: &str, file: &str| send(t, "unc.derive_instrument_model@1", params(map, file));
    let before = journal_headers(&base.join("p")).len();
    let (code, why) = refused(derive(&mut t, "example", "datasheet_missing.json"));
    assert_eq!(code, ErrorCode::ValidationError, "{why}");
    assert!(why.contains("term_missing: EX_P"), "{why}");
    let (code, why) = refused(derive(&mut t, "example-draft", "datasheet_example.json"));
    assert_eq!(code, ErrorCode::PreconditionFailed, "{why}");
    assert!(why.contains("map_not_reviewed"), "{why}");
    assert_eq!(refused(derive(&mut t, "none", "datasheet_example.json")).0, ErrorCode::NotFound);
    assert_eq!(journal_headers(&base.join("p")).len(), before);
    let command = fid_types::CommandId::parse("unc.derive_instrument_model@1").unwrap();
    let id = t.submit_dry_run(
        command,
        params("example-draft", "datasheet_example.json"),
        std::time::Duration::from_secs(60),
    );
    t.pump(&mut ());
    let scratch = t.take(id.unwrap()).unwrap().envelope;
    assert_eq!(scratch.outcome, Outcome::DryRun, "{scratch:?}");
    assert_eq!(journal_headers(&base.join("p")).len(), before);

    // UNC.INST.MPE.CMM.TABLE: the table that the program ships is a draft, so it gives a scratch model and no other.
    let sheet = r#"{"device_class":"cmm","model":"im:invented@1.0.0","schema":"mpe-values/v1","source":"Invented","terms":{
        "E0,MPE":{"a":"1.5","divisor":"333","length_unit":"mm","unit":"um"},
        "P_Form.SS,MPE":{"a":"1.8","unit":"um"},"P_Size.SS,MPE":{"a":"1.9","unit":"um"}}}"#;
    std::fs::write(base.join("in/sheet.json"), sheet).unwrap();
    let shipped = obj(&[
        ("map", CValue::Str("mpe-map/cmm-tactile@0.1.0".into())),
        ("values", CValue::Str("root:in/sheet.json".into())),
    ]);
    let (_, why) = refused(send(&mut t, "unc.derive_instrument_model@1", shipped.clone()));
    assert!(why.contains("map_not_reviewed"), "{why}");
    let command = fid_types::CommandId::parse("unc.derive_instrument_model@1").unwrap();
    let id = t.submit_dry_run(command, shipped, std::time::Duration::from_secs(60));
    t.pump(&mut ());
    assert_eq!(t.take(id.unwrap()).unwrap().envelope.outcome, Outcome::DryRun);
    let map = fid_unc_inst::mpe::shipped("mpe-map/cmm-tactile@0.1.0").unwrap();
    let map = fid_unc_inst::mpe::MpeMap::parse(map.as_bytes()).unwrap();
    assert!(fid_unc_inst::mpe::derive(&map, sheet.as_bytes()).unwrap().draft);
    assert_eq!(journal_headers(&base.join("p")).len(), before);

    let made = done(derive(&mut t, "example", "datasheet_example.json"), &Outcome::Committed);
    assert_eq!((text(&made, "model"), text(&made, "outcome")), ("im:example-device@1.0.0".into(), "stored".into()));
    drop(t);
    // Reopened by a program without the table: the evidence is in the project.
    let mut t = script(&base);
    let shown = done(ask(&mut t, "unc.show_instrument_model@1", &[("id", &text(&made, "model"))]), &Outcome::Computed);
    assert_eq!(text(&shown, "derivation"), text(&made, "record"));
    let bind = obj(&[("model", CValue::Str(text(&made, "model"))), ("project", CValue::Bool(true))]);
    done(send(&mut t, "unc.bind_instrument_model@1", bind), &Outcome::Committed);
    assert_eq!(refused(derive(&mut t, "example", "datasheet_example.json")).0, ErrorCode::NotFound);
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}

/// `UNC.MODEL.BIND` on a real project: a stored model, a result of the characteristic it names, the
/// binding, and its adoption, which is a record and nothing waits for.
#[test]
fn a_stored_model_is_bound_to_a_characteristic_and_adopted() {
    let base = project("unc-bind-model", &[MODEL_FILE]);
    let plan = r#"{"$form":"qif-json/lossless@1","DiameterCharacteristicItem":{"@id":7,"Name":"Bore","CharacteristicNominalId":{"$value":1}}}"#;
    std::fs::write(base.join("in/plan.json"), plan).unwrap();
    // The model names the characteristic of its output; the plan calls it 7.
    let model = String::from_utf8(read(MODEL_FILE)).unwrap().replace("DIM-1", "7");
    std::fs::write(base.join("in/model.json"), model).unwrap();
    let mut t = session(&base, PortKind::Cli, released());
    done(ask(&mut t, "import.qif_json@1", &[("source", "root:in/plan.json"), ("unit", "mm")]), &Outcome::Committed);
    let stored = done(ask(&mut t, "unc.create_model@1", &[("file", "root:in/model.json")]), &Outcome::Committed);
    drop(t);

    // Binding needs no released kernel: the model was validated when it was stored.
    let list = |items: &[&str]| CValue::Arr(items.iter().map(|i| CValue::Str((*i).into())).collect());
    let inputs = ["probe_r:7.value", "pts_noise:model", "form:model", "thermal_strain:model", "scale_err:model"];
    let bind = |t: &mut Track, map: &[&str]| {
        let model = CValue::Str("um:bore-ls@1.0.0".into());
        send(t, "unc.bind_model@1", obj(&[("model", model), ("chars", list(&["7"])), ("map", list(map))]))
    };
    let mut t = script(&base);
    let before = journal_headers(&base.join("p")).len();
    let (code, why) = refused(bind(&mut t, &inputs));
    assert_eq!(code, ErrorCode::ValidationError, "{why}");
    assert!(why.contains("input_unmapped: tilt"), "{why}");
    assert_eq!(journal_headers(&base.join("p")).len(), before);
    let whole = [&inputs[..], &["tilt:model"]].concat();
    let bound = done(bind(&mut t, &whole), &Outcome::Committed);
    assert_eq!(text(&bound, "model_digest"), text(&stored, "digest"));
    assert_eq!((text(&bound, "author_kind"), text(&bound, "model_author_kind")), ("script".into(), "script".into()));
    let exact = format!("um:bore-ls@1.0.0#{}", text(&stored, "digest"));
    done(ask(&mut t, "unc.adopt_model@1", &[("model", &exact)]), &Outcome::Committed);
    drop(t);

    // A person, in a session of their own. The binding came back from the journal.
    let mut h =
        InProcessHost::with_host(confirming_host(), PortKind::Cli, folders(&base), Composition::workspace().unwrap())
            .unwrap();
    h.confirm_human().unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut t = tracker(h.into_transport());
    let (_, why) = refused(bind(&mut t, &whole));
    assert!(why.contains("binding_unchanged"), "{why}");
    let (_, why) = refused(ask(&mut t, "unc.adopt_model@1", &[("model", &exact)]));
    assert!(why.contains("not_a_proposal"), "{why}");
    drop(t);
    std::fs::remove_dir_all(base).unwrap();
}

/// The commands that ask for the plan of every stage work in a program run, also in a project that has
/// no containers: there a run's stage carries the ID of the program run and counts to the first plan.
#[test]
fn the_readers_of_the_plans_know_the_stage_of_a_run() {
    for explicit in [false, true] {
        let map = "io/res/csv/in/user_map.json";
        let base = project(if explicit { "unc-plans-staged" } else { "unc-plans-plain" }, &[map]);
        let model = String::from_utf8(read(MODEL_FILE)).unwrap().replace("DIM-1", "7");
        std::fs::write(base.join("in/model.json"), model).unwrap();
        std::fs::write(base.join("in/part.csv"), "characteristic_id;actual;unit\nC01;0,0123;mm\n").unwrap();
        let plan = r#"{"$form":"qif-json/lossless@1","DiameterCharacteristicItem":{"@id":7,"Name":"Bore","CharacteristicNominalId":{"$value":1}}}"#;
        std::fs::write(base.join("in/plan.json"), plan).unwrap();
        let step = |n: u32, command: &str, args: &str| {
            format!(
                r#"{{"args":{{{args}}},"command":"{command}","kind":"invoke","major":1,"step_id":"0190d000-0000-7000-8000-{n:012}"}}"#
            )
        };
        let import = r#""create_missing":{"literal":true},"map":{"literal":"root:in/user_map.json"},"source":{"literal":"root:in/part.csv"},"source_software":{"literal":"C"}"#;
        let declare =
            r#""U":{"literal":"0.001"},"char":{"literal":"C01"},"source":{"literal":"S"},"unit":{"literal":"mm"}"#;
        let bind = r#""chars":{"literal":["7"]},"map":{"literal":["probe_r:7.value","pts_noise:model","form:model","thermal_strain:model","scale_err:model","tilt:model"]},"model":{"literal":"um:bore-ls@1.0.0"}"#;
        let steps = [
            step(1, "import.results_csv", import),
            step(2, "decide.list_rule", ""),
            step(3, "unc.declare_uncertainty", declare),
            step(4, "unc.bind_model", bind),
        ];
        let program = "0190d000-0000-7000-8000-0000000000aa";
        let held = Digest::from_bytes(fid_canon::digest_bytes(&read(map)).0);
        let file = format!(
            r#"{{"format":"fid-program","format_version":1,"program_id":"{program}","meta":{{"shared_elements":["root:in/user_map.json"],"shared_files":{{"root:in/user_map.json":"{}"}},"title":"T"}},"params":[],"variables":[],"subroutines":[],"main":[{}]}}"#,
            held.as_str(),
            steps.join(",")
        );
        std::fs::write(base.join("in/prog.json"), file).unwrap();

        let mut t = session(&base, PortKind::Cli, released());
        let mut id = |command: &str, params: &[(&str, &str)], key: &str| {
            text(&done(ask(&mut t, command, params), &Outcome::Committed), key)
        };
        if explicit {
            let part = id("project.create_part@1", &[("label", "P")], "part");
            let revision = id("project.create_revision@1", &[("label", "A"), ("part", &part)], "revision");
            let plan = id("project.create_plan@1", &[("revision", &revision)], "plan");
            let run = id("project.create_run@1", &[("plan", &plan), ("revision", &revision)], "run");
            id("project.add_stage@1", &[("label", "S"), ("run", &run)], "stage");
        }
        done(ask(&mut t, "import.qif_json@1", &[("source", "root:in/plan.json"), ("unit", "mm")]), &Outcome::Committed);
        done(ask(&mut t, "unc.create_model@1", &[("file", "root:in/model.json")]), &Outcome::Committed);
        drop(t);

        let host = confirming_host();
        let mut h = InProcessHost::with_host(host, PortKind::Cli, folders(&base), Composition::workspace().unwrap());
        let h_ref = h.as_mut().unwrap();
        h_ref.confirm_human().unwrap();
        h_ref.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
        let mut t = tracker(h.unwrap().into_transport());
        let made = ask(&mut t, "program.import_draft@1", &[("source", "root:in/prog.json")]);
        let digest = text(&done(made, &Outcome::Committed), "draft_digest");
        let yes = || CValue::Bool(true);
        let run = [
            ("program", CValue::Str(program.into())),
            ("program_digest", CValue::Str(digest)),
            ("trial", yes()),
            ("use_recorded_inputs", yes()),
        ];
        // Twice: the second run finds the stage of the first.
        for _ in 0..2 {
            let ran = done(send(&mut t, "program.run@1", obj(&run)), &Outcome::Committed);
            assert_eq!(text(&ran, "outcome"), "succeeded", "explicit {explicit}: {ran:?}");
        }
        drop(t);
        std::fs::remove_dir_all(base).unwrap();
    }
}
