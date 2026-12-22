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
use fid_compose::observe::{
    with_recorded, Mismatch, AUDITED, EXTERNAL_FILE, JOURNAL_TAIL, OTHER_PROJECTS, REPLAYED, UNAUDITED,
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
    ReplayRecord::from_value(&entry.payload.values[&Field::Replay]).unwrap()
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
            // The seed of a D2 command is one of its arguments.
            assert!(matches!(c.determinism.as_str(), "D0" | "D2"), "{} is {:?}", c.id, c.determinism);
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

/// Whether the command of `entry` read the journal. What it recorded of it must be true.
fn check_tail(all: &[VerifiedEntry], entry: &VerifiedEntry, record: &ReplayRecord) -> bool {
    let reads: Vec<_> = record.observations.iter().filter(|o| o.kind() == JOURNAL_TAIL).collect();
    // The newest entry before the command, or before the session header that came with it.
    let at = all.iter().position(|e| e.header.hash == entry.header.hash).unwrap();
    let headed = matches!(all[at - 1].header.body, HeaderBody::SessionHeader(_));
    let before = all[..at - usize::from(headed)].last().map_or(CValue::Null, |e| s(&e.header.hash.to_string()));
    for read in &reads {
        let ObservedInput::Inline { value, .. } = read else { panic!() };
        assert_eq!(*value, before, "{:?}", entry.header.body);
    }
    !reads.is_empty()
}

/// What the entries of `lab` lack, by command. Fails if a command without a gap cannot be
/// replayed exactly.
fn check(lab: &Lab) -> BTreeMap<String, BTreeSet<String>> {
    let project = lab.base.join("p");
    // The sources of the imports are gone: only the copies are left.
    fs::remove_dir_all(lab.base.join("in")).unwrap();
    let all = entries(&project);
    let states: Vec<_> =
        all.iter().filter(|e| matches!(e.header.body, HeaderBody::Command(_) | HeaderBody::HeadMove(_))).collect();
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
        // A second session of a person puts another upgrade before its command, and the command
        // would notice.
        if check_tail(&all, entry, &record) && step.who != Who::Script {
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
            // Its own entry must not pass for one with every input.
            assert_eq!(redone.gaps, [REPLAYED.to_string()].into(), "{name}");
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
    find(&last.payload.values[&Field::Events], kind).unwrap()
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
        let step = Step {
            command: step.command.clone(),
            params: step.params.clone(),
            before: lab.base.join("again"),
            who: Who::Script,
        };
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
    l.run("cloud.register_global@1", &[("scans", Arr(scans)), ("max_corr_distance", n(0.002)), accept]);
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

/// What only a person does: the policy of a branch and a form map that they adopt.
#[test]
fn commands_of_people_replay_from_their_entries() {
    let mut lab = Lab::new("replay-people");
    lab.fixture("mig/templ/map/acme-form.xlsx", "blank.xlsx");
    lab.fixture("mig/templ/map/bindings.json", "bindings.json");
    let form = [("name", s("qa")), ("form", s("root:src/blank.xlsx")), ("bindings", s("root:src/bindings.json"))];
    let form = lab.run("migrate.import_form@1", &form);
    let of = |key: &str| s(&text_at(&form, &[key]).unwrap());
    let adopt = [("template", of("template_version")), ("expected_digest", of("form_map_digest"))];
    lab.step("migrate.adopt_form_map@1", &adopt, Who::Human);
    let session = [("agent_session", s("a1")), ("allow", Bool(true))];
    lab.step("journal.set_branch_coediting@1", &[&[("branch", s("main"))], &session[..]].concat(), Who::Human);
    lab.step("journal.protect_branch@1", &[("branch", s("main"))], Who::Human);
    // The timing of a study needs the store of the acceptance tests in the project.
    let project = lab.base.join("p");
    fs::create_dir_all(project.join("acceptance/store")).unwrap();
    fs::write(project.join("acceptance/suite.json"), "{}").unwrap();
    lab.fixture("flow/study/valid.json", "study.json");
    lab.step("accept.import_timing@1", &[("source", s("root:src/study.json"))], Who::Human);
    assert_eq!(check(&lab), BTreeMap::new());
    fs::remove_dir_all(&lab.base).unwrap();
}

/// `CORE.JRN.ERASE` AC-1 to AC-4: a person erases the copy of a private source file. The journal says
/// so and verifies, the import can no longer be replayed, and nothing else can be erased.
#[test]
fn a_person_erases_the_copy_of_a_source_file() {
    const VERIFY: &str = "journal.verify_chain@1";
    let mut lab = Lab::new("replay-erase");
    lab.fixture("io/qif/json/cmd/ok.json", "data.json");
    lab.run("import.qif_json@1", &[("source", s("root:src/data.json"))]);
    let project = lab.base.join("p");
    let imported = entries(&project).pop().unwrap();
    let file = record_of(&imported).blobs().into_iter().next().unwrap();
    let file = fid_types::Digest::from_bytes(file);
    let path = Store::open(&project, OpenMode::Read).unwrap().blobs().path_of(&file);
    let state = |base: &Path| {
        let CValue::Obj(v) = send(&mut open(base), VERIFY, obj(&[])).result.unwrap() else { panic!() };
        let CValue::Obj(checked) = &v["checked"] else { panic!() };
        (v["ok"].clone(), v["complete"].clone(), checked["erased"].clone())
    };
    let whole = (Bool(true), Bool(true), s("0"));
    assert_eq!(state(&lab.base), whole);

    // A payload, a blob that nothing references, and a blob that the state uses are refused, and so is
    // everybody who is not a person. A dry run removes nothing.
    let base = lab.base.clone();
    let erase = |who: Who, blob: &str| {
        let params = [("blob", s(blob)), ("reason", s("private"))];
        let e = send(&mut open_as(&base, who), "journal.erase_blob@1", obj(&params));
        (e.outcome, e.error.map(|e| e.code))
    };
    let sql = |sql: &str| -> String {
        let store = Store::open(&project, OpenMode::Read).unwrap();
        store.read(|c| c.query_row(sql, [], |r| r.get(0))).unwrap()
    };
    let payload = sql("SELECT digest FROM entry_blobs WHERE role = 'payload' LIMIT 1");
    use fid_surface::ErrorCode::{NotFound, PolicyRefused, PreconditionFailed};
    assert_eq!(erase(Who::Human, &payload), (Outcome::Failed, Some(PreconditionFailed)));
    let unknown = format!("sha256:{}", "ab".repeat(32));
    assert_eq!(erase(Who::Human, &unknown), (Outcome::Failed, Some(NotFound)));
    assert_eq!(erase(Who::Script, file.as_str()), (Outcome::Failed, Some(PolicyRefused)));
    // An agent can only ask. Here not even that: nothing gives its session a client name.
    let roots = roots("work", "export", &base);
    let mut agent = host(confirming_host(), PortKind::Mcp, roots);
    agent.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    let params = obj(&[("blob", s(file.as_str())), ("reason", s("private"))]);
    let asked = send(&mut tracker(agent.into_transport()), "journal.erase_blob@1", params.clone());
    assert!(asked.outcome != Outcome::Committed && asked.outcome != Outcome::Computed, "{asked:?}");
    let mut t = open_as(&base, Who::Human);
    let id = fid_types::CommandId::parse("journal.erase_blob@1").unwrap();
    let id = t.submit_dry_run(id, params, std::time::Duration::from_secs(60)).unwrap();
    t.pump(&mut ());
    assert_eq!(t.take(id).unwrap().envelope.outcome, Outcome::DryRun);
    drop(t);
    assert!(path.exists());
    assert_eq!(state(&lab.base), whole);

    // The same bytes deleted by hand are missing, not erased.
    let bytes = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    assert_eq!(state(&lab.base).0, Bool(false));
    fs::write(&path, &bytes).unwrap();

    let params = [("blob", s(file.as_str())), ("reason", s("private"))];
    let result = lab.step("journal.erase_blob@1", &params, Who::Human);
    let entry = s(&imported.header.hash.to_string());
    assert_eq!(result, obj(&[("blob", s(file.as_str())), ("entries", Arr(vec![entry]))]));
    assert!(!path.exists());
    assert_eq!(state(&lab.base), (Bool(true), Bool(false), s("1")));
    let all = entries(&project);
    let last = all.last().unwrap();
    let HeaderBody::Command(c) = &last.header.body else { panic!() };
    assert_eq!(c.outputs, [fid_journal::OutputDigest::deleted(format!("blob:{file}"))]);
    let record = record_of(last);
    assert!(record.is_complete() && check_tail(&all, last, &record));

    // A replay names the file that is gone, and does not run the import.
    {
        use fid_replay::{preflight, CommandCatalog, KernelSource, MissingKind, Span, SpanSource};
        struct NoKernels;
        impl KernelSource for NoKernels {
            fn has(&self, _: &fid_types::Digest) -> bool {
                false
            }
        }
        let store = Store::open(&project, OpenMode::Read).unwrap();
        let source = fid_replay::StoreSpanSource::from_store(&store);
        let seq = imported.header.seq;
        let steps = source.entries(&Span::new("main", seq, seq).unwrap()).unwrap();
        let span = fid_replay::span_to_recorded_span(&steps).unwrap();
        let blobs = fid_replay::StoreBlobSource::new(store.blobs());
        let missing = preflight(&span, &blobs, &CommandCatalog::new(&[], &[]).unwrap(), &NoKernels);
        let gone: Vec<_> = missing.iter().filter(|m| m.kind == MissingKind::Blob).collect();
        assert_eq!(
            gone.iter().map(|m| (m.id.as_str(), &m.steps[..])).collect::<Vec<_>>(),
            [(file.as_str(), &[seq][..])]
        );
        assert!(!missing.iter().any(|m| m.kind == MissingKind::Record), "the record itself is whole: {missing:?}");
    }

    // The project can still be saved under another name, and the copy says the same of the file.
    fs::create_dir_all(lab.base.join("copies")).unwrap();
    copy_project(&project, &lab.base.join("copies"));
    let copy = Store::open(&lab.base.join("copies/p"), OpenMode::Read).unwrap();
    let report = fid_journal::verify_store(&copy, "record", &Default::default()).unwrap();
    assert_eq!((report.ok(), report.complete(), report.checked.erased), (true, false, 1));
    drop(copy);

    // The removal was interrupted after the commit: the verification says so, and the command can be
    // run again.
    fs::write(&path, &bytes).unwrap();
    assert_eq!(state(&lab.base), (Bool(true), Bool(false), s("0")));
    assert_eq!(erase(Who::Human, file.as_str()).0, Outcome::Committed);
    assert!(!path.exists());
    assert_eq!(state(&lab.base), (Bool(true), Bool(false), s("1")));

    // A file that the state uses: the timing of a study is read again whenever the project is opened.
    lab.fixture("flow/study/valid.json", "study.json");
    fs::create_dir_all(project.join("acceptance/store")).unwrap();
    fs::write(project.join("acceptance/suite.json"), "{}").unwrap();
    lab.step("accept.import_timing@1", &[("source", s("root:src/study.json"))], Who::Human);
    let used = record_of(&entries(&project).pop().unwrap()).blobs().into_iter().next().unwrap();
    let params = [("blob", s(fid_types::Digest::from_bytes(used).as_str())), ("reason", s("private"))];
    let refused = send(&mut open_as(&lab.base, Who::Human), "journal.erase_blob@1", obj(&params));
    assert_eq!(refused.error.unwrap().code, PreconditionFailed);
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
        entries(&settings).iter().filter(|e| e.payload.values.contains_key(&Field::Replay)).map(record_of).collect();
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
    ("align.create_group@1", NO_ALIGNMENTS),
    ("align.edit_group@1", NO_ALIGNMENTS),
    ("align.delete_alignment@1", NO_ALIGNMENTS),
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
    ("report.set_header_ppap@1", "it needs the revisions of parts, which `fid` supplies to no project"),
    ("view.reject_proposal@1", "there is no proposal: `fid` binds no client name, so an agent cannot commit"),
];
const NO_ALIGNMENTS: &str = "it needs alignments and measurements that a host supplies; `fid` supplies none";
const NO_KERNEL_INPUTS: &str = "it needs geometry that a host supplies; `fid` supplies none";
const NO_CAD: &str = "it needs a CAD body, and no import of `fid` makes one";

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
        let run = called || fit;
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
