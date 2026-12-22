//! AC-18 of `AUTO.SURF.COMPOSE` (D-076): what an exact replay needs of each committed command is
//! in the journal.
//!
//! A project is changed by the commands of the composition that `fid` runs. Before each one the
//! project folder is copied. Afterwards the project is opened again, and each command runs a
//! second time on its copy, that is on the state it was decided at, with nothing but what its
//! entry holds: the arguments, the observations and the copies of the files it read. The clock
//! and the random source are not reachable then. The events and outputs must be the recorded
//! ones. A command whose entry has a gap is named instead, with the reason.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue::{self, Arr, Bool, Num, Obj, Str};
use fid_canon::{digest_bytes, to_canonical_bytes};
use fid_compose::observe::{with_recorded, Mismatch, EXTERNAL_FILE};
use fid_compose::ProjectRef;
use fid_journal::{Field, HeaderBody, Journal, ObservedInput, RecordedSalts, ReplayRecord, VerifiedEntry, SCHEMA_V3};
use fid_store::{OpenMode, Store};
use fid_surface::{Envelope, Outcome};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

fn s(t: &str) -> CValue {
    Str(t.into())
}

fn nums(v: &[f64]) -> CValue {
    Arr(v.iter().map(|x| Num(*x)).collect())
}

fn list(v: &[&str]) -> CValue {
    Arr(v.iter().map(|x| s(x)).collect())
}

/// Opens the project `p` in `base` with an export root `work` there and an import root `src` in
/// `in`, both the same for a command and its second run.
fn open(base: &Path) -> Track {
    let root = |dir: PathBuf, id: &str, kind: &str| {
        obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))])
    };
    let roots = [root(base.to_path_buf(), "work", "export"), root(base.join("in"), "src", "import")];
    let mut h = host(plain_host(), PortKind::Cli, Roots::from_value(&Arr(roots.to_vec())).unwrap());
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &to.join(entry.file_name()));
        } else {
            fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}

/// Every entry of the project in `dir`, verified, in order.
fn entries(dir: &Path) -> Vec<VerifiedEntry> {
    let store = Store::open(dir, OpenMode::Read).unwrap();
    let mut out = Vec::new();
    Journal::visit_verified_store(&store, "record", |e| {
        out.push(e);
        Ok::<(), ()>(())
    })
    .unwrap()
    .unwrap();
    out
}

fn record_of(entry: &VerifiedEntry) -> ReplayRecord {
    ReplayRecord::from_value(&entry.payload.values[&Field::Replay]).unwrap()
}

struct Step {
    command: String,
    params: CValue,
    /// The folder with the project as it was before the command.
    before: PathBuf,
}

struct Lab {
    base: PathBuf,
    steps: Vec<Step>,
}

impl Lab {
    fn new(name: &str) -> Lab {
        let base = temp_dir(name);
        new_project(&base);
        fs::create_dir(base.join("in")).unwrap();
        Lab { base, steps: Vec::new() }
    }

    /// Runs a command that commits, in a session of its own, and returns its result.
    fn run(&mut self, command: &str, params: &[(&str, CValue)]) -> CValue {
        let before = self.base.join(format!("before-{:02}", self.steps.len()));
        copy_dir(&self.base.join("p"), &before.join("p"));
        fs::create_dir(before.join("in")).unwrap();
        let envelope: Envelope = send(&mut open(&self.base), command, obj(params));
        assert_eq!(envelope.outcome, Outcome::Committed, "{command}: {envelope:?}");
        self.steps.push(Step { command: command.to_string(), params: obj(params), before });
        envelope.result.unwrap_or(CValue::Null)
    }

    fn fixture(&self, path: &str, name: &str) {
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures").join(path);
        fs::copy(from, self.base.join("in").join(name)).unwrap();
    }

    fn points(&mut self, name: &str, points: &[[f64; 3]]) -> String {
        let rows = Arr(points.iter().map(|p| nums(p)).collect());
        text_at(&self.run("geo.create_point_set@1", &[("name", s(name)), ("points", rows)]), &["element"]).unwrap()
    }

    fn fit(&mut self, kind: &str, element: &str) -> String {
        let params = [("element", s(element)), ("name", s(kind))];
        text_at(&self.run(&format!("fit.ls_{kind}@1"), &params), &["element"]).unwrap()
    }
}

/// Puts the copies of the files that `record` names where the arguments of the command name them.
fn restore_files(step: &Step, record: &ReplayRecord, project: &Path) {
    let Obj(params) = &step.params else { panic!() };
    let handles = ["source", "map", "form", "bindings", "declaration"].iter().filter_map(|k| match params.get(*k) {
        Some(Str(h)) => h.strip_prefix("root:src/").or_else(|| h.strip_prefix("root://src/")),
        _ => None,
    });
    let files = record.observations.iter().filter_map(|o| match o {
        ObservedInput::Blob { kind, digest } if kind == EXTERNAL_FILE => Some(*digest),
        _ => None,
    });
    let (handles, files): (Vec<_>, Vec<_>) = (handles.collect(), files.collect());
    assert_eq!(handles.len(), files.len(), "{}: a file that it read is not recorded", step.command);
    let store = Store::open(project, OpenMode::Read).unwrap();
    for (name, digest) in handles.iter().zip(files) {
        let bytes = store.blobs().read_object(&fid_types::Digest::from_bytes(digest.0), 8 << 20).unwrap();
        assert_eq!(digest_bytes(&bytes), digest);
        fs::write(step.before.join("in").join(name), bytes).unwrap();
    }
}

/// The parts of an entry that a replay has to give again.
fn produced(e: &VerifiedEntry) -> (Vec<u8>, CValue) {
    let bytes = |f: Field| e.payload.values.get(&f).map(|v| to_canonical_bytes(v).unwrap()).unwrap_or_default();
    let body = match &e.header.body {
        HeaderBody::Command(c) => {
            assert_eq!(c.determinism.as_str(), "D0", "{}", c.id);
            let of = |d: &fid_journal::OutputDigest| s(&format!("{:?} {}", d.entity, d.digest));
            Arr(c.outputs.iter().map(of).collect())
        }
        HeaderBody::HeadMove(m) => list(&[&m.from.to_string(), &m.to.to_string()]),
        other => panic!("{other:?}"),
    };
    ([bytes(Field::Args), bytes(Field::Events)].concat(), body)
}

fn shown((bytes, body): &(Vec<u8>, CValue)) -> String {
    format!("{} {body:?}", String::from_utf8_lossy(bytes))
}

/// Runs `step` again with the recorded inputs and returns what it committed.
fn again(step: &Step, record: &ReplayRecord, salts: &RecordedSalts) -> (VerifiedEntry, Result<(), Mismatch>) {
    let mut t = open(&step.before);
    let (envelope, verdict) = with_recorded(record, salts, || send(&mut t, &step.command, step.params.clone()));
    drop(t);
    assert_eq!(envelope.outcome, Outcome::Committed, "{}: {verdict:?} {envelope:?}", step.command);
    (entries(&step.before.join("p")).pop().unwrap(), verdict)
}

/// What the entries of `lab` lack, by command. Fails if a command without a gap cannot be
/// replayed exactly.
fn check(lab: &Lab) -> BTreeMap<String, BTreeSet<String>> {
    let project = lab.base.join("p");
    // The sources of the imports are gone: only the copies are left.
    fs::remove_dir_all(lab.base.join("in")).unwrap();
    let all = entries(&project);
    let states: Vec<_> = all.iter().filter(|e| !matches!(e.header.body, HeaderBody::SessionHeader(_))).collect();
    assert_eq!(states.len(), lab.steps.len());
    let mut gaps = BTreeMap::new();
    for (step, entry) in lab.steps.iter().zip(states) {
        let name = &step.command;
        let record = match &entry.header.body {
            HeaderBody::Command(c) => {
                assert_eq!(format!("{}@{}", c.id, c.major), *name);
                assert_eq!(entry.header.schema_version(), SCHEMA_V3, "{name}");
                record_of(entry)
            }
            // An undo or a redo moves the head: the two states are all there is to it.
            _ => ReplayRecord::default(),
        };
        if !record.is_complete() {
            gaps.insert(name.clone(), record.gaps.clone());
            continue;
        }
        restore_files(step, &record, &project);
        let (second, verdict) = again(step, &record, &entry.payload.recorded_salts());
        assert_eq!(verdict, Ok(()), "{name}");
        let (new, old) = (produced(&second), produced(entry));
        assert!(new == old, "{name}: the second run gives something else\n{}\n{}", shown(&new), shown(&old));
        if let HeaderBody::Command(_) = &entry.header.body {
            let redone = record_of(&second);
            assert!(redone.observations.is_empty(), "{name}: the second run read the host");
            assert_eq!((redone.decisions, redone.values), (record.decisions, record.values), "{name}");
        }
    }
    gaps
}

/// Runs a command whose result is one ID, whatever it is called, and returns that.
fn made(lab: &mut Lab, command: &str, params: &[(&str, CValue)]) -> String {
    match lab.run(command, params) {
        Obj(result) => match result.into_values().collect::<Vec<_>>().as_slice() {
            [Str(id)] => id.clone(),
            other => panic!("{command}: {other:?}"),
        },
        other => panic!("{command}: {other:?}"),
    }
}

fn stage(lab: &mut Lab, name: &str, run: &str) -> String {
    text_at(&lab.run("project.add_stage@1", &[("run", s(run)), ("label", s(name))]), &["stage"]).unwrap()
}

/// Containers, stages, groups, points, fits, constructions, branches, undo and redo.
#[test]
fn commands_on_the_project_tree_replay_from_their_entries() {
    let mut lab = Lab::new("replay-tree");
    let part = made(&mut lab, "project.create_part@1", &[("label", s("P"))]);
    let revision = made(&mut lab, "project.create_revision@1", &[("part", s(&part)), ("label", s("A"))]);
    let plan = made(&mut lab, "project.create_plan@1", &[("revision", s(&revision)), ("label", s("M"))]);
    let run =
        made(&mut lab, "project.create_run@1", &[("plan", s(&plan)), ("revision", s(&revision)), ("label", s("R"))]);
    let first = stage(&mut lab, "one", &run);
    stage(&mut lab, "two", &run);
    lab.run("project.set_active_stage@1", &[("stage", s(&first))]);
    let group = made(&mut lab, "project.create_group@1", &[("name", s("g"))]);
    lab.run("project.rename_element@1", &[("id", s(&group)), ("name", s("h"))]);
    lab.run("journal.undo@1", &[]);
    lab.run("journal.redo@1", &[]);
    let floor = lab.points("floor", &[[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.1, 0.1, 0.0], [0.0, 0.1, 0.0]]);
    let wall = lab.points("wall", &[[0.0, 0.0, 0.0], [0.0, 0.1, 0.0], [0.0, 0.1, 0.1], [0.0, 0.0, 0.1]]);
    let floor = lab.fit("plane", &floor);
    let wall = lab.fit("plane", &wall);
    lab.run("construct.intersect_elements@1", &[("inputs", list(&[&floor, &wall])), ("name", s("edge"))]);
    let head = entries(&lab.base.join("p")).last().unwrap().header.hash.to_string();
    lab.run("journal.create_branch@1", &[("name", s("trial")), ("from", s(&head))]);
    lab.run("view.save_view@1", &[("viewport", s("main")), ("name", s("V"))]);
    lab.run("view.set_viewports@1", &[("layout", s("quad"))]);
    assert_eq!(check(&lab), BTreeMap::new());
    fs::remove_dir_all(&lab.base).unwrap();
}

/// Alignments, reports and forms.
#[test]
fn alignment_and_report_commands_replay_from_their_entries() {
    let mut lab = Lab::new("replay-report");
    let frame = lab.run("align.create_frame@1", &[("mode", s("nested")), ("name", s("Fixture"))]);
    let frame = text_at(&frame, &["id"]).unwrap();
    lab.run("align.create_frame@1", &[("mode", s("nested")), ("name", s("Part")), ("parent_frame", s(&frame))]);
    let project = Store::open(&lab.base.join("p"), OpenMode::Read).unwrap().location().uuid().to_owned();
    let report = lab.run("report.create_report@1", &[("title", s("Part A")), ("project", s(&project))]);
    let report = s(&text_at(&report, &["report_id"]).unwrap());
    lab.run("report.set_style@1", &[("report", report), ("role", s("body")), ("size", s("9.5pt"))]);
    let ids = ["0190a3b2-0000-7000-8000-000000000012", "0190a3b2-0000-7000-8000-000000000014"];
    lab.run("report.create_ppap@1", &[("part_rev", s(ids[0])), ("drawing_rev", s(ids[1]))]);
    assert_eq!(check(&lab), BTreeMap::new());
    fs::remove_dir_all(&lab.base).unwrap();
}

/// Imports and exports, whose inputs are files.
#[test]
fn import_and_export_commands_replay_from_the_copies_of_their_files() {
    let mut lab = Lab::new("replay-files");
    lab.fixture("io/res/csv/in/cmm_export.csv", "measurements.csv");
    lab.fixture("io/res/csv/in/user_map.json", "map.json");
    lab.fixture("io/qif/json/cmd/ok.json", "data.json");
    lab.fixture("io/mesh/tmf/component.3mf", "component.3mf");
    lab.fixture("mig/templ/map/acme-form.xlsx", "blank.xlsx");
    lab.fixture("mig/templ/map/bindings.json", "bindings.json");
    lab.run(
        "import.results_csv@1",
        &[
            ("source", s("root:src/measurements.csv")),
            ("map", s("root:src/map.json")),
            ("source_software", s("Caliper")),
            ("source_version", s("1.5")),
            ("create_missing", Bool(true)),
        ],
    );
    lab.run("import.qif_json@1", &[("source", s("root:src/data.json"))]);
    let mesh = lab.run("import.mesh_3mf@1", &[("source", s("root:src/component.3mf"))]);
    drop(mesh);
    lab.run("export.results_aqdef@1", &[("stages", s("active")), ("target", s("root:work/out.dfq"))]);
    let saved = lab.run(
        "migrate.import_form@1",
        &[("name", s("qa")), ("form", s("root:src/blank.xlsx")), ("bindings", s("root:src/bindings.json"))],
    );
    drop(saved);
    let points = lab.points("p", &[[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.1, 0.05, 0.0], [0.0, 0.05, 0.0]]);
    let plane = lab.fit("plane", &points);
    lab.run(
        "export.cad_step@1",
        &[
            ("elements", list(&[&plane])),
            ("target", s("root:work/plane.step")),
            ("unit", s("mm")),
            ("frame", s("world")),
        ],
    );
    assert_eq!(check(&lab), BTreeMap::new());
    // The decision of each transcribed result is recorded, and only an import of results has any.
    let decisions: BTreeMap<String, usize> = entries(&lab.base.join("p"))
        .iter()
        .filter_map(|e| match &e.header.body {
            HeaderBody::Command(c) => Some((c.id.clone(), record_of(e).decisions.len())),
            _ => None,
        })
        .filter(|(_, n)| *n > 0)
        .collect();
    assert_eq!(decisions.keys().collect::<Vec<_>>(), ["import.results_csv"], "{decisions:?}");
    fs::remove_dir_all(&lab.base).unwrap();
}

/// The check above can fail: another recorded ID gives other events, and a missing or a surplus
/// observation is noticed.
#[test]
fn a_replay_with_other_observations_is_noticed() {
    let mut lab = Lab::new("replay-other");
    lab.run("project.create_group@1", &[("name", s("g"))]);
    let entry = entries(&lab.base.join("p")).pop().unwrap();
    let record = record_of(&entry);
    let step = &lab.steps[0];
    assert_eq!(record.observations.iter().map(ObservedInput::kind).collect::<Vec<_>>(), ["clock", "random_bits"]);

    let rerun = |record: &ReplayRecord| {
        copy_dir(&step.before, &lab.base.join("again"));
        let step = Step { command: step.command.clone(), params: step.params.clone(), before: lab.base.join("again") };
        let mut t = open(&step.before);
        let (envelope, verdict) =
            with_recorded(record, &entry.payload.recorded_salts(), || send(&mut t, &step.command, step.params.clone()));
        drop(t);
        let last = entries(&step.before.join("p")).pop();
        fs::remove_dir_all(&step.before).unwrap();
        (envelope.outcome, verdict, last)
    };
    let (outcome, verdict, last) = rerun(&record);
    assert_eq!((outcome, verdict), (Outcome::Committed, Ok(())));
    assert_eq!(produced(&last.unwrap()), produced(&entry));

    let mut other = record.clone();
    let ObservedInput::Inline { value: Obj(bits), .. } = &mut other.observations[1] else { panic!() };
    bits.insert("value".into(), s("0x1"));
    let (_, verdict, last) = rerun(&other);
    assert_eq!(verdict, Ok(()));
    assert_ne!(produced(&last.unwrap()), produced(&entry), "the ID is not taken from the record");

    let mut short = record.clone();
    short.observations.pop();
    let (outcome, verdict, last) = rerun(&short);
    assert_eq!(outcome, Outcome::Failed, "nothing is drawn in its place");
    assert_eq!(verdict, Err(Mismatch::Kind { asked: "random_bits", recorded: None }));
    assert!(last.is_none(), "and nothing is committed");

    let mut long = record.clone();
    long.observations.push(record.observations[0].clone());
    assert_eq!(rerun(&long).1, Err(Mismatch::Unread(1)));
    fs::remove_dir_all(&lab.base).unwrap();
}
