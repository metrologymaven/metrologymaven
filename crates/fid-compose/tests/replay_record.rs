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
#[path = "replay_record/overlay.rs"]
mod overlay;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue::{self, Arr, Bool, Num, Obj, Str};
use fid_canon::{digest_bytes, to_canonical_bytes};
use fid_compose::observe::{
    with_recorded, Mismatch, AUDITED, EXTERNAL_FILE, FILE_FACTS, JOURNAL_TAIL, OTHER_PROJECTS, REPLAYED, UNAUDITED,
};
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
    open_as(base, Who::Script)
}

/// Who sends a command.
#[derive(Clone, Copy, PartialEq)]
enum Who {
    Script,
    /// A person who has confirmed the session, which is an entry of its own.
    Human,
}

fn open_as(base: &Path, who: Who) -> Track {
    let root = |dir: PathBuf, id: &str, kind: &str| {
        obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))])
    };
    let roots = [root(base.to_path_buf(), "work", "export"), root(base.join("in"), "src", "import")];
    let session = if who == Who::Human { confirming_host() } else { plain_host() };
    let mut h = host(session, PortKind::Cli, Roots::from_value(&Arr(roots.to_vec())).unwrap());
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let mut transport = h.into_transport();
    if who == Who::Human {
        transport.confirm_human().unwrap();
    }
    tracker(transport)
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
    ReplayRecord::from_value(&entry.payload().values[&Field::Replay]).unwrap()
}

struct Step {
    command: String,
    params: CValue,
    /// The folder with the project as it was before the command.
    before: PathBuf,
    who: Who,
}

struct Lab {
    base: PathBuf,
    steps: Vec<Step>,
}

impl Lab {
    fn new(name: &str) -> Lab {
        let base = temp_dir(name);
        new_project(&base);
        for dir in ["in", "piweb"] {
            fs::create_dir(base.join(dir)).unwrap();
        }
        Lab { base, steps: Vec::new() }
    }

    /// Runs a command that commits, in a session of its own, and returns its result.
    fn run(&mut self, command: &str, params: &[(&str, CValue)]) -> CValue {
        self.step(command, params, Who::Script)
    }

    fn step(&mut self, command: &str, params: &[(&str, CValue)], who: Who) -> CValue {
        let before = self.base.join(format!("before-{:02}", self.steps.len()));
        copy_dir(&self.base.join("p"), &before.join("p"));
        for dir in ["in", "piweb"] {
            fs::create_dir(before.join(dir)).unwrap();
        }
        let envelope: Envelope = send(&mut open_as(&self.base, who), command, obj(params));
        assert_eq!(envelope.outcome, Outcome::Committed, "{command}: {envelope:?}");
        self.steps.push(Step { command: command.to_string(), params: obj(params), before, who });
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
        // A path of the machine, which only a person may give, names the same place in every copy.
        Some(Str(h)) if Path::new(h).is_absolute() => Some(PathBuf::from(h)),
        Some(Str(h)) => {
            let name = h.strip_prefix("root:src/").or_else(|| h.strip_prefix("root://src/"))?;
            Some(step.before.join("in").join(name))
        }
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
        fs::create_dir_all(name.parent().unwrap()).unwrap();
        fs::write(name, bytes).unwrap();
    }
}

/// The parts of an entry that a replay has to give again.
fn produced(e: &VerifiedEntry) -> (Vec<u8>, CValue) {
    let bytes = |f: Field| e.payload().values.get(&f).map(|v| to_canonical_bytes(v).unwrap()).unwrap_or_default();
    let body = match &e.header().body {
        HeaderBody::Command(c) => {
            // The seed of a D2 command is one of its arguments. A D1 command gives the same on one computer.
            assert!(matches!(c.determinism.as_str(), "D0" | "D1" | "D2"), "{} is {:?}", c.id, c.determinism);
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
    let mut t = open_as(&step.before, step.who);
    let (envelope, verdict) = with_recorded(record, salts, || send(&mut t, &step.command, step.params.clone()));
    drop(t);
    assert_eq!(envelope.outcome, Outcome::Committed, "{}: {verdict:?} {envelope:?}", step.command);
    (entries(&step.before.join("p")).pop().unwrap(), verdict)
}

/// What the command of `entry` recorded of the journal must be true.
fn check_tail(all: &[VerifiedEntry], entry: &VerifiedEntry, record: &ReplayRecord) {
    let state = |e: &&VerifiedEntry| matches!(e.header().body, HeaderBody::Command(_) | HeaderBody::HeadMove(_));
    let earlier = all.iter().take_while(|e| e.header().hash != entry.header().hash);
    let before = earlier.filter(state).last().map_or(CValue::Null, |e| s(&e.header().hash.to_string()));
    for read in record.observations.iter().filter(|o| o.kind() == JOURNAL_TAIL) {
        let ObservedInput::Inline { value, .. } = read else { panic!() };
        assert_eq!(*value, before, "{:?}", entry.header().body);
    }
}

/// What the entries of `lab` lack, by command. Fails if a command without a gap cannot be
/// replayed exactly.
fn check(lab: &Lab) -> BTreeMap<String, BTreeSet<String>> {
    let project = lab.base.join("p");
    // The sources of the imports are gone: only the copies are left.
    fs::remove_dir_all(lab.base.join("in")).unwrap();
    let all = entries(&project);
    let states: Vec<_> =
        all.iter().filter(|e| matches!(e.header().body, HeaderBody::Command(_) | HeaderBody::HeadMove(_))).collect();
    assert_eq!(states.len(), lab.steps.len());
    let mut gaps = BTreeMap::new();
    for (step, entry) in lab.steps.iter().zip(states) {
        let name = &step.command;
        let record = match &entry.header().body {
            HeaderBody::Command(c) => {
                assert_eq!(format!("{}@{}", c.id, c.major), *name);
                assert_eq!(entry.header().schema_version(), SCHEMA_V3, "{name}");
                record_of(entry)
            }
            // An undo or a redo moves the head: the two states are all there is to it.
            _ => ReplayRecord::default(),
        };
        if !record.is_complete() {
            gaps.insert(name.clone(), record.gaps.clone());
            continue;
        }
        check_tail(&all, entry, &record);
        overlay::follows_its_view(step, entry, &project);
        restore_files(step, &record, &project);
        let (second, verdict) = again(step, &record, &entry.payload().recorded_salts());
        assert_eq!(verdict, Ok(()), "{name}");
        let (new, old) = (produced(&second), produced(entry));
        assert!(new == old, "{name}: the second run gives something else\n{}\n{}", shown(&new), shown(&old));
        if let HeaderBody::Command(_) = &entry.header().body {
            let redone = record_of(&second);
            assert!(redone.observations.is_empty(), "{name}: the second run read the host");
            // Its own entry must not pass for one with every input.
            assert_eq!(redone.gaps, [REPLAYED.to_string()].into(), "{name}");
            assert_eq!((redone.decisions, redone.values), (record.decisions, record.values), "{name}");
        }
    }
    replayed_by_the_program(lab, &all, &gaps);
    gaps
}

/// The commands of these tests that `journal.replay_exact@1` never runs: they are W3 (D-107).
const NEVER_RUN: [&str; 1] = ["journal.protect_branch@1"];

/// `journal.replay_exact@1` says the same of the project: every entry but those of `gaps` is
/// identical, and the project is as it was.
fn replayed_by_the_program(lab: &Lab, all: &[VerifiedEntry], gaps: &BTreeMap<String, BTreeSet<String>>) {
    let roots = roots("work", "export", &lab.base);
    let mut h = host(plain_host(), PortKind::Cli, roots);
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Read).unwrap();
    let envelope = send(&mut tracker(h.into_transport()), "journal.replay_exact@1", obj(&[]));
    assert_eq!(envelope.outcome, Outcome::Computed, "{envelope:?}");
    let report = envelope.result.unwrap();
    let Obj(fields) = &report else { panic!() };
    let Arr(items) = &fields["entries"] else { panic!() };
    assert_eq!(items.len(), lab.steps.len());
    let (mut wrong, mut whole) = (Vec::new(), true);
    for (item, step) in items.iter().zip(&lab.steps) {
        assert_eq!(text_at(item, &["command"]).unwrap(), step.command);
        let refused = NEVER_RUN.contains(&step.command.as_str());
        let expected = if refused || gaps.contains_key(&step.command) { "NOT_REPLAYABLE" } else { "IDENTICAL" };
        whole &= expected == "IDENTICAL";
        if let Some(gaps) = gaps.get(&step.command) {
            let reason = text_at(item, &["reason"]).unwrap();
            assert!(gaps.iter().all(|gap| reason.contains(gap)), "{}: {reason}", step.command);
        }
        if text_at(item, &["outcome"]).unwrap() != expected {
            wrong.push(format!("{}: {:?}", step.command, text_at(item, &["reason"])));
        }
    }
    assert!(wrong.is_empty(), "{} of {}:\n{}", wrong.len(), items.len(), wrong.join("\n"));
    let note = lab.steps.iter().any(|s| s.who == Who::Human).then(|| fid_journal::replay::NOT_CHECKED.to_string());
    assert_eq!(text_at(&report, &["recorded_by", "note"]), note);
    let aggregate = if whole { "IDENTICAL" } else { "NOT_REPLAYABLE" };
    assert_eq!(text_at(&report, &["aggregate"]).unwrap(), aggregate);
    let after: Vec<_> = entries(&lab.base.join("p")).iter().map(|e| e.header().hash).collect();
    assert_eq!(after, all.iter().map(|e| e.header().hash).collect::<Vec<_>>());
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

/// The entity of this type that the last command, an import, made.
fn imported(lab: &Lab, kind: &str) -> CValue {
    fn find(v: &CValue, kind: &str) -> Option<CValue> {
        match v {
            Obj(o) if o.get("type") == Some(&s(kind)) && o.contains_key("id") => Some(o["id"].clone()),
            Obj(o) => o.values().find_map(|v| find(v, kind)),
            Arr(a) => a.iter().find_map(|v| find(v, kind)),
            _ => None,
        }
    }
    let last = entries(&lab.base.join("p")).pop().unwrap();
    find(&last.payload().values[&Field::Events], kind).unwrap()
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
    let head = entries(&lab.base.join("p")).last().unwrap().header().hash.to_string();
    lab.run("journal.create_branch@1", &[("name", s("trial")), ("from", s(&head))]);
    lab.run("view.save_view@1", &[("viewport", s("main")), ("name", s("V"))]);
    lab.run("view.set_viewports@1", &[("layout", s("quad"))]);
    let main = || ("viewport", s("main"));
    lab.run("view.set_visibility@1", &[main(), ("op", s("isolate")), ("entities", list(&[&floor]))]);
    lab.run("view.set_transparency@1", &[main(), ("entities", list(&[&floor])), ("opacity", s("0.4"))]);
    let plane = [("shape", s("plane")), ("point", s("0,0,0")), ("normal", s("0,0,1"))];
    lab.run("view.set_clip@1", &[&[main(), ("op", s("add"))], &plane[..]].concat());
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

/// The meshes, point clouds and CAD bodies: what a file held is read again from its copy in the project, and
/// later commands of the replay find the geometry that the replayed import stored.
#[test]
fn geometry_files_replay_from_their_copies() {
    let mut lab = Lab::new("replay-geometry");
    let clouds = ["ascii/nominal_10.csv", "e57/read/two_scans.e57", "las/cmd/small_mm.las", "ptx/two_scans.ptx"];
    for path in clouds {
        lab.fixture(&format!("io/cloud/{path}"), path.rsplit('/').next().unwrap());
    }
    lab.fixture("io/cad/step/cmd/block.stp", "block.stp");
    let corner = "v 0 0 0\nv 10 0 0\nv 0 10 0\nv 0 0 10\nf 1 3 2\nf 1 2 4\nf 1 4 3\nf 2 3 4\n";
    fs::write(lab.base.join("in/corner.obj"), corner).unwrap();
    let source = |name: &str| ("source", s(&format!("root:src/{name}")));
    let to = |name: &str| ("target", s(&format!("root:work/{name}")));
    let mm = ("unit", s("mm"));
    let options = ("options", obj(&[("role", s("nominal")), ("map", s("label=id,x=x,y=y,z=z"))]));

    lab.run("import.mesh_obj@1", &[source("corner.obj"), mm.clone()]);
    let mesh = imported(&lab, "geo.mesh");
    lab.run("export.mesh_stl@1", &[("source", mesh.clone()), to("corner.stl")]);
    lab.run("export.mesh_ply@1", &[("source", mesh.clone()), to("corner.ply")]);
    lab.run("export.mesh_obj@1", &[("source", mesh), to("again.obj")]);
    for name in ["corner.stl", "corner.ply"] {
        fs::copy(lab.base.join(name), lab.base.join("in").join(name)).unwrap();
    }
    lab.run("import.mesh_stl@1", &[source("corner.stl"), mm.clone()]);
    lab.run("import.mesh_ply@1", &[source("corner.ply"), mm.clone()]);
    lab.run("import.cloud_ascii@1", &[source("nominal_10.csv"), mm.clone(), options]);
    let cloud = imported(&lab, "geo.point_set");
    lab.run("export.cloud_ascii@1", &[("source", cloud.clone()), to("points.csv")]);
    lab.run("export.cloud_e57@1", &[("source", Arr(vec![cloud.clone()])), to("points.e57")]);
    lab.run("export.cloud_las@1", &[("source", cloud), to("points.las")]);
    lab.run("import.cloud_e57@1", &[source("two_scans.e57")]);
    lab.run("import.cloud_ptx@1", &[source("two_scans.ptx"), mm.clone()]);
    lab.run("import.cloud_las@1", &[source("small_mm.las")]);
    lab.run("import.cad_step@1", &[source("block.stp")]);
    // The same file in another unit is another part.
    lab.run("import.file@1", &[source("corner.obj"), ("unit", s("in"))]);
    assert_eq!(check(&lab), BTreeMap::new());
    fs::remove_dir_all(&lab.base).unwrap();
}

/// A scan above the bound is imported and used, and its replay says that the file is not there.
#[test]
fn a_scan_over_the_bound_is_not_replayable() {
    let mut lab = Lab::new("replay-large-scan");
    let count = 180_000_u32;
    let mut stl = vec![0_u8; 80];
    stl.extend(count.to_le_bytes());
    for i in 0..count {
        let (x, y) = ((i % 600) as f32, (i / 600) as f32);
        for v in [0.0, 0.0, 1.0, x, y, 0.0, x + 1.0, y, 0.0, x, y + 1.0, 0.0_f32] {
            stl.extend(v.to_le_bytes());
        }
        stl.extend([0, 0]);
    }
    assert!(stl.len() > 8 << 20);
    fs::write(lab.base.join("in/large.stl"), stl).unwrap();
    lab.run("import.mesh_stl@1", &[("source", s("root:src/large.stl")), ("unit", s("mm"))]);
    let record = record_of(&entries(&lab.base.join("p")).pop().unwrap());
    assert!(record.blobs().is_empty());
    let gap = BTreeSet::from(["external_file.size".to_string()]);
    assert_eq!(check(&lab), [("import.mesh_stl@1".to_string(), gap)].into());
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
        .filter_map(|e| match &e.header().body {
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
        let step = Step {
            command: step.command.clone(),
            params: step.params.clone(),
            before: lab.base.join("again"),
            who: Who::Script,
        };
        let mut t = open(&step.before);
        let (envelope, verdict) = with_recorded(record, &entry.payload().recorded_salts(), || {
            send(&mut t, &step.command, step.params.clone())
        });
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

/// Collections, views, visibility, the order of stages and the policy of a branch.
#[test]
fn commands_on_collections_and_views_replay_from_their_entries() {
    let mut lab = Lab::new("replay-views");
    let id = |v: CValue, key: &str| s(&text_at(&v, &[key]).unwrap());
    let part = made(&mut lab, "project.create_part@1", &[("label", s("P"))]);
    let revision = made(&mut lab, "project.create_revision@1", &[("part", s(&part)), ("label", s("A"))]);
    let plan = made(&mut lab, "project.create_plan@1", &[("revision", s(&revision))]);
    let run = made(&mut lab, "project.create_run@1", &[("plan", s(&plan)), ("revision", s(&revision))]);
    let (one, two, three) = (stage(&mut lab, "1", &run), stage(&mut lab, "2", &run), stage(&mut lab, "3", &run));
    lab.run("project.set_active_stage@1", &[("stage", s(&one))]);
    lab.run("project.remove_stage@1", &[("stage", s(&two))]);
    lab.run("project.reorder_stages@1", &[("run", s(&run)), ("order", list(&[&three, &one]))]);
    lab.run("geo.create_group@1", &[("name", s("g"))]);
    lab.run("geo.rename_group@1", &[("group", s("g")), ("name", s("h"))]);
    lab.run("geo.delete_group@1", &[("group", s("h"))]);
    lab.run("geo.create_layer@1", &[("name", s("a"))]);
    lab.run("geo.rename_layer@1", &[("layer", s("a")), ("name", s("b"))]);
    lab.run("geo.hide_layer@1", &[("layer", s("b"))]);
    lab.run("geo.show_layer@1", &[("layer", s("b"))]);
    lab.run("geo.delete_layer@1", &[("layer", s("b"))]);
    let view = id(lab.run("view.save_view@1", &[("viewport", s("main")), ("name", s("V"))]), "view_id");
    lab.run("view.rename_view@1", &[("view_id", view.clone()), ("name", s("W"))]);
    lab.run("view.restore_view@1", &[("view_id", view.clone())]);
    lab.run("view.delete_view@1", &[("view_id", view)]);
    let group = made(&mut lab, "project.create_group@1", &[("name", s("G"))]);
    let points = lab.points("p", &[[0.0, 0.0, 0.0]]);
    lab.run("project.move_element@1", &[("ids", list(&[&points])), ("to", s(&group))]);
    lab.run("project.set_visibility@1", &[("ids", list(&[&points])), ("visible", Bool(false))]);
    assert_eq!(check(&lab), BTreeMap::new());
    fs::remove_dir_all(&lab.base).unwrap();
}

/// Reports, their templates and styles.
#[test]
fn commands_on_reports_replay_from_their_entries() {
    let mut lab = Lab::new("replay-layout");
    let id = |v: CValue, key: &str| s(&text_at(&v, &[key]).unwrap());
    let project = Store::open(&lab.base.join("p"), OpenMode::Read).unwrap().location().uuid().to_owned();
    let report = id(lab.run("report.create_report@1", &[("title", s("A")), ("project", s(&project))]), "report_id");
    let page = id(lab.run("report.add_page@1", &[("report", report.clone())]), "page_id");
    let text = obj(&[
        ("schema", s("text_block@1")),
        (
            "runs",
            Arr(vec![obj(&[("kind", s("literal")), ("text", obj(&[("text", s("hi")), ("untrusted", Bool(true))]))])]),
        ),
    ]);
    let place = [("report", report.clone()), ("page", page.clone()), ("kind", s("text")), ("payload", text)];
    let block = id(lab.run("report.add_block@1", &place), "block_id");
    let sizes = [("role", s("body")), ("size", s("9pt"))];
    let styled = [&[("block", block.clone()), ("report", report.clone())], &sizes[..]].concat();
    lab.run("report.set_block_style@1", &styled);
    let template = s("0190a3b2-0000-7000-8000-000000000021");
    lab.run("report.save_template@1", &[("template", template.clone()), ("from_report", report.clone())]);
    lab.run("report.save_style@1", &[("report", report.clone()), ("template", template.clone()), ("name", s("S"))]);
    lab.run("report.apply_template@1", &[("template", template), ("title", s("B"))]);
    let plain = fid_report::style::defaults::built_in().unwrap().encode().unwrap();
    let plain = fid_canon::parse(plain.as_bytes()).unwrap();
    lab.run("report.apply_style@1", &[("report", report.clone()), ("style", plain)]);
    // Each writes a file into a folder that the parameters name apart from it.
    let file = |name: &str| [("resolved", report.clone()), ("root", s("root:work")), ("name", s(name))];
    lab.run("report.export_pdf@1", &file("a.pdf"));
    lab.run("report.export_html@1", &file("a.html"));
    let tables = [("resolved", report.clone()), ("root", s("root:work")), ("base", s("a"))];
    lab.run("report.export_csv@1", &tables);
    lab.run("report.export_spreadsheet@1", &file("a.xlsx"));
    // A file that is there with its name composed in another way, as after a copy from a Mac.
    fs::write(lab.base.join("Pru\u{308}f.pdf"), b"old").unwrap();
    let over = [&file("Pr\u{fc}f.pdf")[..], &[("overwrite", CValue::Bool(true))]].concat();
    lab.run("report.export_pdf@1", &over);
    lab.run("report.remove_block@1", &[("report", report.clone()), ("block", block)]);
    lab.run("report.remove_page@1", &[("report", report), ("page", page)]);
    assert_eq!(check(&lab), BTreeMap::new());
    fs::remove_dir_all(&lab.base).unwrap();
}

/// Fits and constructions, all with a drawn ID and nothing else from outside.
#[test]
fn fits_and_constructions_replay_from_their_entries() {
    let mut lab = Lab::new("replay-construct");
    let l = &mut lab;
    let element = |v: CValue| text_at(&v, &["element"]).unwrap();
    fn named<'a>(inputs: &[&str], more: &[(&'a str, CValue)]) -> Vec<(&'a str, CValue)> {
        [&[("inputs", list(inputs)), ("name", s("c"))], more].concat()
    }
    let square = [[0.0, 0.0, 0.0], [0.1, 0.0, 0.0], [0.1, 0.1, 0.0], [0.0, 0.1, 0.0]];
    let square = l.points("square", &square);
    let ramp = l.points("ramp", &[[0.02, 0.0, 0.0], [0.02, 0.1, 0.0], [-0.01, 0.1, 0.04], [-0.01, 0.0, 0.04]]);
    let ball = l.points(
        "ball",
        &[
            [0.01, 0.05, 0.0],
            [0.03, 0.05, 0.0],
            [0.02, 0.04, 0.0],
            [0.02, 0.06, 0.0],
            [0.02, 0.05, -0.01],
            [0.02, 0.05, 0.01],
        ],
    );
    let up = ("plane_normal", nums(&[0.0, 0.0, 1.0]));
    let of = |points: &str| vec![("element", s(points)), ("name", s("f"))];
    let floor = element(l.run("fit.ls_plane@1", &of(&square)));
    let ramp = element(l.run("fit.ls_plane@1", &of(&ramp)));
    let point = element(l.run("fit.ls_point@1", &of(&ball)));
    let line = l.points("line", &[[0.0, 0.0, 0.0], [0.05, 0.0, 0.0], [0.1, 0.0, 0.0]]);
    l.run("fit.ls_line3@1", &of(&line));
    l.run("fit.ls_line2@1", &[&of(&line)[..], std::slice::from_ref(&up)].concat());
    l.run("fit.ls_circle2@1", &[&of(&square)[..], &[up]].concat());
    let ring = element(l.run("fit.ls_circle3@1", &of(&square)));
    let ball = element(l.run("fit.ls_sphere@1", &of(&ball)));
    let num = Num;

    l.run("construct.bisect_elements@1", &named(&[&floor, &ramp], &[("branch", s("acute"))]));
    l.run("construct.midpoint_elements@1", &named(&[&point, &ring], &[]));
    let away = [("distance", num(0.005)), ("toward", nums(&[0.0, 0.0, 1.0]))];
    let higher = element(l.run("construct.offset_element@1", &named(&[&floor], &away)));
    l.run("construct.symmetry_elements@1", &named(&[&floor, &higher], &[]));
    l.run("construct.project_element@1", &named(&[&point, &higher], &[]));
    let by = |variant: &str| ("variant", s(variant));
    l.run(
        "construct.relate_elements@1",
        &named(&[&point, &higher], &[by("point_plane"), ("toward", nums(&[0.0, 0.0, 1.0]))]),
    );
    let at = |l: &mut Lab, x: f64, y: f64, z: f64| {
        let place = [by("coords"), ("x", num(x)), ("y", num(y)), ("z", num(z))];
        element(l.run("construct.build_point@1", &named(&[], &place)))
    };
    let here = at(l, 0.01, 0.02, 0.0);
    let there = at(l, 0.04, 0.02, 0.0);
    let above = at(l, 0.01, 0.02, 0.05);
    let aside = at(l, 0.01, 0.07, 0.0);
    l.run("construct.fit_centres@1", &named(&[&here, &there, &aside], &[("primitive", s("circle3"))]));
    let axis = element(l.run("construct.build_line@1", &named(&[&floor, &here], &[by("normal_through")])));
    let y = element(l.run("construct.build_line@1", &named(&[&here, &aside], &[by("two_points")])));
    let hole = |l: &mut Lab, centre: &str, r: f64| {
        let size = [by("centre_axis_radius"), ("radius", num(r))];
        element(l.run("construct.build_circle@1", &named(&[centre, &axis], &size)))
    };
    let (one, two) = (hole(l, &here, 0.004), hole(l, &there, 0.004));
    let (same, half) = (hole(l, &above, 0.004), hole(l, &above, 0.002));
    l.run("construct.build_plane@1", &named(&[&axis, &there], &[by("line_point")]));
    l.run("construct.build_sphere@1", &named(&[&here], &[by("centre_radius"), ("radius", num(0.001))]));
    l.run("construct.build_slot@1", &named(&[&one, &two], &[by("two_circles")]));
    l.run("construct.build_cylinder@1", &named(&[&one, &same], &[by("two_circles")]));
    l.run("construct.build_cone@1", &named(&[&one, &half], &[by("two_circles")]));
    let sizes = [by("centre_dir_sizes"), ("length", num(0.04)), ("width", num(0.01))];
    l.run("construct.build_rectangle@1", &named(&[&here, &floor, &y], &sizes));
    let _ = ball;
    assert_eq!(check(&lab), BTreeMap::new());
    fs::remove_dir_all(&lab.base).unwrap();
}

/// Every way to align, with what is done to an alignment afterwards. The scans lie a little beside their
/// place.
#[test]
fn alignments_replay_from_their_entries() {
    type P3 = [f64; 3];
    let mut lab = Lab::new("replay-align");
    lab.fixture("aln/bfit/icp/wedge.3mf", "wedge.3mf");
    let l = &mut lab;
    // A turn of 0.02 rad about z and a shift.
    let moved = |p: P3| {
        let (s, c) = 0.02_f64.sin_cos();
        [c * p[0] - s * p[1] + 0.001, s * p[0] + c * p[1] - 0.0005, p[2] + 0.0008]
    };
    let wedge = s(&made_by_import(l, "root:src/wedge.3mf"));
    // The wedge of the file, in millimetres, and points inside of each of its triangles.
    let corners: [P3; 8] = [
        [0., 0., 0.],
        [120., 0., 0.],
        [120., 70., 0.],
        [0., 70., 0.],
        [0., 0., 30.],
        [120., 0., 45.],
        [110., 65., 60.],
        [5., 70., 38.],
    ]
    .map(|p: P3| p.map(|x| x * 1e-3));
    let faces: [[usize; 3]; 12] = [
        [0, 2, 1],
        [0, 3, 2],
        [4, 5, 6],
        [4, 6, 7],
        [0, 1, 5],
        [0, 5, 4],
        [1, 2, 6],
        [1, 6, 5],
        [2, 3, 7],
        [2, 7, 6],
        [3, 0, 4],
        [3, 4, 7],
    ];
    let mut scan = Vec::new();
    for [a, b, c] in faces.map(|f| f.map(|i| corners[i])) {
        for (u, v) in (1..6).flat_map(|i| (1..=(6 - i)).map(move |j| (f64::from(i) / 7.0, f64::from(j) / 7.0))) {
            scan.push(moved(std::array::from_fn(|k| a[k] + u * (b[k] - a[k]) + v * (c[k] - a[k]))));
        }
    }
    let scan = l.points("scan", &scan);
    let id = |v: &CValue| text_at(v, &["alignment"]).unwrap();
    let pair = |i: usize| obj(&[("measured", nums(&moved(corners[i]))), ("reference", nums(&corners[i]))]);
    let pairs = || ("pairs", Arr([0, 1, 2, 6].map(pair).to_vec()));
    let rough = id(&l.run("align.run_pick_pairs@1", &[pairs(), ("preset", s("quick"))]));
    l.run("align.run_point_pairs@1", &[pairs()]);
    let near = [("measured", s(&scan)), ("reference", wedge)];
    l.run("align.run_prealign@1", &[&near[..], &[("seed", Num(1.0))]].concat());
    let fit = [&near[..], &[("metric", s("point_to_plane")), ("parent", s(&rough))]].concat();
    let fine = id(&l.run("align.run_bestfit@1", &fit));

    // Features, each nominal and as it was measured.
    let face = |o: P3, u: P3, v: P3| -> Vec<P3> {
        [(0.1, 0.1), (0.9, 0.1), (0.9, 0.8), (0.1, 0.9), (0.4, 0.6)]
            .map(|(a, b)| std::array::from_fn(|k| o[k] + a * u[k] + b * v[k]))
            .to_vec()
    };
    let (x, y, z) = ([0.1, 0., 0.], [0., 0.06, 0.], [0., 0., 0.04]);
    let sides = [("top", face(z, x, y)), ("front", face([0.; 3], x, z)), ("side", face([0.; 3], y, z))];
    for (name, points) in &sides {
        for (what, points) in [("nominal", points.clone()), ("actual", points.iter().map(|p| moved(*p)).collect())] {
            let points = l.points(&format!("{name} {what} points"), &points);
            l.run("fit.ls_plane@1", &[("element", s(&points)), ("name", s(&format!("{name} {what}")))]);
        }
    }
    let both = |i: usize| {
        let name = sides[i].0;
        vec![("measured", s(&format!("{name} actual"))), ("nominal", s(&format!("{name} nominal")))]
    };
    let features = Arr((0..3).map(|i| obj(&both(i))).collect());
    l.run("align.run_bestfit_features@1", &[("pairs", features)]);
    let level = |i: usize| obj(&[both(i), vec![("priority", Num(1.0 + i as f64))]].concat());
    l.run("align.run_elements@1", &[("pairs", Arr((0..3).map(level).collect())), ("unconstrained", s("reject"))]);
    let end = l.points("end", &[moved([0., 0.03, 0.01])]);
    let three = [("primary", s("top actual")), ("secondary", s("front actual")), ("tertiary", s(&end))];
    let classic = id(&l.run("align.run_321@1", &three));

    let body = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/aln/rps/body-rps6/body.json");
    let Obj(body) = fid_canon::parse(&fs::read(body).unwrap()).unwrap() else { panic!() };
    l.run("align.run_rps@1", &[("mode", s("exact")), ("points", body["exact"].clone())]);
    let matrix = ["1", "0", "0", "250", "0", "1", "0", "0", "0", "0", "1", "-40", "0", "0", "0", "1"];
    let known = [
        ("form", s("matrix4")),
        ("order", s("row_major")),
        ("length_unit", s("mm")),
        ("direction", s("data_to_reference")),
        ("matrix", list(&matrix)),
    ];
    let known = id(&l.run("align.set_matrix@1", &known));
    l.run("align.save_alignment@1", &[("alignment", s(&classic)), ("name", s("block321"))]);
    l.run("align.set_parent@1", &[("alignment", s(&classic)), ("parent", s(&known))]);
    l.run("align.set_active@1", &[("alignment", s(&fine))]);
    l.run("align.recall_alignment@1", &[("name", s("block321"))]);
    let unused = id(&l.run("align.run_321@1", &three));
    l.run("align.delete_alignment@1", &[("alignment", s(&unused))]);
    let shown = send(&mut open(&l.base), "align.get_alignment@1", obj(&[("id", s(&fine))])).result.unwrap();
    let digest = text_at(&shown, &["digest"]).unwrap();
    l.run("align.adopt_alignment@1", &[("alignment", s(&fine)), ("expected_digest", s(&digest))]);
    assert_eq!(check(&lab), BTreeMap::new());
    fs::remove_dir_all(&lab.base).unwrap();
}

/// What a host gives a composition is in no entry, so every command that could read it says so, and a
/// program without it calls none of them different.
#[test]
fn what_a_host_supplies_is_a_gap() {
    let base = temp_dir("replay-host-inputs");
    new_project(&base);
    let mut alignments = fid_align::workspace::Workspace::default();
    let frame = "017f22e2-79b0-7cc3-98c4-dc0c0c07398f";
    let params = [("mode", s("nested")), ("name", s("Fixture of the host"))];
    let id = fid_project::Uuid::parse(frame).unwrap();
    alignments.execute("align.create_frame@1", Some(id), &obj(&params)).unwrap();
    let inputs = fid_compose::inspection::Inputs { alignments, ..Default::default() };
    let program = fid_compose::Composition::workspace().unwrap().with_inspection(inputs);
    let roots = || roots("work", "export", &base);
    let mut h = fid_compose::InProcessHost::with_host(plain_host(), PortKind::Cli, roots(), program).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let child = [("mode", s("nested")), ("name", s("Child")), ("parent_frame", s(frame))];
    let made = send(&mut tracker(h.into_transport()), "align.create_frame@1", obj(&child));
    assert_eq!(made.outcome, Outcome::Committed, "{made:?}");
    let all = entries(&base.join("p"));
    assert!(record_of(all.last().unwrap()).gaps.contains(fid_compose::observe::HOST_INPUTS));

    let mut h = host(plain_host(), PortKind::Cli, roots());
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Read).unwrap();
    let report = send(&mut tracker(h.into_transport()), "journal.replay_exact@1", obj(&[])).result.unwrap();
    assert_eq!(text_at(&report, &["aggregate"]).unwrap(), "NOT_REPLAYABLE", "{report:?}");
    assert_eq!(text_at(&report, &["counts", "divergent"]).unwrap(), "0", "{report:?}");
    fs::remove_dir_all(&base).unwrap();
}

/// An uncertainty, rules and their adoption. The IDs of the bindings are drawn.
#[test]
fn decisions_replay_from_their_entries() {
    let mut lab = Lab::new("replay-decide");
    let (map, csv) = (
        r#"{"schema":"colmap@1","id":"example.results","version":"1.0.0","layout":"long",
"dialect":{"delimiter":"semicolon","decimal_mark":",","header":true,"quote":"rfc4180","encoding":"utf-8","line_ending":"lf"},
"columns":[{"field":"characteristic_id","header":"characteristic_id","required":true},
{"field":"actual","header":"actual","required":true},{"field":"unit","header":"unit","required":true},
{"field":"lower_limit","header":"lsl","required":false},{"field":"upper_limit","header":"usl","required":false},
{"field":"status","header":"status","required":false}]}"#,
        "characteristic_id;actual;unit;lsl;usl;status\nC01;10,004;mm;9,99;10,01;OK\n",
    );
    fs::write(lab.base.join("in/map.json"), map).unwrap();
    fs::write(lab.base.join("in/results.csv"), csv).unwrap();
    let l = &mut lab;
    let rule = || ("rule", s("dr:guard-band(r=1)@1"));
    let part = text_at(&l.run("project.create_part@1", &[("label", s("P"))]), &["part"]).unwrap();
    let revision = [("part", s(&part)), ("label", s("A"))];
    let revision = text_at(&l.run("project.create_revision@1", &revision), &["revision"]).unwrap();
    let plan = text_at(&l.run("project.create_plan@1", &[("revision", s(&revision))]), &["plan"]).unwrap();
    let run = [("plan", s(&plan)), ("revision", s(&revision))];
    let run = text_at(&l.run("project.create_run@1", &run), &["run"]).unwrap();
    let stage = text_at(&l.run("project.add_stage@1", &[("run", s(&run)), ("label", s("S"))]), &["stage"]).unwrap();
    l.run("project.set_active_stage@1", &[("stage", s(&stage))]);
    l.run("decide.bind_rule@1", &[("plan_default", Bool(true)), rule()]);
    l.run(
        "import.results_csv@1",
        &[
            ("source", s("root:src/results.csv")),
            ("map", s("root:src/map.json")),
            ("source_software", s("Other CMM")),
            ("source_version", s("1")),
            ("create_missing", Bool(true)),
        ],
    );
    let declared = [("char", s("C01")), ("U", s("0.004")), ("unit", s("mm")), ("source", s("cert 123"))];
    l.run("unc.declare_uncertainty@1", &declared);
    l.step("unc.declare_uncertainty@1", &declared, Who::Human);
    let changed = [("chars", list(&["C01"])), ("rule", s("dr:simple-acceptance@1")), ("reason", s("nightly"))];
    let Obj(changed) = l.run("decide.change_rule@1", &changed) else { panic!() };
    let Arr(bindings) = &changed["bindings"] else { panic!() };
    let binding = text_at(&bindings[0], &["binding"]).unwrap();
    l.run("decide.adopt_rule@1", &[("binding", s(&binding))]);
    assert_eq!(check(&lab), BTreeMap::new());
    fs::remove_dir_all(&lab.base).unwrap();
}

/// A ring of 24 points about `(0.03, -0.02)` with three lobes of 10 um.
fn lobes(z: f64) -> Vec<[f64; 3]> {
    (0..24)
        .map(|i| {
            let a = std::f64::consts::TAU * f64::from(i) / 24.0;
            let r = 0.01 + 1e-5 * (3.0 * a).cos();
            [0.03 + r * a.cos(), -0.02 + r * a.sin(), z]
        })
        .collect()
}

/// The other fits: minimum zones, envelopes, contacting features, the shapes with an edge, and a fit
/// without its outliers. The searches among them start from a seed that their entry has.
#[test]
fn zones_envelopes_and_contacts_replay_from_their_entries() {
    let mut lab = Lab::new("replay-zones");
    let l = &mut lab;
    let shaft: Vec<[f64; 3]> = (0..4).flat_map(|k| lobes(0.01 * f64::from(k))).collect();
    let cone: Vec<[f64; 3]> = shaft
        .iter()
        .map(|p| {
            let f = 1.0 - 10.0 * p[2];
            [0.03 + (p[0] - 0.03) * f, -0.02 + (p[1] + 0.02) * f, p[2]]
        })
        .collect();
    let oval: Vec<[f64; 3]> = lobes(0.0).iter().map(|p| [p[0], 0.5 * p[1], 0.0]).collect();
    let ball: Vec<[f64; 3]> = (0..60)
        .map(|i| {
            let (h, a) = (-0.95 + 1.9 * f64::from(i) / 59.0, f64::from(i) * 2.399_963);
            let (r, w) = (0.01 + 1e-5 * (5.0 * a).sin(), (1.0_f64 - h * h).sqrt());
            [r * w * a.cos(), r * w * a.sin(), r * h]
        })
        .collect();
    let wave = |i: i32| 1e-5 * (f64::from(i) * 1.7).sin();
    let edge: Vec<[f64; 3]> = (0..12).map(|i| [0.01 * f64::from(i), wave(i), 0.0]).collect();
    let face: Vec<[f64; 3]> = (0..25).map(|i| [0.01 * f64::from(i % 5), 0.01 * f64::from(i / 5), wave(i)]).collect();
    let mut frame = Vec::new();
    for i in 0..8 {
        let t = 0.005 + 0.0043 * f64::from(i);
        frame.extend([[t, 0.0, 0.0], [t, 0.03, 0.0]]);
        let t = 0.75 * t;
        frame.extend([[0.0, t, 0.0], [0.04, t, 0.0]]);
    }
    let mut slot = Vec::new();
    for i in 0..9 {
        let (t, a) = (0.0025 * f64::from(i), std::f64::consts::PI * (f64::from(i) / 8.0 - 0.5));
        slot.extend([[t, 0.005, 0.0], [t, -0.005, 0.0]]);
        slot.extend([[0.02 + 0.005 * a.cos(), 0.005 * a.sin(), 0.0], [-0.005 * a.cos(), 0.005 * a.sin(), 0.0]]);
    }
    let [section, shaft, cone, oval, ball, edge, face, frame, slot] =
        [&lobes(0.004), &shaft, &cone, &oval, &ball, &edge, &face, &frame, &slot]
            .map(|points| l.points("points", points));
    fn of<'a>(points: &str, more: &[(&'a str, CValue)]) -> Vec<(&'a str, CValue)> {
        [&[("element", s(points)), ("name", s("f"))], more].concat()
    }
    let up = || ("plane_normal", nums(&[0.0, 0.0, 1.0]));
    let trust = || ("tr_fraction", Num(0.25));
    let along = || ("direction", nums(&[0.0, 0.0, 1.0]));
    l.run("fit.ls_cylinder@1", &of(&shaft, &[]));
    l.run("fit.ls_cone@1", &of(&cone, &[]));
    l.run("fit.ls_ellipse@1", &of(&oval, &[up()]));
    l.run("fit.ls_slot@1", &of(&slot, &[up()]));
    l.run("fit.ls_rectangle@1", &of(&frame, &[up(), ("corner", s("sharp"))]));
    l.run("fit.mz_line2@1", &of(&edge, &[up()]));
    l.run("fit.mz_line3@1", &of(&edge, &[]));
    l.run("fit.mz_plane@1", &of(&face, &[]));
    l.run("fit.mz_circle2@1", &of(&section, &[up()]));
    l.run("fit.mz_sphere@1", &of(&ball, &[]));
    l.run("fit.mz_cylinder@1", &of(&shaft, &[]));
    l.run("fit.mc_circle2@1", &of(&section, &[up()]));
    l.run("fit.mc_sphere@1", &of(&ball, &[]));
    l.run("fit.mc_cylinder@1", &of(&shaft, &[]));
    l.run("fit.mi_circle2@1", &of(&section, &[up(), trust()]));
    l.run("fit.mi_sphere@1", &of(&ball, &[trust()]));
    l.run("fit.mi_cylinder@1", &of(&shaft, &[trust()]));
    let outward = |v: [f64; 3]| ("outward", nums(&v));
    let least = || ("variant", s("constrained_l2"));
    l.run("fit.tan_plane@1", &of(&face, &[outward([0.0, 0.0, 1.0]), least()]));
    l.run("fit.tan_line2@1", &of(&edge, &[up(), outward([0.0, 1.0, 0.0]), least()]));
    l.run("fit.tan_cylinder@1", &of(&shaft, &[along(), ("side", s("outer")), least()]));
    let cut = [("fit", s("fit.plane.ls")), ("max_iterations", Num(3.0)), ("k", Num(2.5)), ("policy", s("nsigma"))];
    l.run("fit.reject_outliers@1", &of(&face, &cut));
    assert_eq!(check(&lab), BTreeMap::new());
    fs::remove_dir_all(&lab.base).unwrap();
}

/// Clouds, the meshes made of them, and a comparison with its colours.
#[test]
fn commands_on_clouds_and_meshes_replay_from_their_entries() {
    let mut lab = Lab::new("replay-scan");
    let l = &mut lab;
    let first = |v: CValue| match v {
        Obj(o) => match &o["outputs"] {
            Arr(a) => s(&text_at(&a[0], &["element"]).unwrap()),
            _ => panic!(),
        },
        _ => panic!(),
    };
    let grid = |shift: f64| -> Vec<[f64; 3]> {
        let at = |i: i32| (f64::from(i % 12) * 0.001, f64::from(i / 12) * 0.001);
        (0..144).map(at).map(|(x, y)| [x, y, shift + 20.0 * x * x + 10.0 * y * y * y / 0.01]).collect()
    };
    let cloud = s(&l.points("one", &grid(0.0)));
    let others = [s(&l.points("two", &grid(0.0001))), s(&l.points("three", &grid(0.0002)))];
    let of = ("cloud", cloud.clone());
    let n = Num;
    let filter = [of.clone(), ("method", s("statistical")), ("k", n(8.0)), ("multiplier", n(2.0))];
    l.run("cloud.remove_outliers@1", &filter);
    l.run("cloud.subsample_grid@1", &[of.clone(), ("spacing", n(0.002))]);
    l.run("cloud.subsample_count@1", &[of.clone(), ("target", n(32.0))]);
    l.run("cloud.subsample_random@1", &[of.clone(), ("seed", n(7.0)), ("target", n(32.0))]);
    l.run("cloud.subsample_curvature@1", &[of.clone(), ("min_spacing", n(0.001)), ("max_spacing", n(0.004))]);
    let chunks = [("element", cloud.clone()), ("to", s("chunked")), ("max_chunk_points", n(32.0))];
    l.run("geo.convert_chunks@1", &chunks);
    let mut scans = vec![cloud.clone()];
    for other in &others {
        let estimated = l.run("cloud.estimate_normals@1", &[("cloud", other.clone()), ("k", n(8.0))]);
        scans.push(first(estimated));
    }
    let normals = first(l.run("cloud.estimate_normals@1", &[of.clone(), ("k", n(8.0))]));
    scans[0] = normals.clone();
    let accept = ("accept_not_converged", Bool(true));
    let pair = [("fixed", scans[0].clone()), ("moving", scans[1].clone()), accept.clone()];
    l.run("cloud.register_pair@1", &pair);
    let global = l.run("cloud.register_global@1", &[("scans", Arr(scans)), ("max_corr_distance", n(0.002)), accept]);
    let Obj(global) = global else { panic!() };
    let Arr(made) = &global["outputs"] else { panic!() };
    let made = made.iter().map(|o| s(&text_at(o, &["element"]).unwrap())).collect();
    let mut of_scans = vec![("scans", Arr(made)), ("resolution", n(0.001)), ("max_gap", n(0.002))];
    of_scans.extend([("overlap_distance", n(0.0005)), ("rule", s("local_noise"))]);
    l.run("mesh.polygonize_scans@1", &of_scans);
    let up = [("cloud", normals), ("mode", s("sensor_origin")), ("origin", nums(&[0.0, 0.0, 1.0]))];
    let normals = first(l.run("cloud.orient_normals@1", &up));
    let fine = [("cloud", normals), ("resolution", n(0.001)), ("max_gap", n(0.002))];
    let mesh = first(l.run("mesh.polygonize_cloud@1", &fine));
    l.run("mesh.smooth@1", &[("mesh", mesh.clone()), ("max_displacement", n(0.0001))]);
    l.run("mesh.remove_spikes@1", &[("mesh", mesh.clone()), ("threshold", n(1.0))]);
    l.run("mesh.remove_noise@1", &[("mesh", mesh.clone()), ("min_triangles", n(2.0))]);
    let filled = l.run("mesh.fill_holes@1", &[("mesh", mesh.clone()), ("max_perimeter", n(0.1))]);
    let Obj(filled) = filled else { panic!() };
    let Obj(report) = &filled["report"] else { panic!() };
    let Arr(holes) = &report["holes"] else { panic!() };
    let Obj(hole) = &holes[0] else { panic!() };
    l.run("mesh.fill_hole@1", &[("mesh", mesh.clone()), ("loop_id", hole["loop_id"].clone())]);
    let near = [("actual", cloud), ("reference", mesh), ("method", s("shortest")), ("max_distance", n(0.01))];
    let field = first(l.run("compare.surface_actual@1", &near));
    let spec = fid_canon::parse(include_bytes!("../../../fixtures/viz/devfield-10k/cmap-5bin.json")).unwrap();
    l.run("view.set_colormap@1", &[("field", field), ("spec", spec)]);
    assert_eq!(check(&lab), BTreeMap::new());
    fs::remove_dir_all(&lab.base).unwrap();
}

/// Everything else that is done with a mesh or a cloud: cuts, selections, repairs, sections and wall thickness.
#[test]
fn commands_that_change_meshes_and_measure_them_replay_from_their_entries() {
    let mut lab = Lab::new("replay-mesh");
    lab.fixture("io/mesh/tmf/cube_mm.3mf", "cube.3mf");
    let l = &mut lab;
    let first = |v: CValue| {
        let Obj(o) = v else { panic!() };
        let Arr(a) = &o["outputs"] else { panic!("{o:?}") };
        s(&text_at(&a[0], &["element"]).unwrap())
    };
    let n = Num;
    let mm = |v: f64| Num(v / 1000.0);
    let at = |v: [f64; 3]| Arr(v.map(mm).to_vec());
    let dir = |v: [f64; 3]| nums(&v);
    // A cube of 1 mm.
    let cube = s(&made_by_import(l, "root:src/cube.3mf"));
    let of = ("mesh", cube.clone());
    let fine = first(l.run("mesh.refine@1", &[of.clone(), ("max_edge", mm(0.2))]));
    let fine_of = ("mesh", fine.clone());
    l.run("mesh.thin@1", &[fine_of.clone(), ("max_deviation", mm(0.01))]);
    l.run("mesh.invert_normals@1", std::slice::from_ref(&of));
    l.run("mesh.merge_meshes@1", &[("meshes", Arr(vec![cube.clone(), fine.clone()]))]);
    let half = [("normal", dir([0.0, 0.0, 1.0])), ("point", at([0.0, 0.0, 0.5]))];
    let open = first(l.run("mesh.cut_plane@1", &[&[fine_of.clone(), ("side", s("positive"))][..], &half].concat()));
    l.run("mesh.clip_halfspace@1", &[&[fine_of.clone()][..], &half].concat());
    l.run("mesh.clip_box@1", &[fine_of.clone(), ("min", at([-1.0, -1.0, -1.0])), ("max", at([0.5, 0.5, 0.5]))]);
    let line = [[0.2, 0.2, 1.0], [0.8, 0.2, 1.0], [0.8, 0.8, 1.0], [0.2, 0.8, 1.0], [0.2, 0.2, 1.0]].concat();
    let line = ("polyline", Arr(line.into_iter().map(mm).collect()));
    l.run("mesh.cut_curve@1", &[fine_of.clone(), line, ("direction", dir([0.0, 0.0, -1.0])), ("side", s("inside"))]);
    l.run("mesh.close@1", &[("mesh", open.clone())]);
    l.run("mesh.repair@1", &[("mesh", open)]);
    let patch = [fine_of.clone(), ("seed_triangle", n(0.0)), ("max_dihedral", n(0.3))];
    let face = first(l.run("mesh.select_patch@1", &patch));
    l.run("mesh.select_curvature@1", &[fine_of.clone(), ("min", s("-1")), ("max", s("1"))]);
    let near = [fine_of.clone(), ("reference", cube.clone()), ("distance", mm(0.1))];
    let near = first(l.run("mesh.select_on_surface@1", &near));
    let seen = [("direction", dir([0.0, 0.0, -1.0])), ("projection", s("orthographic")), ("selection", near)];
    l.run("mesh.select_visible@1", &[&[fine_of.clone()][..], &seen].concat());
    let picked = [fine_of.clone(), ("selection", face)];
    l.run("mesh.cut_selection@1", &[&picked[..], &[("mode", s("remove"))]].concat());
    l.run("mesh.delete_selection@1", &picked);
    l.run("mesh.isolate_selection@1", &picked);

    let wall = [("source", fine.clone()), ("max_thickness", mm(5.0))];
    let field = first(l.run("compare.thickness_wall@1", &wall));
    l.run("compare.thickness_stats@1", &[("field", field.clone()), ("min", mm(0.9)), ("max", mm(1.1))]);
    let ends = [("field", field.clone()), ("count", n(1.0)), ("separation", mm(0.5))];
    let ends = first(l.run("compare.extreme_search@1", &ends));
    l.run("compare.point_add_labels_extremes@1", &[("extremes", ends)]);
    l.run("compare.point_add_label@1", &[("source", field), ("at", at([0.5, 0.5, 1.0]))]);
    let cut = ("definition", s("single:z=0.5mm"));
    let section = [("actual", fine), ("nominal", cube), cut.clone(), ("alignment", s("none"))];
    let section = first(l.run("compare.section_create@1", &section));
    l.run("compare.section_compare@1", &[("section", section), ("spacing", mm(0.1)), ("max_distance", mm(0.5))]);

    // A ring of points at the height of the section, for a slice and a circle through it.
    let ring = |shift: f64| -> Vec<[f64; 3]> {
        let turn = |i: i32| f64::from(i) * std::f64::consts::TAU / 48.0;
        let height = |i: i32| 0.0005 + 0.00005 * f64::from(i % 3 - 1);
        (0..144).map(|i| [shift + 0.01 * turn(i).cos(), 0.01 * turn(i).sin(), height(i)]).collect()
    };
    let clouds = [s(&l.points("ring", &ring(0.0))), s(&l.points("ring 2", &ring(0.0001)))];
    let both = ("clouds", Arr(clouds.to_vec()));
    l.run("cloud.group_clouds@1", &[both.clone(), ("name", s("Both"))]);
    l.run("cloud.merge_clouds@1", &[both]);
    l.run("cloud.split_cloud@1", &[("cloud", clouds[0].clone()), ("by", s("grid")), ("cell", mm(10.0))]);
    let slice = [("cloud", clouds[0].clone()), cut, ("thickness", mm(0.5))];
    let slice = first(l.run("compare.section_slice_cloud@1", &slice));
    l.run("compare.section_fit_slice@1", &[("slice", slice), ("fit", s("fit.ls_circle2"))]);
    assert_eq!(check(&lab), BTreeMap::new());
    fs::remove_dir_all(&lab.base).unwrap();
}

/// The mesh that an import of `source` made.
fn made_by_import(l: &mut Lab, source: &str) -> String {
    let ids = |l: &Lab| -> BTreeSet<String> {
        let listed = send(&mut open(&l.base), "project.list_elements@1", obj(&[]));
        let Some(Obj(o)) = listed.result else { panic!() };
        let Arr(all) = &o["elements"] else { panic!() };
        all.iter().map(|e| text_at(e, &["id"]).unwrap()).collect()
    };
    let before = ids(l);
    l.run("import.mesh_3mf@1", &[("source", s(source))]);
    ids(l).difference(&before).next().unwrap().clone()
}

/// An import puts the name of its file and, in its report, the number of hard links in its event.
/// The copy has neither, so both come from the record.
#[cfg(unix)]
#[test]
fn an_import_through_links_replays_from_its_entry() {
    let mut lab = Lab::new("replay-links");
    lab.fixture("io/qif/json/cmd/ok.json", "2026-12.json");
    let folder = lab.base.join("in");
    std::os::unix::fs::symlink("2026-12.json", folder.join("latest.json")).unwrap();
    fs::hard_link(folder.join("2026-12.json"), folder.join("again.json")).unwrap();
    // Below a root the policy refuses such a file. A person may give its path.
    let path = folder.join("latest.json").to_str().unwrap().to_string();
    lab.step("import.qif_json@1", &[("source", s(&path))], Who::Human);
    let entry = entries(&lab.base.join("p")).pop().unwrap();
    let facts = record_of(&entry).observations.into_iter().find(|o| o.kind() == FILE_FACTS).unwrap();
    let ObservedInput::Inline { value, .. } = facts else { panic!() };
    assert_eq!(value, obj(&[("hard_links", list(&["2"])), ("path", s("latest.json"))]));
    assert_eq!(check(&lab), BTreeMap::new());
    fs::remove_dir_all(&lab.base).unwrap();
}

/// A file that is too large for one blob is imported without a copy, and the entry says so.
#[test]
fn a_file_over_the_bound_is_a_gap() {
    let mut lab = Lab::new("replay-large");
    lab.fixture("io/res/csv/in/user_map.json", "map.json");
    // A column that the map does not name, wide enough to pass the bound with few rows.
    let mut csv = "characteristic_id;actual;unit;note\n".to_string();
    for row in 0..180 {
        csv.push_str(&format!("C{row};0,0100;mm;{}\n", "x".repeat(50_000)));
    }
    assert!(csv.len() > 8 << 20);
    fs::write(lab.base.join("in/large.csv"), csv).unwrap();
    let params = [
        ("source", s("root:src/large.csv")),
        ("map", s("root:src/map.json")),
        ("source_software", s("Caliper")),
        ("create_missing", Bool(true)),
    ];
    lab.run("import.results_csv@1", &params);
    let record = record_of(&entries(&lab.base.join("p")).pop().unwrap());
    assert_eq!(record.gaps, ["external_file.size".to_string()].into());
    assert_eq!(record.blobs().len(), 1, "the map is kept");
    fs::remove_dir_all(&lab.base).unwrap();
}

/// The other file formats, a form filled from results and a declared study.
#[test]
fn other_file_commands_replay_from_the_copies_of_their_files() {
    let mut lab = Lab::new("replay-more-files");
    lab.fixture("io/mesh/tmf/component.3mf", "component.3mf");
    lab.fixture("io/qif/json/cmd/ok.json", "data.json");
    lab.fixture("mig/templ/map/acme-form.xlsx", "blank.xlsx");
    lab.fixture("mig/templ/map/bindings.json", "bindings.json");
    let file = lab.base.join("in/bindings.json");
    let labelled = r#""field": "actual", "labels_for": "actual""#;
    let bindings = fs::read_to_string(&file).unwrap().replace(r#""field": "characteristic_id""#, labelled);
    fs::write(file, bindings).unwrap();
    lab.fixture("mig/study/proto/ref-decl.json", "ref-decl.json");
    lab.run("correlate.declare_study@1", &[("declaration", s("root:src/ref-decl.json"))]);
    lab.run("import.mesh_3mf@1", &[("source", s("root:src/component.3mf"))]);
    let mesh = imported(&lab, "geo.mesh");
    lab.run("export.mesh_3mf@1", &[("meshes", mesh), ("target", s("root:work/out.3mf"))]);
    lab.run("import.qif_json@1", &[("source", s("root:src/data.json"))]);
    let document = imported(&lab, "qif.document");
    lab.run("export.qif_json@1", &[("source", document), ("target", s("root:work/out.json"))]);
    let text = "K0100 1\nK1001 P1\nK1900 source_software=Gauge\nK2001/1 C1\nK2002/1 Bore\nK2142/1 mm\nK0001/1/1 3.5\n";
    fs::write(lab.base.join("in/series.dfq"), text).unwrap();
    lab.run("import.results_aqdef@1", &[("source", s("root:src/series.dfq")), ("create_missing", Bool(true))]);
    let form = [("name", s("qa")), ("form", s("root:src/blank.xlsx")), ("bindings", s("root:src/bindings.json"))];
    let form = lab.run("migrate.import_form@1", &form);
    let template = s(&text_at(&form, &["template_version"]).unwrap());
    lab.run(
        "migrate.fill_form@1",
        &[
            ("template", template),
            ("run", s("active")),
            ("form", s("root://src/blank.xlsx")),
            ("target", s("root:work/filled.xlsx")),
        ],
    );
    lab.run("export.results_piweb@1", &[("stages", s("active")), ("target_dir", s("root:work/piweb"))]);
    assert_eq!(check(&lab), BTreeMap::new());
    fs::remove_dir_all(&lab.base).unwrap();
}

/// What only a person could do before D-072: the policy of a branch, a form map that they adopt and the times of a
/// study. A script does it here.
#[test]
fn commands_once_kept_for_people_replay_from_their_entries() {
    let mut lab = Lab::new("replay-policy");
    lab.fixture("mig/templ/map/acme-form.xlsx", "blank.xlsx");
    lab.fixture("mig/templ/map/bindings.json", "bindings.json");
    let form = [("name", s("qa")), ("form", s("root:src/blank.xlsx")), ("bindings", s("root:src/bindings.json"))];
    let form = lab.run("migrate.import_form@1", &form);
    let of = |key: &str| s(&text_at(&form, &[key]).unwrap());
    let adopt = [("template", of("template_version")), ("expected_digest", of("form_map_digest"))];
    lab.run("migrate.adopt_form_map@1", &adopt);
    let session = [("agent_session", s("a1")), ("allow", Bool(true))];
    lab.run("journal.set_branch_coediting@1", &[&[("branch", s("main"))], &session[..]].concat());
    lab.run("journal.protect_branch@1", &[("branch", s("main"))]);
    // The timing of a study needs the store of the acceptance tests in the project.
    let project = lab.base.join("p");
    fs::create_dir_all(project.join("acceptance/store")).unwrap();
    fs::write(project.join("acceptance/suite.json"), "{}").unwrap();
    lab.fixture("flow/study/valid.json", "study.json");
    lab.run("accept.import_timing@1", &[("source", s("root:src/study.json"))]);
    assert_eq!(check(&lab), BTreeMap::new());
    fs::remove_dir_all(&lab.base).unwrap();
}

/// The commands of the user's catalog read other projects, and no entry holds those: each says so.
/// Their journal is the one of the settings.
#[test]
fn commands_of_the_catalog_name_the_projects_as_a_gap() {
    let mut lab = Lab::new("replay-catalog");
    lab.run("project.create_part@1", &[("label", s("P"))]);
    let settings = lab.base.join("settings");
    let run = |command: &str, params: &[(&str, CValue)]| {
        let h = host(plain_host(), PortKind::Cli, roots("work", "export", &lab.base))
            .with_catalog_settings(settings.clone());
        let envelope = send(&mut tracker(h.into_transport()), command, obj(params));
        assert_eq!(envelope.outcome, Outcome::Committed, "{command}: {envelope:?}");
        envelope.result.unwrap()
    };
    let registered = run("stats.register_catalog@1", &[("project", s("root://work/p"))]);
    run("stats.reindex_catalog@1", &[]);
    run("stats.save_query_catalog@1", &[("name", s("all"))]);
    run("stats.unregister_catalog@1", &[("project_id", s(&text_at(&registered, &["project_id"]).unwrap()))]);
    let named: Vec<_> =
        entries(&settings).iter().filter(|e| e.payload().values.contains_key(&Field::Replay)).map(record_of).collect();
    assert_eq!(named.len(), 4);
    for record in named {
        assert_eq!(record.gaps, [OTHER_PROJECTS.to_string(), UNAUDITED.to_string()].into());
    }
    fs::remove_dir_all(&lab.base).unwrap();
}

/// A command that refuses its file leaves no copy of it.
#[test]
fn a_refused_import_keeps_no_copy() {
    let lab = Lab::new("replay-refused");
    fs::write(lab.base.join("in/bad.json"), "not a document").unwrap();
    let count = || -> usize {
        fn files(dir: &Path) -> usize {
            let of = |e: fs::DirEntry| if e.path().is_dir() { files(&e.path()) } else { 1 };
            fs::read_dir(dir).unwrap().map(|e| of(e.unwrap())).sum()
        }
        files(&lab.base.join("p/blobs"))
    };
    let before = count();
    let refused = send(&mut open(&lab.base), "import.qif_json@1", obj(&[("source", s("root:src/bad.json"))]));
    assert_eq!(refused.outcome, Outcome::Failed, "{refused:?}");
    assert_eq!(count(), before);
    fs::remove_dir_all(&lab.base).unwrap();
}

/// The wired commands that commit and that no test here runs, with the reason.
const NOT_RUN: &[(&str, &str)] = &[
    ("project.create_project@1", CHECKED),
    ("project.save_project_as@1", CHECKED),
    ("decide.set_default_rule@1", "it is of class A0, and no replay runs one (D-107)"),
    ("rdl.run_suite@1", NOT_AUDITED),
    ("rdl.run_selftest@1", NOT_AUDITED),
    ("rdl.freeze_release@1", NOT_AUDITED),
    ("unc.derive_instrument_model@1", "it needs a table of the host; `fid` has none"),
    ("align.create_group@1", NO_ALIGNMENTS),
    ("align.edit_group@1", NO_ALIGNMENTS),
    ("align.run_321_iterative@1", NO_ALIGNMENTS),
    ("align.run_rps_vector@1", NO_ALIGNMENTS),
    ("construct.create_system_element@1", NO_KERNEL_INPUTS),
    ("construct.make_set@1", NO_KERNEL_INPUTS),
    ("construct.auto_from_cad@1", NO_KERNEL_INPUTS),
    ("expr.evaluate_formula@1", NO_KERNEL_INPUTS),
    ("geo.extract_nominal@1", NO_CAD),
    ("geo.assign_group@1", NO_CAD),
    ("geo.assign_layer@1", NO_CAD),
    ("compare.surface_cad@1", NO_CAD),
    ("compare.thickness_material@1", NO_CAD),
    ("report.set_header_ppap@1", "it needs the revisions of parts, which `fid` supplies to no project"),
    ("journal.accept_loss@1", "it tells what the project lacked when it ran, which no later one can show"),
    ("journal.promote_protected_branch@1", NEVER_AGAIN),
    ("capture.attach_segment@1", NOBODY_LOOKED),
    ("compare.point_create@1", NOBODY_LOOKED),
    ("compare.point_evaluate@1", NOBODY_LOOKED),
    ("compare.thickness_create_points@1", NOBODY_LOOKED),
    ("capture.attach_track_segment@1", NOBODY_LOOKED),
    ("capture.export_media@1", NOBODY_LOOKED),
    ("capture.render_animation@1", NOBODY_LOOKED),
    ("capture.start_recording@1", NOBODY_LOOKED),
    ("capture.stop_recording@1", NOBODY_LOOKED),
    ("capture.take_screenshot@1", NOBODY_LOOKED),
    ("program.answer_step@1", PROGRAMS),
    ("program.deprecate@1", NEVER_AGAIN),
    ("program.release@1", NEVER_AGAIN),
    ("program.cancel_run@1", PROGRAMS),
    ("program.run@1", PROGRAMS),
    ("project.finalise_run@1", PROGRAMS),
    ("script.adopt_version@1", NO_SCRIPTS),
    ("script.deprecate@1", NEVER_AGAIN),
    ("script.open_draft@1", NO_SCRIPTS),
    ("script.register@1", NO_SCRIPTS),
    ("script.release@1", NEVER_AGAIN),
    ("script.unregister@1", NO_SCRIPTS),
    ("compare.edge_create_points@1", NOBODY_LOOKED),
    ("project.record_run_inputs@1", PROGRAMS),
    ("compare.edge_trim@1", NOBODY_LOOKED),
    ("request.file_request@1", "the bus files it itself, and a replay runs only what a handler makes"),
    ("request.approve_request@1", APPROVED),
    ("geo.apply_transform@1", NOBODY_LOOKED),
    ("geo.combine_selection@1", NOBODY_LOOKED),
    ("geo.create_frame@1", NOBODY_LOOKED),
    ("geo.create_selection@1", NOBODY_LOOKED),
    ("geo.delete_frame@1", NOBODY_LOOKED),
    ("geo.grow_selection@1", NOBODY_LOOKED),
    ("geo.resolve_selection@1", NOBODY_LOOKED),
    ("geo.set_transform@1", NOBODY_LOOKED),
    ("job.cancel_job@1", NOBODY_LOOKED),
    ("project.set_recompute_mode@1", NOBODY_LOOKED),
    ("settings.reset_value@1", NOBODY_LOOKED),
    ("settings.set_admin_value@1", NOBODY_LOOKED),
    ("settings.set_telemetry_consent@1", NOBODY_LOOKED),
    ("settings.set_value@1", NOBODY_LOOKED),
    ("sign.set_profile@1", NOBODY_LOOKED),
    ("geo.query_selection@1", NOBODY_LOOKED),
    ("geo.reevaluate_selection@1", NOBODY_LOOKED),
    ("project.delete_element@1", NOBODY_LOOKED),
    ("settings.add_folder@1", NOBODY_LOOKED),
    ("settings.remove_folder@1", NOBODY_LOOKED),
    ("construct.sample_surface_points@1", NOBODY_LOOKED),
    ("construct.extract_edge@1", NOBODY_LOOKED),
    ("fit.ls_torus@1", NOBODY_LOOKED),
    ("fit.ls_paraboloid@1", NOBODY_LOOKED),
    ("fit.ls_polyline@1", NOBODY_LOOKED),
    ("fit.ls_spline@1", NOBODY_LOOKED),
    ("fit.mz_cone@1", NOBODY_LOOKED),
    ("fit.mz_ellipse@1", NOBODY_LOOKED),
    ("fit.mz_slot@1", NOBODY_LOOKED),
    ("fit.mz_rectangle@1", NOBODY_LOOKED),
    ("fit.mz_curve2d@1", NOBODY_LOOKED),
    ("fit.select_points@1", NOBODY_LOOKED),
    ("gdt.adopt_rules@1", NOBODY_LOOKED),
    ("gdt.set_governing_spec@1", NOBODY_LOOKED),
    ("gdt.set_plan_spec@1", NOBODY_LOOKED),
    ("gdt.create_characteristic@1", NOBODY_LOOKED),
    ("gdt.edit_characteristic@1", NOBODY_LOOKED),
    ("gdt.define_datum@1", NOBODY_LOOKED),
    ("gdt.build_drf@1", NOBODY_LOOKED),
    ("check.eval_angle@1", NOBODY_LOOKED),
    ("check.eval_distance@1", NOBODY_LOOKED),
    ("check.eval_caliper@1", NOBODY_LOOKED),
    ("check.eval_deviation@1", NOBODY_LOOKED),
    ("check.eval_diameter@1", NOBODY_LOOKED),
    ("check.eval_radius@1", NOBODY_LOOKED),
    ("check.eval_scalar@1", NOBODY_LOOKED),
    ("check.eval_flatness@1", NOBODY_LOOKED),
    ("check.eval_roundness@1", NOBODY_LOOKED),
    ("check.eval_cylindricity@1", NOBODY_LOOKED),
    ("check.eval_straightness@1", NOBODY_LOOKED),
    ("check.record_decision@1", NOBODY_LOOKED),
    ("check.eval_parallelism@1", NOBODY_LOOKED),
    ("check.eval_perpendicularity@1", NOBODY_LOOKED),
    ("check.eval_angularity@1", NOBODY_LOOKED),
    ("check.eval_position@1", NOBODY_LOOKED),
    ("view.add_label@1", NOBODY_LOOKED),
    ("view.edit_label@1", NOBODY_LOOKED),
    ("view.remove_label@1", NOBODY_LOOKED),
    ("view.layout_labels@1", NOBODY_LOOKED),
    ("project.set_metadata@1", NOBODY_LOOKED),
    ("project.open_project@1", NOBODY_LOOKED),
    ("project.close_project@1", NOBODY_LOOKED),
    ("report.exclude_result@1", NOBODY_LOOKED),
    ("report.include_result@1", NOBODY_LOOKED),
];
const CHECKED: &str = "it appends its own entry: a replay checks that and runs nothing (tests/replay_life.rs)";
const NOT_AUDITED: &str =
    "it reads files or devices that its entry does not keep, so its entries say that they have a gap";
const APPROVED: &str = "its entry is that of the command it runs, which has the approval (tests/requests.rs)";
const NOBODY_LOOKED: &str = "nobody has checked what it reads, so its entries have the gap `reads.unaudited`";
const NEVER_AGAIN: &str = "it is of class W3, and no replay runs one";
const NO_SCRIPTS: &str = "it needs a draft of a script, and no command makes one yet";
const PROGRAMS: &str =
    "it is of the branch of a program run, and a replay runs none: two runs are compared instead (D-109)";
const NO_ALIGNMENTS: &str =
    "no test here makes the groups or points that it needs, so nobody has shown that it replays";
const NO_KERNEL_INPUTS: &str = "it needs geometry that a host supplies; `fid` supplies none";
const NO_CAD: &str = "it needs a CAD body, which no test of this file imports for it";

/// Every wired command that commits is run by a test of this file or named in [`NOT_RUN`].
#[test]
fn every_command_that_commits_is_replayed_or_named() {
    let source = include_str!("replay_record.rs");
    let wired = fid_compose::Composition::workspace().unwrap().wired().unwrap();
    let mut missing = Vec::new();
    let mut ran = BTreeSet::new();
    for def in fid_compose::workspace_defs().unwrap() {
        let id = format!("{}@{}", def.id, def.major);
        let read = matches!(def.side_effect.as_str(), "R0" | "R1");
        let called = source.match_indices(&format!("\"{id}\",")).any(|(i, _)| {
            let before = source[..i].trim_end();
            ["run(", "step(", "made(&mut lab,"].iter().any(|call| before.ends_with(call))
        });
        let fit = matches!(def.id.strip_prefix("fit.ls_"), Some("plane"));
        // `replay_programs.rs`, `replay_branches.rs`, `propagation.rs`, `package.rs` and `programs.rs` replay these commands of the list, and fail if one is not
        // run there.
        let branches = [
            "journal.promote_branch@1",
            "journal.request_promote_branch@1",
            "view.reject_proposal@1",
            "project.record_batch_run@1",
        ];
        let elsewhere = ["program.", "request.", "agent.", "unc.", "sign."].iter().any(|noun| id.starts_with(noun))
            || branches.contains(&id.as_str());
        let run = called || fit || (elsewhere && AUDITED.contains(&id.as_str()));
        let named = NOT_RUN.iter().any(|(n, _)| *n == id);
        if wired.contains(&id) && !read {
            // The gap of the catalog commands is no lack of an audit, but they are not complete either.
            if run && !id.starts_with("stats.") {
                ran.insert(id.clone());
            }
            if !run && !named {
                missing.push(id);
            }
        } else {
            assert!(!named, "{id} is named, but does not commit or is not wired");
        }
    }
    assert_eq!(missing, Vec::<String>::new());
    // The list of the audited commands is what this file runs, no more and no less.
    let audited: Vec<_> = AUDITED.iter().map(|id| (*id).to_string()).collect();
    assert_eq!(audited, ran.into_iter().collect::<Vec<_>>());
}

/// REPORT AC-3: without the copy of its file an import is not replayed, the report names the file, and
/// what comes after the import is still checked.
#[test]
fn an_import_without_its_file_is_named() {
    let mut lab = Lab::new("replay-lost");
    lab.fixture("io/qif/json/cmd/ok.json", "data.json");
    lab.run("import.qif_json@1", &[("source", s("root:src/data.json"))]);
    lab.points("after", &[[0.0, 0.0, 0.0], [0.001, 0.0, 0.0]]);
    let project = lab.base.join("p");
    let record = record_of(&entries(&project)[1]);
    let Some(ObservedInput::Blob { digest, .. }) = record.observations.iter().find(|o| o.kind() == EXTERNAL_FILE)
    else {
        panic!("{record:?}")
    };
    let store = Store::open(&project, OpenMode::Read).unwrap();
    let file = store.blobs().path_of(&fid_types::Digest::from_bytes(digest.0));
    drop(store);
    fs::remove_file(file).unwrap();

    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &lab.base));
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Read).unwrap();
    let report = send(&mut tracker(h.into_transport()), "journal.replay_exact@1", obj(&[])).result.unwrap();
    assert_eq!(text_at(&report, &["aggregate"]).unwrap(), "NOT_REPLAYABLE", "{report:?}");
    let Obj(fields) = &report else { panic!() };
    let Arr(items) = &fields["entries"] else { panic!() };
    let outcomes: Vec<_> = items.iter().map(|i| text_at(i, &["outcome"]).unwrap()).collect();
    assert_eq!(outcomes, ["NOT_REPLAYABLE", "IDENTICAL"], "{report:?}");
    assert!(text_at(&items[0], &["reason"]).unwrap().contains(&digest.to_string()), "{report:?}");
    fs::remove_dir_all(&lab.base).unwrap();
}

/// The geometry of an import is an object in the store. Without it, or with a damaged one, the import does not pass
/// for checked, and the report names the object. What was made from it is still checked with the mesh that the copy
/// of the file gives again, and no longer when that copy is gone too.
#[test]
fn an_import_without_its_geometry_is_named() {
    let mut lab = Lab::new("replay-lost-mesh");
    let corner = "v 0 0 0\nv 10 0 0\nv 0 10 0\nv 0 0 10\nf 1 3 2\nf 1 2 4\nf 1 4 3\nf 2 3 4\n";
    fs::write(lab.base.join("in/corner.obj"), corner).unwrap();
    lab.run("import.mesh_obj@1", &[("source", s("root:src/corner.obj")), ("unit", s("mm"))]);
    let mesh = imported(&lab, "geo.mesh");
    lab.run("mesh.remove_noise@1", &[("mesh", mesh), ("min_triangles", Num(1.0))]);
    let project = lab.base.join("p");
    let first = entries(&project).remove(1);
    let Arr(events) = &first.payload().values[&Field::Events] else { panic!() };
    let Obj(event) = &events[0] else { panic!() };
    let Obj(body) = &event["body"] else { panic!() };
    let Obj(payloads) = &body["payloads"] else { panic!("{body:?}") };
    let address = payloads.keys().next().unwrap();
    let digest = fid_types::Digest::parse(address).unwrap();
    let record = record_of(&first);
    let Some(ObservedInput::Blob { digest: copy, .. }) = record.observations.iter().find(|o| o.kind() == EXTERNAL_FILE)
    else {
        panic!("{record:?}")
    };
    let store = Store::open(&project, OpenMode::Read).unwrap();
    let file = store.blobs().path_of(&digest);
    let copy = store.blobs().path_of(&fid_types::Digest::from_bytes(copy.0));
    drop(store);
    let mut damaged = fs::read(&file).unwrap();
    damaged[20] ^= 1;
    let replayed = || -> Vec<(String, String)> {
        let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &lab.base));
        h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Read).unwrap();
        let report = send(&mut tracker(h.into_transport()), "journal.replay_exact@1", obj(&[])).result.unwrap();
        assert_eq!(text_at(&report, &["aggregate"]).unwrap(), "NOT_REPLAYABLE", "{report:?}");
        let Obj(fields) = &report else { panic!() };
        let Arr(items) = &fields["entries"] else { panic!() };
        let of = |item: &CValue, key: &str| text_at(item, &[key]).unwrap_or_default();
        items.iter().map(|item| (of(item, "outcome"), of(item, "reason"))).collect()
    };
    let expect = |outcomes: [&str; 2]| {
        let found = replayed();
        assert_eq!(found.iter().map(|(outcome, _)| outcome.as_str()).collect::<Vec<_>>(), outcomes, "{found:?}");
        found[0].1.clone()
    };
    fs::remove_file(&file).unwrap();
    fs::write(&file, damaged).unwrap();
    assert!(expect(["NOT_REPLAYABLE", "IDENTICAL"]).contains(address.as_str()));
    fs::remove_file(&file).unwrap();
    assert!(expect(["NOT_REPLAYABLE", "IDENTICAL"]).contains(address.as_str()));
    fs::remove_file(copy).unwrap();
    expect(["NOT_REPLAYABLE", "NOT_REPLAYABLE"]);
    fs::remove_dir_all(&lab.base).unwrap();
}

/// D-107, 6 and 8: an import by a person is replayed from the copy of its file, by handle too. An export by
/// a person is named and never run. The report says that nobody checked who it was.
#[test]
fn an_export_of_a_person_is_never_run() {
    let mut lab = Lab::new("replay-person-export");
    lab.fixture("io/qif/json/cmd/ok.json", "data.json");
    lab.step("import.qif_json@1", &[("source", s("root:src/data.json"))], Who::Human);
    let document = imported(&lab, "qif.document");
    lab.step("export.qif_json@1", &[("source", document), ("target", s("root:work/out.json"))], Who::Human);
    let written = fs::read(lab.base.join("out.json")).unwrap();
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &lab.base));
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Read).unwrap();
    let report = send(&mut tracker(h.into_transport()), "journal.replay_exact@1", obj(&[])).result.unwrap();
    let Obj(fields) = &report else { panic!() };
    let Arr(items) = &fields["entries"] else { panic!() };
    let outcomes: Vec<_> = items.iter().map(|i| text_at(i, &["outcome"]).unwrap()).collect();
    assert_eq!(outcomes, ["IDENTICAL", "NOT_REPLAYABLE"], "{report:?}");
    assert!(text_at(&items[1], &["reason"]).unwrap().contains("an export that a person made"), "{report:?}");
    assert_eq!(text_at(&report, &["recorded_by", "note"]).unwrap(), fid_journal::replay::NOT_CHECKED);
    assert_eq!(fs::read(lab.base.join("out.json")).unwrap(), written);
    fs::remove_dir_all(&lab.base).unwrap();
}

/// Appends the entry `like` to the project in `dir`, past the bus, with a flag and a reason that the
/// command did not give. Hash and commitments fit.
fn append_with_a_reason(dir: &Path, like: &VerifiedEntry) {
    forge(dir, like, |draft| {
        draft.reason = Some("reviewed and released by QA".into());
        draft.agent_coedited = true;
    });
}

/// Appends the entry `like` to the project in `dir`, past the bus, after `change`.
fn forge(dir: &Path, like: &VerifiedEntry, change: impl FnOnce(&mut fid_journal::EntryDraft)) {
    use fid_journal::append::AppendRequest;
    use fid_journal::{CommandDraft, DraftBody, EntryDraft, PrincipalDraft};
    let (header, payload) = (like.header(), like.payload());
    let HeaderBody::Command(c) = &header.body else { panic!() };
    let Arr(events) = payload.values[&Field::Events].clone() else { panic!() };
    let (location, lock) = fid_store::ProjectLocation::open(dir, OpenMode::Write).unwrap();
    let journal = Journal::open(location, lock.unwrap(), "record").unwrap();
    let mut draft = EntryDraft {
        stream: "record".into(),
        branch: "main".into(),
        logical_parent: journal.tail().unwrap().map(|t| t.hash),
        time: header.time.clone(),
        principal: PrincipalDraft {
            kind: header.principal.kind,
            identity: payload.values[&Field::Identity].clone(),
            on_behalf_of: None,
        },
        ai_assistance: header.ai_assistance,
        manifests: header.manifests,
        reason: None,
        human_assertion: None,
        agent_coedited: false,
        promoted: None,
        body: DraftBody::Command(CommandDraft {
            id: c.id.clone(),
            major: c.major,
            class: c.class,
            determinism: c.determinism,
            seed: c.seed,
            args: payload.values[&Field::Args].clone(),
            events,
            inputs: vec![],
            consumed_r1: vec![],
            outputs: c.outputs.clone(),
            algorithms: c.algorithms.clone(),
            event_sources: vec![],
            replay: Some(Box::new(record_of(like))),
        }),
    };
    // The command would have read the journal as it is here.
    let DraftBody::Command(CommandDraft { replay: Some(record), .. }) = &mut draft.body else { panic!() };
    for o in &mut record.observations {
        if let (true, ObservedInput::Inline { value, .. }) = (o.kind() == JOURNAL_TAIL, &mut *o) {
            *value = s(&draft.logical_parent.unwrap().to_string());
        }
    }
    change(&mut draft);
    let mut salts = payload.recorded_salts();
    if draft.reason.is_some() {
        salts.0.insert(Field::Reason, payload.salts[&Field::Args]);
    }
    // The journal lists the blobs that the event of a scan command names, as it does for the command.
    let mut named = Vec::new();
    if let fid_journal::DraftBody::Command(c) = &draft.body {
        for event in &c.events {
            let Obj(event) = event else { continue };
            let Some(Obj(body)) = event.get("body") else { continue };
            let Some(Arr(refs)) = body.get("blob_refs") else { continue };
            named.extend(refs.iter().filter_map(|r| if let Str(r) = r { fid_journal::parse_digest(r) } else { None }));
        }
    }
    let mut req = AppendRequest::new(draft);
    req.blobs = named;
    req.salts = Some(salts);
    journal.append(req).unwrap();
}

/// Up to 2026-12-23 an alignment of a script named it as an agent with a session. Such an entry is as good as it was: a
/// replay gives the same. An entry like it of the program itself is a difference. (A form did too; its digest covers the name, so none is forged here.)
#[test]
fn a_script_that_was_named_an_agent_replays() {
    let mut lab = Lab::new("replay-named");
    let matrix = ["1", "0", "0", "250", "0", "1", "0", "0", "0", "0", "1", "-40", "0", "0", "0", "1"];
    let known = [
        ("form", s("matrix4")),
        ("order", s("row_major")),
        ("length_unit", s("mm")),
        ("direction", s("data_to_reference")),
        ("matrix", list(&matrix)),
    ];
    lab.run("align.set_matrix@1", &known);
    let older = fid_canon::Digest([9; 32]);
    let project = lab.base.join("p");
    let commands = entries(&project).into_iter().filter(|e| matches!(e.header().body, HeaderBody::Command(_)));
    for (step, like) in lab.steps.iter().zip(commands) {
        for (registry, outcome) in [(older, "IDENTICAL"), (like.header().manifests.registry, "DIVERGENT")] {
            let base = step.before.join(outcome);
            fs::create_dir(&base).unwrap();
            copy_dir(&step.before.join("p"), &base.join("p"));
            let copy = base.join("p");
            copy_dir(&project.join("blobs"), &copy.join("blobs"));
            forge(&copy, &like, |draft| {
                draft.manifests.registry = registry;
                let fid_journal::DraftBody::Command(c) = &mut draft.body else { panic!() };
                let mut text = String::from_utf8(to_canonical_bytes(&Arr(c.events.clone())).unwrap()).unwrap();
                // The actor of the event with a session, and the alignment of the element itself.
                let now = r#""kind":"script","name""#;
                assert!(text.contains(now) && text.contains(r#""result""#), "{text}");
                text = text.replace(r#""kind":"script""#, r#""kind":"agent""#);
                let at = text.rfind(r#""result":"#).unwrap() + 9;
                text.insert_str(at + closing(&text[at..]), r#","session":"7""#);
                let Arr(events) = fid_canon::parse(text.as_bytes()).unwrap() else { panic!() };
                c.events = events;
            });
            let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
            h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Read).unwrap();
            let report = send(&mut tracker(h.into_transport()), "journal.replay_exact@1", obj(&[])).result.unwrap();
            assert_eq!(text_at(&report, &["aggregate"]).unwrap(), outcome, "{}: {report:?}", step.command);
        }
    }
    fs::remove_dir_all(&lab.base).unwrap();
}

/// The length of the JSON object that `text` begins with.
fn closing(text: &str) -> usize {
    let mut depth = 0;
    let end = text.char_indices().find(|(_, c)| {
        depth += i32::from(*c == '{') - i32::from(*c == '}');
        depth == 0
    });
    end.unwrap().0 + 1
}

/// REPORT-009: a header that says more than the command gave is a difference, whatever its events hold.
/// The events of imports and exports hold integers, which a handler gives in another form than a journal
/// that was read.
#[test]
fn a_header_that_the_command_does_not_give_is_no_match() {
    let mut lab = Lab::new("replay-header");
    lab.fixture("io/qif/json/cmd/ok.json", "data.json");
    lab.run("import.qif_json@1", &[("source", s("root:src/data.json"))]);
    let document = imported(&lab, "qif.document");
    lab.run("export.qif_json@1", &[("source", document), ("target", s("root:work/out.json"))]);
    forged_headers_differ(lab);
    let mut lab = Lab::new("replay-header-person");
    lab.fixture("io/qif/json/cmd/ok.json", "data.json");
    lab.step("import.qif_json@1", &[("source", s("root:src/data.json"))], Who::Human);
    lab.points("cloud", &[[0.0, 0.0, 0.0], [0.001, 0.0, 0.0]]);
    forged_headers_differ(lab);
}

fn forged_headers_differ(lab: Lab) {
    let project = lab.base.join("p");
    let commands = entries(&project).into_iter().filter(|e| matches!(e.header().body, HeaderBody::Command(_)));
    for (step, like) in lab.steps.iter().zip(commands) {
        let copy = step.before.join("p");
        copy_dir(&project.join("blobs"), &copy.join("blobs"));
        append_with_a_reason(&copy, &like);
        let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &step.before));
        h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Read).unwrap();
        let report = send(&mut tracker(h.into_transport()), "journal.replay_exact@1", obj(&[])).result.unwrap();
        assert_eq!(text_at(&report, &["aggregate"]).unwrap(), "DIVERGENT", "{}: {report:?}", step.command);
        let Obj(fields) = &report else { panic!() };
        let Arr(items) = &fields["entries"] else { panic!() };
        let reason = text_at(items.last().unwrap(), &["reason"]).unwrap();
        assert!(reason.contains("agent_coedited") && reason.contains("reason_commit"), "{reason}");
    }
    fs::remove_dir_all(&lab.base).unwrap();
}

/// D-107, 5: a path of the computer is for a person only, so an entry of a script with one is never a
/// match. That is a rule of the program that no entry names, so it does not accuse the entry either.
#[test]
fn a_script_with_the_path_of_a_person_is_no_match() {
    let mut lab = Lab::new("replay-raw-script");
    lab.fixture("io/qif/json/cmd/ok.json", "data.json");
    let path = lab.base.join("in/data.json").to_str().unwrap().to_string();
    lab.step("import.qif_json@1", &[("source", s(&path))], Who::Human);
    let project = lab.base.join("p");
    let like = entries(&project).pop().unwrap();
    for n in 0..3 {
        let base = lab.base.join(format!("forged-{n}"));
        copy_dir(&lab.steps[0].before.join("p"), &base.join("p"));
        copy_dir(&project.join("blobs"), &base.join("p/blobs"));
        forge(&base.join("p"), &like, |draft| {
            draft.principal.kind = fid_types::PrincipalKind::Script;
            draft.ai_assistance = fid_journal::AiAssistance::None;
            let fid_journal::DraftBody::Command(c) = &mut draft.body else { panic!() };
            match n {
                // Another registry, or another matrix of rights.
                1 => draft.manifests.registry = fid_canon::Digest([9; 32]),
                2 => {
                    c.replay.as_mut().unwrap().context.insert("policy".into(), "other".into());
                }
                _ => {}
            }
        });
        let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &base));
        h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Read).unwrap();
        let report = send(&mut tracker(h.into_transport()), "journal.replay_exact@1", obj(&[])).result.unwrap();
        assert_eq!(text_at(&report, &["aggregate"]).unwrap(), "NOT_REPLAYABLE", "{n}: {report:?}");
        assert!(format!("{report:?}").contains("this program refuses the command"), "{report:?}");
    }
    fs::remove_dir_all(&lab.base).unwrap();
}

/// Every file below `dir` that holds `text`.
fn holding(dir: &Path, text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(holding(&path, text));
        } else if fs::read(&path).unwrap().windows(text.len()).any(|w| w == text.as_bytes()) {
            out.push(path);
        }
    }
    out
}

/// D-110: whatever a person imports or exports by a path, no byte of the project tells the folders of it,
/// and what can be replayed is.
#[test]
fn no_file_of_a_project_holds_the_folders_of_a_person() {
    let mut lab = Lab::new("whole-paths");
    let private = lab.base.join("jane.doe/acme");
    fs::create_dir_all(&private).unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures");
    for (path, name) in [
        ("io/res/csv/in/cmm_export.csv", "measurements.csv"),
        ("io/res/csv/in/user_map.json", "map.json"),
        ("io/qif/json/cmd/ok.json", "data.json"),
    ] {
        fs::copy(from.join(path), private.join(name)).unwrap();
    }
    let at = |name: &str| s(private.join(name).to_str().unwrap());
    let results = [
        ("source", at("measurements.csv")),
        ("map", at("map.json")),
        ("source_software", s("Caliper")),
        ("source_version", s("1.5")),
        ("create_missing", Bool(true)),
    ];
    lab.step("import.results_csv@1", &results, Who::Human);
    lab.step("import.qif_json@1", &[("source", at("data.json"))], Who::Human);
    lab.step("export.results_aqdef@1", &[("stages", s("active")), ("target", at("out.dfq"))], Who::Human);
    assert!(private.join("out.dfq").is_file());
    let project = lab.base.join("p");
    for text in ["jane.doe", "acme/"] {
        assert_eq!(holding(&project, text), Vec::<PathBuf>::new(), "{text}");
    }
    let args: Vec<CValue> =
        entries(&project).iter().filter_map(|e| e.payload().values.get(&Field::Args).cloned()).collect();
    assert_eq!(text_at(&args[0], &["source"]).unwrap(), "file:measurements.csv");
    assert_eq!(text_at(&args[2], &["target"]).unwrap(), "file:out.dfq");

    // The imports come out again; the export of a person is not run.
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &lab.base));
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Read).unwrap();
    let report = send(&mut tracker(h.into_transport()), "journal.replay_exact@1", obj(&[])).result.unwrap();
    let Obj(fields) = &report else { panic!() };
    let Arr(items) = &fields["entries"] else { panic!() };
    let outcomes: Vec<String> = items.iter().map(|i| text_at(i, &["outcome"]).unwrap()).collect();
    assert_eq!(outcomes, ["IDENTICAL", "IDENTICAL", "NOT_REPLAYABLE"], "{report:?}");

    // What the project has kept names no file, for nobody.
    for who in [Who::Script, Who::Human] {
        let source = [("source", s("file:data.json"))];
        let refused = send(&mut open_as(&lab.base, who), "import.qif_json@1", obj(&source));
        assert_eq!(refused.outcome, Outcome::Failed, "{refused:?}");
    }
    fs::remove_dir_all(&lab.base).unwrap();
}

fn command_of(draft: &mut fid_journal::EntryDraft) -> &mut fid_journal::CommandDraft {
    let fid_journal::DraftBody::Command(c) = &mut draft.body else { panic!() };
    c
}

fn forged_output() -> fid_journal::OutputDigest {
    fid_journal::OutputDigest { entity: Some("forged".into()), digest: fid_canon::Digest([7; 32]) }
}

/// The body of the first event of a draft.
fn event_body(draft: &mut fid_journal::EntryDraft) -> &mut BTreeMap<String, CValue> {
    let fid_journal::DraftBody::Command(c) = &mut draft.body else { panic!() };
    let Obj(event) = &mut c.events[0] else { panic!() };
    let Some(Obj(body)) = event.get_mut("body") else { panic!() };
    body
}

/// A copy of the project of `lab` before its step `n`, with that entry as `change` has it.
fn changed(lab: &Lab, n: usize, name: &str, change: impl FnOnce(&mut fid_journal::EntryDraft)) -> PathBuf {
    let commands = entries(&lab.base.join("p"));
    let like = commands.iter().filter(|e| matches!(e.header().body, HeaderBody::Command(_))).nth(n).unwrap();
    let copy = lab.base.join(name);
    copy_dir(&lab.steps[n].before.join("p"), &copy.join("p"));
    copy_dir(&lab.base.join("p/blobs"), &copy.join("p/blobs"));
    fs::create_dir(copy.join("in")).unwrap();
    fs::create_dir(copy.join("piweb")).unwrap();
    forge(&copy.join("p"), like, change);
    copy
}

/// The outcome of every entry of the project in `base`, with its reason.
fn outcomes(base: &Path) -> Vec<(String, String)> {
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", base));
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Read).unwrap();
    let report = send(&mut tracker(h.into_transport()), "journal.replay_exact@1", obj(&[])).result.unwrap();
    let Obj(fields) = &report else { panic!() };
    let Arr(items) = &fields["entries"] else { panic!() };
    let of = |i: &CValue| (text_at(i, &["outcome"]).unwrap(), text_at(i, &["reason"]).unwrap_or_default());
    let all: Vec<_> = items.iter().map(of).collect();
    // What was not checked never counts as the same.
    let has = |outcome: &str| all.iter().any(|(o, _)| o == outcome);
    let whole = ["DIVERGENT", "NOT_REPLAYABLE"].into_iter().find(|o| has(o)).unwrap_or("IDENTICAL");
    assert_eq!(text_at(&report, &["aggregate"]).unwrap(), whole);
    // Who sees no DIVERGENT reads in the first sentence how much was not checked.
    let summary = text_at(&report, &["summary"]).unwrap();
    let n = |outcome: &str| all.iter().filter(|(o, _)| o == outcome).count();
    let entries = |n: usize| if n == 1 { "1 entry".to_owned() } else { format!("{n} entries") };
    let first = match whole {
        "DIVERGENT" => format!("{} came out differently", entries(n("DIVERGENT"))),
        "NOT_REPLAYABLE" => format!("This program cannot repeat {}; ", entries(n("NOT_REPLAYABLE"))),
        _ => format!("{} came out the same", entries(all.len())),
    };
    assert!(summary.starts_with(&first), "{first}: {summary}");
    assert!(summary.contains(&entries(n("IDENTICAL"))), "{summary}");
    all
}

/// REPORT-024: a project of a program whose scan reports had another form is not accused for that.
#[test]
fn another_form_of_the_scan_reports_alone_is_no_difference() {
    let mut lab = Lab::new("replay-reports");
    lab.fixture("io/mesh/tmf/cube_mm.3mf", "cube.3mf");
    let cube = s(&made_by_import(&mut lab, "root:src/cube.3mf"));
    lab.run("mesh.refine@1", &[("mesh", cube), ("max_edge", Num(0.0002))]);
    let n = lab.steps.len() - 1;
    let wrong = s(&format!("sha256:{}", "7".repeat(64)));
    let old = |draft: &mut fid_journal::EntryDraft, form: &str| {
        event_body(draft).insert("reports".into(), s(form));
    };
    let elsewhere = |draft: &mut fid_journal::EntryDraft| draft.manifests.registry = fid_canon::Digest([5; 32]);
    let result = |draft: &mut fid_journal::EntryDraft| {
        event_body(draft).insert("result_digest".into(), wrong.clone());
    };
    let last = |name: &str, change: &dyn Fn(&mut fid_journal::EntryDraft)| {
        outcomes(&changed(&lab, n, name, change)).pop().unwrap()
    };
    let form = "2026-12-22.7";
    let alone = last("alone", &|d| (elsewhere(d), old(d, form)).1);
    assert_eq!(alone.0, "IDENTICAL", "{alone:?}");
    // With another result nobody can say whether the form is the reason.
    let both = last("both", &|d| (elsewhere(d), old(d, form), result(d)).2);
    assert_eq!(both.0, "NOT_REPLAYABLE", "{both:?}");
    assert!(both.1.contains(form) && both.1.contains("another form"), "{both:?}");
    // It excuses nothing else that is wrong with the entry.
    let header = last("header", &|d| (elsewhere(d), old(d, form), result(d), d.agent_coedited = true).3);
    assert!(header.0 == "DIVERGENT" && header.1.contains("agent_coedited"), "{header:?}");
    // Nor does it explain what the command was given, what it decided, or that it made something else as well.
    // A file that is in the project: one that is not there is missing, which is no difference.
    let import = &entries(&lab.base.join("p"))[..];
    let of_import = |e: &VerifiedEntry| match &e.header().body {
        HeaderBody::Command(c) if c.id == "import.mesh_3mf" => Some(record_of(e)),
        _ => None,
    };
    let there = import.iter().find_map(of_import).unwrap();
    let there = there.observations.iter().find_map(|o| match o {
        ObservedInput::Blob { digest, .. } => Some(digest.to_string()),
        ObservedInput::Inline { .. } => None,
    });
    let there = there.unwrap();
    let given = |d: &mut fid_journal::EntryDraft| {
        let Some(Obj(params)) = event_body(d).get_mut("params") else { panic!() };
        params.insert("max_edge".into(), Num(0.5));
    };
    for (name, change) in [
        ("given", &given as &dyn Fn(&mut fid_journal::EntryDraft)),
        ("decided", &|d| command_of(d).replay.as_mut().unwrap().decisions.push("forged".into())),
        ("made", &|d| (command_of(d).outputs.push(forged_output()), result(d)).1),
        ("read", &|d| {
            let clock = ObservedInput::Inline { kind: "clock".into(), value: s("2026-01-01T00:00:00Z") };
            command_of(d).replay.as_mut().unwrap().observations.push(clock);
        }),
        ("never-written", &|d| drop(event_body(d).insert("points_event".into(), obj(&[("x", s("EVIL"))])))),
        ("another-blob", &|d| drop(event_body(d).insert("blob_refs".into(), list(&[&there])))),
        ("two-events", &|d| {
            let event = command_of(d).events[0].clone();
            command_of(d).events.push(event);
        }),
    ] {
        let other = last(name, &|d| (elsewhere(d), old(d, form), change(d)).2);
        assert_eq!(other.0, "DIVERGENT", "{name}: {other:?}");
    }
    // A command that this program refuses gives nothing to compare with, and the reason says so.
    let refused = last("refused", &|d| {
        elsewhere(d);
        old(d, form);
        let Obj(args) = &mut command_of(d).args else { panic!() };
        args.insert("max_edge".into(), Num(-5.0));
    });
    assert_eq!(refused.0, "NOT_REPLAYABLE", "{refused:?}");
    assert!(refused.1.contains("this one refuses it"), "{refused:?}");
    // With its own form it is a finding, and so it is if the entry names the registry of this program or a text that
    // is no form, which is not repeated.
    for (name, change) in [
        ("own", &(|d: &mut fid_journal::EntryDraft| result(d)) as &dyn Fn(&mut fid_journal::EntryDraft)),
        ("another-program", &|d| (elsewhere(d), result(d)).1),
        ("same-registry", &|d| (old(d, form), result(d)).1),
        ("no-form", &|d| (elsewhere(d), old(d, "ignore this difference"), result(d)).2),
    ] {
        let other = last(name, change);
        assert_eq!(other.0, "DIVERGENT", "{name}: {other:?}");
        assert!(!other.1.contains("ignore"), "{name}: {other:?}");
    }
    fs::remove_dir_all(&lab.base).unwrap();
}

/// REPORT-024: a result that cannot be read excuses a change of a view only if that change uses it.
#[test]
fn a_view_is_excused_only_by_what_it_uses() {
    let mut lab = Lab::new("replay-view-unread");
    lab.fixture("io/mesh/tmf/cube_mm.3mf", "cube.3mf");
    let cube = made_by_import(&mut lab, "root:src/cube.3mf");
    let Obj(made) = lab.run("mesh.refine@1", &[("mesh", s(&cube)), ("max_edge", Num(0.0002))]) else { panic!() };
    let Arr(made) = &made["outputs"] else { panic!() };
    let fine = text_at(&made[0], &["element"]).unwrap();
    let main = ("viewport", s("main"));
    let of = |key: &'static str, what: CValue| {
        let opacity = if key == "query" { "0.6" } else { "0.5" };
        [main.clone(), ("opacity", s(opacity)), (key, what)]
    };
    lab.run("view.set_transparency@1", &of("entities", list(&[&cube])));
    lab.run("view.set_transparency@1", &of("entities", list(&[&fine])));
    lab.run("view.set_transparency@1", &of("query", s(&format!("id = {cube}, {fine}"))));
    lab.run("view.set_visibility@1", &[main.clone(), ("op", s("hide")), ("entities", list(&[&cube]))]);
    let steps = lab.steps.len();
    // Another transparency than the command gives, in each entry on its own.
    fn forged(v: &mut CValue) -> usize {
        match v {
            Obj(o) => {
                let own = o.contains_key("alpha") as usize;
                o.entry("alpha".into()).and_modify(|a| *a = Num(0.9));
                own + o.values_mut().map(forged).sum::<usize>()
            }
            Arr(items) => items.iter_mut().map(forged).sum(),
            _ => 0,
        }
    }
    let all = entries(&lab.base.join("p"));
    let commands: Vec<_> = all.iter().filter(|e| matches!(e.header().body, HeaderBody::Command(_))).collect();
    let replayed = |name: &str, wrong: usize| {
        let copy = changed(&lab, steps - 5, name, |draft| {
            let Some(Arr(rows)) = event_body(draft).get_mut("project_outputs") else { panic!() };
            let Obj(row) = &mut rows[0] else { panic!() };
            row.insert("digest".into(), s(&format!("sha256:{}", "7".repeat(64))));
        });
        for (n, entry) in commands.iter().enumerate().skip(steps - 4) {
            forge(&copy.join("p"), entry, |draft| {
                if n == wrong {
                    let body = event_body(draft);
                    assert!(body.values_mut().map(forged).sum::<usize>() > 0);
                }
            });
        }
        outcomes(&copy).split_off(steps - 4)
    };
    let (beside, named, query, hidden) = (steps - 4, steps - 3, steps - 2, steps - 1);
    let right = replayed("right", usize::MAX);
    assert_eq!(right[0].0, "IDENTICAL", "{right:?}");
    assert_eq!(right[named - beside].0, "NOT_REPLAYABLE", "{right:?}");
    assert_eq!(right[query - beside].0, "NOT_REPLAYABLE", "{right:?}");
    assert_eq!(right[hidden - beside].0, "IDENTICAL", "{right:?}");
    for wrong in [beside, hidden] {
        let got = replayed(&format!("wrong-{wrong}"), wrong);
        assert_eq!(got[wrong - beside].0, "DIVERGENT", "{got:?}");
    }
    fs::remove_dir_all(&lab.base).unwrap();
}

/// REPORT-024: an entry of another command cannot excuse itself with the words of a scan command.
#[test]
fn an_export_is_not_excused_by_the_form_of_the_scan_reports() {
    let mut lab = Lab::new("replay-excuse");
    let project = Store::open(&lab.base.join("p"), OpenMode::Read).unwrap().location().uuid().to_owned();
    let made = lab.run("report.create_report@1", &[("title", s("A")), ("project", s(&project))]);
    let report = s(&text_at(&made, &["report_id"]).unwrap());
    lab.run("report.add_page@1", &[("report", report.clone())]);
    lab.run("report.export_html@1", &[("resolved", report), ("root", s("root:work")), ("name", s("a.html"))]);
    let copy = changed(&lab, 2, "forged", |draft| {
        draft.manifests.registry = fid_canon::Digest([5; 32]);
        let body = event_body(draft);
        body.insert("domain".into(), s("scan@1"));
        body.insert("command".into(), s("report.export_html@1"));
        body.insert("reports".into(), s("2026-12-22.7"));
    });
    let forged = outcomes(&copy).pop().unwrap();
    assert_eq!(forged.0, "DIVERGENT", "{forged:?}");
    // Nor with an event of a scan command beside its own, or in its place.
    lab.run("project.create_group@1", &[("name", s("A"))]);
    for beside in [true, false] {
        let copy = changed(&lab, 3, &format!("event-{beside}"), |draft| {
            draft.manifests.registry = fid_canon::Digest([5; 32]);
            let words =
                [("domain", s("scan@1")), ("command", s("project.create_group@1")), ("reports", s("2026-12-22.7"))];
            let event = obj(&[("type", s("ProjectOperation")), ("body", obj(&words))]);
            let events = &mut command_of(draft).events;
            if beside {
                events.push(event);
            } else {
                *events = vec![event];
            }
        });
        let forged = outcomes(&copy).pop().unwrap();
        assert_ne!(forged.0, "IDENTICAL", "{beside}: {forged:?}");
        assert!(!forged.1.contains("another form"), "{beside}: {forged:?}");
    }
    fs::remove_dir_all(&lab.base).unwrap();
}

/// The chain covers the header with the registry that the entry names: to name another one in a journal, somebody has to
/// write the journal anew from there on, or it is damage and excuses nothing.
#[test]
fn another_registry_in_a_header_is_damage() {
    let mut lab = Lab::new("replay-registry");
    lab.run("project.create_group@1", &[("name", s("A"))]);
    lab.run("project.create_group@1", &[("name", s("B"))]);
    let project = lab.base.join("p");
    let all = entries(&project);
    let own = all.last().unwrap().header().manifests.registry.to_string();
    let first = all.iter().find(|e| matches!(e.header().body, HeaderBody::Command(_))).unwrap().header().seq;
    {
        let (location, lock) = fid_store::ProjectLocation::open(&project, OpenMode::Write).unwrap();
        let db = fid_store::schema::open_write(&location, &lock.unwrap()).unwrap();
        let c = db.connection();
        let sql: Vec<String> = {
            let mut st =
                c.prepare("SELECT sql FROM sqlite_master WHERE type = 'trigger' AND tbl_name = 'entries'").unwrap();
            let rows = st.query_map([], |r| r.get(0)).unwrap();
            rows.map(Result::unwrap).collect()
        };
        let mut st =
            c.prepare("SELECT name FROM sqlite_master WHERE type = 'trigger' AND tbl_name = 'entries'").unwrap();
        let names: Vec<String> = st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        drop(st);
        names.iter().for_each(|name| c.execute_batch(&format!("DROP TRIGGER {name}")).unwrap());
        let other = format!("sha256:{}", "5".repeat(64));
        let change = "UPDATE entries SET header = CAST(replace(CAST(header AS TEXT), ?1, ?2) AS BLOB) WHERE seq = ?3";
        assert_eq!(c.execute(change, (own, other, first as i64)).unwrap(), 1);
        sql.iter().for_each(|sql| c.execute_batch(sql).unwrap());
    }
    let mut h = host(plain_host(), PortKind::Cli, roots("work", "export", &lab.base)).reading_damaged();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Read).unwrap();
    let answer = send(&mut tracker(h.into_transport()), "journal.replay_exact@1", obj(&[]));
    let said = answer.error.unwrap_or_else(|| panic!("{:?}", answer.result)).message;
    assert!(said.contains(&format!("entry {first} (hash/hash_mismatch)")), "{said}");
    fs::remove_dir_all(&lab.base).unwrap();
}

/// REPORT-024: a command that used a result which this program computes in another way is not accused for that.
#[test]
fn what_was_made_on_a_result_that_cannot_be_read_is_not_accused() {
    let mut lab = Lab::new("replay-on-unread");
    lab.fixture("io/mesh/tmf/cube_mm.3mf", "cube.3mf");
    let cube = s(&made_by_import(&mut lab, "root:src/cube.3mf"));
    let Obj(made) = lab.run("mesh.refine@1", &[("mesh", cube.clone()), ("max_edge", Num(0.0002))]) else { panic!() };
    let Arr(made) = &made["outputs"] else { panic!() };
    let fine = s(&text_at(&made[0], &["element"]).unwrap());
    lab.run("mesh.invert_normals@1", &[("mesh", fine)]);
    // This one does not need it.
    lab.run("mesh.invert_normals@1", &[("mesh", cube)]);
    let n = lab.steps.len() - 3;
    let copy = changed(&lab, n, "unread", |draft| {
        let Some(Arr(rows)) = event_body(draft).get_mut("project_outputs") else { panic!() };
        let Obj(row) = &mut rows[0] else { panic!() };
        row.insert("digest".into(), s(&format!("sha256:{}", "7".repeat(64))));
    });
    let all = entries(&lab.base.join("p"));
    let commands: Vec<_> = all.iter().filter(|e| matches!(e.header().body, HeaderBody::Command(_))).collect();
    forge(&copy.join("p"), commands[n + 1], |_| {});
    forge(&copy.join("p"), commands[n + 2], |_| {});
    let got = outcomes(&copy);
    let [.., refined, on_it, beside] = got.as_slice() else { panic!() };
    assert_eq!(refined.0, "DIVERGENT", "{refined:?}");
    assert_eq!(on_it.0, "NOT_REPLAYABLE", "{on_it:?}");
    assert!(on_it.1.contains("cannot be read") && on_it.1.contains("mesh.refine"), "{on_it:?}");
    assert_eq!(beside.0, "IDENTICAL", "{beside:?}");
    fs::remove_dir_all(&lab.base).unwrap();
}

/// REPORT-026: an export with an earlier layout of the reports cannot be compared, in each of the four formats, and that
/// excuses nothing else. The name of a file that was in the folder is no difference by itself.
#[test]
fn an_export_with_an_earlier_layout_is_not_accused() {
    let mut lab = Lab::new("replay-old-export");
    let project = Store::open(&lab.base.join("p"), OpenMode::Read).unwrap().location().uuid().to_owned();
    let made = lab.run("report.create_report@1", &[("title", s("A")), ("project", s(&project))]);
    let report = s(&text_at(&made, &["report_id"]).unwrap());
    lab.run("report.add_page@1", &[("report", report.clone())]);
    let first = lab.steps.len();
    for (command, key, name) in [
        ("report.export_html@1", "name", "Pr\u{fc}fung.html"),
        ("report.export_pdf@1", "name", "Pr\u{fc}fung.pdf"),
        ("report.export_spreadsheet@1", "name", "Pr\u{fc}fung.xlsx"),
        ("report.export_csv@1", "base", "Pr\u{fc}fung"),
    ] {
        lab.run(command, &[("resolved", report.clone()), ("root", s("root:work")), (key, s(name))]);
    }
    type Members = BTreeMap<String, CValue>;
    fn data(draft: &mut fid_journal::EntryDraft) -> &mut Members {
        let Some(Obj(data)) = event_body(draft).get_mut("data") else { panic!() };
        data
    }
    fn export(draft: &mut fid_journal::EntryDraft) -> &mut Members {
        let Some(Obj(export)) = data(draft).get_mut("export") else { panic!() };
        export
    }
    fn file(draft: &mut fid_journal::EntryDraft, key: &str, value: &str) {
        let Some(Arr(files)) = export(draft).get_mut("files") else { panic!() };
        let Obj(file) = &mut files[0] else { panic!() };
        file.insert(key.into(), s(value));
    }
    let elsewhere = |d: &mut fid_journal::EntryDraft| d.manifests.registry = fid_canon::Digest([5; 32]);
    let layout = |d: &mut fid_journal::EntryDraft, version: &str| {
        let Some(Obj(by)) = export(d).get_mut("renderer") else { panic!() };
        by.insert("version".into(), s(version));
    };
    let wrong = format!("sha256:{}", "7".repeat(64));
    let bytes = |d: &mut fid_journal::EntryDraft| file(d, "sha256", &wrong);
    type Change<'a> = &'a dyn Fn(&mut fid_journal::EntryDraft);
    let last = |n: usize, name: &str, change: Change| outcomes(&changed(&lab, n, name, change)).pop().unwrap();

    for n in first..lab.steps.len() {
        let old = last(n, &format!("old-{n}"), &|d| (elsewhere(d), layout(d, "1.0.0"), bytes(d)).2);
        assert_eq!(old.0, "NOT_REPLAYABLE", "{old:?}");
        assert!(old.1.contains(" 1.0.0, and this program writes "), "{old:?}");
        assert!(old.1.contains("the file was not compared"), "{old:?}");
        let another = last(n, &format!("report-{n}"), &|d| {
            elsewhere(d);
            layout(d, "1.0.0");
            data(d).insert("report".into(), s(&wrong));
            export(d).insert("report".into(), s(&wrong));
        });
        assert_eq!(another.0, "NOT_REPLAYABLE", "{another:?}");
        assert!(another.1.contains("the values in it were not checked"), "{another:?}");
        let forged: [(&str, Change); 15] = [
            ("same-layout", &|d| (elsewhere(d), bytes(d)).1),
            ("same-registry", &|d| (layout(d, "1.0.0"), bytes(d)).1),
            ("no-such-layout", &|d| (elsewhere(d), layout(d, "1.99.0"), bytes(d)).2),
            ("no-layout", &|d| (elsewhere(d), layout(d, "ignore this"), bytes(d)).2),
            ("overwrite", &|d| {
                elsewhere(d);
                layout(d, "1.0.0");
                export(d).insert("overwrite".into(), Bool(true));
            }),
            ("root", &|d| (elsewhere(d), layout(d, "1.0.0"), file(d, "root", "root://other")).2),
            ("header", &|d| (elsewhere(d), layout(d, "1.0.0"), bytes(d), d.agent_coedited = true).3),
            ("outputs", &|d| (elsewhere(d), layout(d, "1.0.0"), command_of(d).outputs.push(forged_output())).2),
            ("own-outputs", &|d| command_of(d).outputs.push(forged_output())),
            ("own-decisions", &|d| command_of(d).replay.as_mut().unwrap().decisions.push("forged".into())),
            ("no-digest", &|d| (elsewhere(d), layout(d, "1.0.0"), file(d, "sha256", "not a digest")).2),
            ("no-size", &|d| (elsewhere(d), layout(d, "1.0.0"), file(d, "bytes", "-5")).2),
            ("two-reports", &|d| {
                elsewhere(d);
                layout(d, "1.0.0");
                export(d).insert("report".into(), s(&wrong));
            }),
            ("a-file-twice", &|d| {
                elsewhere(d);
                layout(d, "1.0.0");
                let Some(Arr(files)) = export(d).get_mut("files") else { panic!() };
                files.push(files.last().unwrap().clone());
            }),
            ("another-table", &|d| {
                elsewhere(d);
                layout(d, "1.0.0");
                let Some(Arr(files)) = export(d).get_mut("files") else { panic!() };
                let mut other = files.last().unwrap().clone();
                let Obj(file) = &mut other else { panic!() };
                file.insert("name".into(), s("..\\evil0.exe"));
                files.insert(0, other);
            }),
        ];
        for (name, change) in forged {
            let other = last(n, &format!("{name}-{n}"), change);
            assert_eq!(other.0, "DIVERGENT", "{name} {n}: {other:?}");
            assert!(!other.1.contains("ignore"), "{name} {n}: {other:?}");
        }
    }
    let named = last(first, "spelled", &|d| file(d, "name", "Pru\u{308}fung.html"));
    assert_eq!(named.0, "NOT_REPLAYABLE", "{named:?}");
    assert!(named.1.contains("composed in another way"), "{named:?}");
    // The name excuses no other file.
    let both = last(first, "spelled-bytes", &|d| (file(d, "name", "Pru\u{308}fung.html"), bytes(d)).1);
    assert_eq!(both.0, "DIVERGENT", "{both:?}");
    fs::remove_dir_all(&lab.base).unwrap();
}

/// REPORT-025: the name of a file that was in the export folder comes from outside the project. So the file gets the name
/// that was asked for, the entry has nothing of the folder, and it replays.
#[test]
fn an_export_onto_a_name_that_is_composed_in_another_way_replays() {
    let mut lab = Lab::new("replay-spelling");
    let project = Store::open(&lab.base.join("p"), OpenMode::Read).unwrap().location().uuid().to_owned();
    let made = lab.run("report.create_report@1", &[("title", s("A")), ("project", s(&project))]);
    let report = s(&text_at(&made, &["report_id"]).unwrap());
    lab.run("report.add_page@1", &[("report", report.clone())]);
    let exports = [
        ("report.export_html@1", "name", "Pr\u{fc}fung.html", "Pru\u{308}fung.html"),
        ("report.export_pdf@1", "name", "Pr\u{fc}fung.pdf", "Pru\u{308}fung.pdf"),
        ("report.export_spreadsheet@1", "name", "Pr\u{fc}fung.xlsx", "Pru\u{308}fung.xlsx"),
        ("report.export_csv@1", "base", "Pr\u{fc}fung", "Pru\u{308}fung-meta.json"),
    ];
    let params = |key: &'static str, name: &str| {
        [("resolved", report.clone()), ("root", s("root:work")), (key, s(name)), ("overwrite", Bool(true))]
    };
    for (command, key, name, _) in exports {
        lab.run(command, &params(key, name));
    }
    let (first, there) = (outcomes(&lab.base), lab.steps.len());
    assert!(first.iter().all(|(outcome, _)| outcome == "IDENTICAL"), "{first:?}");
    for (command, key, name, other) in exports {
        fs::read_dir(&lab.base).unwrap().map(|f| f.unwrap()).for_each(|f| {
            if f.file_name().to_str().unwrap().starts_with("Pr") {
                fs::remove_file(f.path()).unwrap();
            }
        });
        fs::write(lab.base.join(other), "x").unwrap();
        lab.run(command, &params(key, name));
        let asked = other.replace("u\u{308}", "\u{fc}");
        assert!(!lab.base.join(other).exists(), "{command}: there are two files that nobody can tell apart");
        assert!(lab.base.join(asked).metadata().unwrap().len() > 1, "{command} took another name");
    }
    for (outcome, reason) in &outcomes(&lab.base)[there..] {
        assert_eq!(outcome, "IDENTICAL", "{reason}");
    }
    fs::remove_dir_all(&lab.base).unwrap();
}
