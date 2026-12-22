//! Acceptance tests of SCAN.CMP.CPT, and of the points and labels of SCAN.THK.TFIELD (AC-3),
//! SCAN.EDGE.EDEV (AC-3) and SCAN.CMP.LABEL (REQ-002). The parts have closed-form truth; the
//! mapping-table rows are synthetic test rows and read no standard.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../../fid-scan-cmd/tests/synth/mod.rs"]
mod synth;
use fid_canon::CValue as V;
use fid_gdt::chars::cmds::GdtState;
use fid_gdt::chars::dprof::{CharId, KeyVocabulary};
use fid_gdt::chars::interp::RegisterView;
use fid_gdt::chars::qpid::CounterRng;
use fid_gdt::chars::record::{ResultRecord, RunId};
use fid_gdt::chars::spec::{load_project, PlanId};
use fid_gdt::dmt_flow::status::{JournalExtract, JOURNAL_SCHEMA};
use fid_geo_frame::{Rigid, Transform};
use fid_geo_types::{FrameRef, Mesh};
use fid_gps::dmt::DmtTable;
use fid_io_reg::Principal;
use fid_kunc::{EvidenceClass, Expanded, Method, ModelRef, PrincipalKind, StatementParts, UncertaintyStatement};
use fid_replay::ReplayOutcome;
use fid_scan_cmd::{Element, Project};
use fid_scan_cpt::{command_defs, Env, Error, State};
use fid_types::Digest;
use fid_uuid::Uuid;
use std::collections::{BTreeMap, BTreeSet};
use synth::*;

type V3 = [f64; 3];
const RULE: &str = "--decision-rule dr:simple-acceptance@1";
const SCAN_FRAME: FrameRef = FrameRef::from_bytes([2; 16]);

fn read(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/../../fixtures/gdt/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// The state with what the commands read beside it.
struct World {
    state: State,
    first: State,
    table: DmtTable,
    register: RegisterView,
    statements: BTreeMap<CharId, UncertaintyStatement>,
    plans: BTreeSet<PlanId>,
    ids: CounterRng,
}

/// The synthetic table with its row for `deviation` and the same row for `thickness`.
fn table() -> DmtTable {
    let mut base = fid_canon::parse(&read("dmt/synthetic_table_v1.json")).unwrap();
    let extra = String::from_utf8(read("dim/ptdev_table.json")).unwrap();
    let V::Obj(o) = &mut base else { panic!() };
    let Some(V::Arr(rows)) = o.get_mut("rows") else { panic!() };
    for characteristic in ["deviation", "thickness"] {
        let one = fid_canon::parse(extra.replace("deviation", characteristic).as_bytes()).unwrap();
        rows.extend(list(field(&one, "rows")).iter().cloned());
    }
    DmtTable::from_value(&base).unwrap()
}

impl World {
    /// `plan-1` hands a governing spec to its characteristics, `plan-2` has none.
    fn new(project: Project) -> World {
        let v = fid_canon::parse(&read("dprof/vocabulary.json")).unwrap();
        let vocabulary = KeyVocabulary::new(list(field(&v, "keys")).iter().map(string)).unwrap();
        let (specs, dprof) = load_project(&read("spec/plan_asme.fidproj"), &vocabulary).unwrap();
        let state = State::new(project, GdtState::new(specs, dprof));
        let journal = format!(r#"{{"entries":[],"schema":"{JOURNAL_SCHEMA}"}}"#);
        World {
            first: state.clone(),
            state,
            table: table(),
            register: RegisterView::none(&JournalExtract::load(journal.as_bytes()).unwrap()),
            statements: BTreeMap::new(),
            plans: ["plan-1", "plan-2"].iter().map(|p| PlanId::parse(p).unwrap()).collect(),
            ids: CounterRng::new(37, 1_700_000_000_000),
        }
    }
    fn run(&mut self, line: &str) -> Result<V, Error> {
        self.run_as(Principal::Human, line)
    }
    fn run_as(&mut self, who: Principal, line: &str) -> Result<V, Error> {
        let env = Env {
            table: Some(&self.table),
            register: &self.register,
            statements: &self.statements,
            plans: &self.plans,
        };
        let words: Vec<&str> = line.split_whitespace().collect();
        self.state.invoke_cli(&env, &mut self.ids, who, &words)
    }
    /// The IDs of the points a command creates.
    fn create(&mut self, line: &str) -> Vec<String> {
        let out = self.run(line).unwrap();
        list(field(&out, "outputs")).iter().map(|v| string(v).to_owned()).collect()
    }
    fn declare(&mut self, point: &str, expanded: f64) {
        let mut p = StatementParts::new(EvidenceClass::Uec1);
        p.method = Some(Method::Declared);
        p.unit = Some("si:m".into());
        p.expanded = Some(Expanded { value: expanded, k: 2. });
        let digest = Digest::from_bytes([7; 32]);
        p.model = Some(ModelRef { id: "um:declared".into(), semver: "1.0.0".into(), digest });
        p.provenance.principal = Some("person:qa".into());
        p.provenance.principal_kind = Some(PrincipalKind::Human);
        self.statements.insert(CharId::parse(point).unwrap(), UncertaintyStatement::new(p).unwrap());
    }
    fn record(&self, report: &V, point: &str) -> &ResultRecord {
        let run = RunId::parse(string(field(report, "run"))).unwrap();
        self.state.results.get(Principal::Human, &run, &CharId::parse(point).unwrap()).unwrap()
    }
    /// Every event runs again on the first state with the recorded bytes and records.
    fn replays(&self) {
        let env = Env {
            table: Some(&self.table),
            register: &self.register,
            statements: &self.statements,
            plans: &self.plans,
        };
        let mut again = self.first.clone();
        for event in &self.state.journal {
            assert_eq!(again.replay(&env, event), ReplayOutcome::Identical);
        }
        assert_eq!(again.journal, self.state.journal);
        assert_eq!(again.results.len(), self.state.results.len());
        // Another tolerance in the parameters than in the characteristic made from them.
        let first = String::from_utf8(self.state.journal[0].clone()).unwrap();
        if let Some(at) = first.rfind("\"upper\":") {
            let edited = format!("{}\"upper\":1{}", &first[..at], &first[at + 8..]);
            assert_eq!(self.first.clone().replay(&env, edited.as_bytes()), ReplayOutcome::Divergent);
        }
    }
}
fn row<'a>(report: &'a V, point: &str) -> &'a V {
    list(field(report, "points")).iter().find(|r| string(field(r, "char")) == point).unwrap()
}

// ------------------------------------------------------------------ the box

const SIDE: f64 = 0.1;
/// Outward normal, first and second axis of the six faces, the +x face first.
const FACES: [[V3; 3]; 6] = [
    [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
    [[-1., 0., 0.], [0., 0., 1.], [0., 1., 0.]],
    [[0., 1., 0.], [0., 0., 1.], [1., 0., 0.]],
    [[0., -1., 0.], [1., 0., 0.], [0., 0., 1.]],
    [[0., 0., 1.], [1., 0., 0.], [0., 1., 0.]],
    [[0., 0., -1.], [0., 1., 0.], [1., 0., 0.]],
];
/// The point of face `f` at `u`, `v` from its middle and `out` above it; the box is centred at zero.
fn on([n, a, b]: [V3; 3], u: f64, v: f64, out: f64) -> V3 {
    std::array::from_fn(|k| n[k] * (0.5 * SIDE + out) + u * a[k] + v * b[k])
}

/// `cpt_box_offset`: the box as CAD, and a scan of it with the +x face 0.20 mm further out, seed 37,
/// 2 mm between points and 0.1 um of noise. The scan has its own frame; the alignment is element 3.
/// Element 4 is a clean one with normals as a cloud, element 5 places the box's own axes.
fn box_offset(put: fn(V3) -> V3) -> World {
    let corner = |x: f64, y: f64, z: f64| put([x, y, z].map(|v| v * SIDE));
    let corners: Vec<V3> = (0..8)
        .map(|i| {
            let s = |bit: usize| if i & bit == 0 { -0.5 } else { 0.5 };
            corner(s(1), s(2), s(4))
        })
        .collect();
    let faces = [[1, 3, 7, 5], [0, 4, 6, 2], [2, 6, 7, 3], [0, 1, 5, 4], [4, 5, 7, 6], [0, 2, 3, 1]];
    let body = planar_body(&corners, &faces.map(|f| f.to_vec()));
    let (s, c) = 0.7f64.sin_cos();
    let pose = Rigid::new([[c, 0., s], [0., 1., 0.], [-s, 0., c]], [0.3, -0.2, 0.05]).unwrap();
    let back = Transform::Rigid(pose).inverse().unwrap();
    let mut rng = Rng(37);
    let (mut points, mut normals, mut triangles) = (Vec::new(), Vec::new(), Vec::new());
    let n = 50usize;
    for (k, f) in FACES.into_iter().enumerate() {
        let first = points.len() as u64;
        for i in 0..(n + 1) * (n + 1) {
            let (i, j) = (i % (n + 1), i / (n + 1));
            let inner = i > 0 && i < n && j > 0 && j < n;
            let mut at = |i: usize| {
                let shift = if inner { 0.3 * (rng.uniform() - 0.5) } else { 0. };
                SIDE * ((i as f64 + shift) / n as f64 - 0.5)
            };
            let (u, v) = (at(i), at(j));
            let out = if k == 0 { 0.0002 } else { 0. } + 1e-7 * rng.normal();
            points.push(back.apply_point(&put(on(f, u, v, out))).unwrap());
            normals.push(back.apply_dir(&put(f[0])).unwrap());
        }
        for j in 0..n {
            for i in 0..n {
                let at = |i: usize, j: usize| first + (j * (n + 1) + i) as u64;
                triangles.push([at(i, j), at(i + 1, j), at(i + 1, j + 1)]);
                triangles.push([at(i, j), at(i + 1, j + 1), at(i, j + 1)]);
            }
        }
    }
    let mut p = Project::default();
    p.elements.insert(id(1), Element::Cad { body: Box::new(body), frame: FRAME });
    p.elements.insert(id(2), mesh(Mesh::from_points(SCAN_FRAME, &points, &triangles).unwrap()));
    p.elements.insert(id(3), Element::Alignment { from: SCAN_FRAME, to: FRAME, pose });
    let Element::Cloud(c) = oriented(&points, &normals) else { panic!() };
    let (_, buffer, attrs) = c.data.as_ref().clone().into_parts();
    let c = fid_geo_types::PointCloud::new(SCAN_FRAME, buffer, attrs).unwrap();
    p.elements.insert(id(4), Element::Cloud(Box::new(fid_scan_cmd::Cloud::new(c))));
    let [x, y, z] = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]].map(put);
    let axes = Rigid::new(std::array::from_fn(|r| [x[r], y[r], z[r]]), [0.; 3]).unwrap();
    p.elements.insert(id(5), Element::Alignment { from: FrameRef::from_bytes([5; 16]), to: FRAME, pose: axes });
    World::new(p)
}
fn comma(v: &[f64]) -> String {
    v.iter().map(f64::to_string).collect::<Vec<_>>().join(",")
}
fn place(at: V3, direction: V3) -> String {
    let nominal = id(1);
    format!(
        "compare point-create --plan plan-1 --nominal {nominal} --position {} --direction {}",
        comma(&at),
        comma(&direction)
    )
}
const TOLERANCE: &str = "--upper 0.10mm --lower -0.10mm --search-radius 2mm";
fn same(q: V3) -> V3 {
    q
}

#[test]
fn an_offset_face_is_measured_and_decided_only_with_an_uncertainty() {
    for put in [same, turned] {
        let mut w = box_offset(put);
        let [plus, minus] = [0, 1].map(|k| (put(on(FACES[k], 0.0111, -0.0203, 0.)), put(FACES[k][0])));
        let points: Vec<String> = [plus, minus]
            .iter()
            .map(|(at, n)| w.create(&format!("{} {TOLERANCE} {RULE} --name p1", place(*at, *n))).remove(0))
            .collect();
        // The axis of the box frame, the axis of the part frame, and a point far from any data.
        let axis = format!("{} {TOLERANCE} --type axis_x", place(plus.0, plus.1));
        let own = w.create(&format!("{axis} --frame {}", id(5))).remove(0);
        let part = w.create(&axis).remove(0);
        let away = std::array::from_fn(|k| plus.0[k] + 0.01 * plus.1[k]);
        let far = w.create(&format!("{} {TOLERANCE} {RULE}", place(away, plus.1))).remove(0);

        let all = format!("--points {} {} {own} {part} {far}", points[0], points[1]);
        let first = format!("compare point-evaluate {all} --actual {} --alignment {} --json", id(2), id(3));
        let report = w.run(&first).unwrap();
        for (point, want) in [(&points[0], 0.0002), (&points[1], 0.)] {
            let r = w.record(&report, point);
            assert!((r.value().value() - want).abs() < 1e-6, "{}", r.value().value());
            assert_eq!((r.value().unit(), r.evaluation_basis().wire()), ("si:m", "POINTS"));
            assert_eq!(r.uncertainty().class(), EvidenceClass::Uec0);
            assert_eq!((r.decision().outcome(), r.decision().reason()), ("NOT_DECIDABLE", Some("u_missing")));
            assert_eq!(r.algorithm().as_str(), "scan.cmp_dev.normal@1.0.0");
            assert_eq!(r.dmt_row().unwrap().as_str(), "dmt:asme/deviation/none@1");
            assert!(r.operator_chain_digest().is_some() && r.dmt_digest() == Some(w.table.digest()));
            assert_eq!(r.interpretation().as_str(), "provisional");
            assert_eq!(num(field(row(&report, point), "value")), r.value().value());
            assert_eq!(string(field(row(&report, point), "record")), r.digest().as_str());
        }
        // Along the axis of the box it is the whole deviation, along that of the part its x component.
        let value = |p: &str| w.record(&report, p).value().value();
        assert!((value(&own) - 0.0002).abs() < 1e-6);
        assert!((value(&part) - 0.0002 * plus.1[0]).abs() < 1e-6);
        assert_eq!(w.record(&report, &own).decision().reason(), Some("no_rule_bound"));
        // No data: listed, without a value and without a record.
        let missing = row(&report, &far);
        assert_eq!(
            (string(field(missing, "decision")), string(field(missing, "reason"))),
            ("NOT_DECIDABLE", "no_match")
        );
        assert_eq!((field(missing, "value"), field(missing, "record")), (&V::Null, &V::Null));
        assert_eq!(w.state.results.len(), 4);
        w.replays();

        // One record per point and run.
        assert_eq!(w.run(&first).unwrap_err().code(), "duplicate_result");
        // The same with a declared expanded uncertainty of 10 um, now on the cloud as well.
        points.iter().for_each(|p| w.declare(p, 1e-5));
        w.first = w.state.clone();
        w.first.journal.clear();
        w.state.journal.clear();
        for (actual, run) in [(2, "second"), (4, "cloud")] {
            let line = format!(
                "compare point-evaluate --points {} {} --actual {} --alignment {} --run {run}",
                points[0],
                points[1],
                id(actual),
                id(3)
            );
            let report = w.run(&line).unwrap();
            for (point, outcome) in points.iter().zip(["NONCONFORMS", "CONFORMS"]) {
                let r = w.record(&report, point);
                assert_eq!((r.decision().outcome(), r.uncertainty().class()), (outcome, EvidenceClass::Uec1));
                assert!(r.uncertainty().is_claimed());
            }
        }
        w.replays();
    }
}

/// A point named by a CAD face and its parameters lies on the face and looks out of the part.
#[test]
fn a_point_on_a_cad_face_reads_the_same() {
    for put in [same, turned] {
        let mut w = box_offset(put);
        let Element::Cad { body, .. } = &w.state.project.elements[&id(1)] else { panic!() };
        let face = body.faces()[0].id().to_string();
        // The plane of a face starts at its first corner and runs along its first edge.
        let line =
            format!("compare point-create --plan plan-1 --nominal {} --face {face} --uv 0.03,0.04 {TOLERANCE}", id(1));
        let point = w.create(&line).remove(0);
        let report = w
            .run(&format!("compare point-evaluate --points {point} --actual {} --alignment {}", id(2), id(3)))
            .unwrap();
        assert!((num(field(row(&report, &point), "value")) - 0.0002).abs() < 1e-6);
        // The label holds the value bit for bit, and no value when the point has none.
        let mut p = w.state.project.clone();
        let label = cli(&mut p, &format!("compare point-add-label --source {point}")).unwrap();
        assert_eq!(num(field(&label.1, "value")).to_bits(), w.record(&report, &point).value().value().to_bits());
        let anchor: Vec<f64> = list(field(&label.1, "anchor")).iter().map(num).collect();
        let want = put([0.05, -0.05, -0.05]);
        let along = put([0., 1., 0.]);
        let up = put([0., 0., 1.]);
        for k in 0..3 {
            assert!((anchor[k] - (want[k] + 0.03 * along[k] + 0.04 * up[k])).abs() < 1e-12, "{anchor:?}");
        }
        replays(&p, w.state.project.clone());
        assert!(cli(&mut p, &format!("compare point-add-label --source {point} --at 0,0,0")).is_err());
        // A later evaluation gives the label another source digest.
        let line = format!("compare point-evaluate --points {point} --actual {} --alignment {} --run b", id(4), id(3));
        w.run(&line).unwrap();
        let later = cli(&mut w.state.project, &format!("compare point-add-label --source {point}")).unwrap();
        assert_ne!(field(&later.1, "source_digest"), field(&label.1, "source_digest"));
    }
}

#[test]
fn what_is_wrong_changes_nothing() {
    let mut w = box_offset(same);
    let (at, n) = (on(FACES[0], 0., 0., 0.), FACES[0][0]);
    let good = place(at, n);
    let mut fail = |line: String, code: &str| {
        let before = (w.state.journal.clone(), w.state.results.len(), w.state.gdt.clone());
        assert_eq!(w.run(&line).unwrap_err().code(), code, "{line}");
        assert!(before == (w.state.journal.clone(), w.state.results.len(), w.state.gdt.clone()));
    };
    fail(format!("{good} --upper 0.1mm --lower 0.2mm --search-radius 2mm"), "scan.cmp.bad_tolerance");
    fail(format!("{good} --upper 0.1mm --lower 0.1mm --search-radius 2mm"), "scan.cmp.bad_tolerance");
    fail(format!("{} {TOLERANCE}", place(at, [1. + 1e-11, 0., 0.])), "scan.cmp.bad_direction");
    fail(format!("{} {TOLERANCE}", place(at, [1., 1., 0.])), "scan.cmp.bad_direction");
    fail(format!("{good} --upper 1mm --lower 0mm --search-radius 0"), "scan.cmp.invalid_parameter");
    fail(format!("{good} {TOLERANCE} --frame {}", id(5)), "scan.cmp.invalid_parameter");
    fail(format!("{good} {TOLERANCE} --decision-rule dr:guard-band@1"), "scan.cmp.bad_decision_rule");
    fail(format!("{good} {TOLERANCE} --decision-rule dr:unheard-of@1"), "scan.cmp.bad_decision_rule");
    fail(format!("{} {TOLERANCE}", good.replace("plan-1", "plan-9")), "plan_not_found");
    let point = w.create(&format!("{good} {TOLERANCE}")).remove(0);
    let bare = w.create(&format!("{} {TOLERANCE}", good.replace("plan-1", "plan-2"))).remove(0);
    let mut fail = |line: String, code: &str| {
        let before = (w.state.journal.clone(), w.state.results.len());
        assert_eq!(w.run(&line).unwrap_err().code(), code, "{line}");
        assert!(before == (w.state.journal.clone(), w.state.results.len()));
    };
    let scan = format!("--actual {} --alignment {}", id(2), id(3));
    let evaluate = "compare point-evaluate --points";
    // Without a governing spec nothing is measured, also not the point that has one.
    fail(format!("{evaluate} {point} {bare} {scan}"), "governing_spec_missing");
    fail(format!("{evaluate} {point} --actual {}", id(2)), "geo.frame.mismatch");
    fail(format!("{evaluate} {point} --actual {} --alignment {}", id(2), id(5)), "geo.frame.mismatch");
    fail(format!("{evaluate} {point} {point} {scan}"), "duplicate_result");
    fail(format!("{evaluate} {} {scan}", id(77)), "not_found");
    w.table = DmtTable::from_value(&fid_canon::parse(&read("dmt/synthetic_table_v1.json")).unwrap()).unwrap();
    assert_eq!(w.run(&format!("{evaluate} {point} {scan}")).unwrap_err().code(), "chain_not_resolved");
}

/// An agent's points and results stay on its own branch.
#[test]
fn an_agent_changes_neither_the_working_branch_nor_the_labels() {
    let mut w = box_offset(same);
    let line = format!("{} {TOLERANCE}", place(on(FACES[0], 0., 0., 0.), FACES[0][0]));
    let out = w.run_as(Principal::Agent, &line).unwrap();
    let point = string(&list(field(&out, "outputs"))[0]).to_owned();
    let line = format!("compare point-evaluate --points {point} --actual {} --alignment {}", id(2), id(3));
    assert_eq!(w.run(&line).unwrap_err().code(), "not_found");
    let report = w.run_as(Principal::Agent, &line).unwrap();
    assert!((num(field(row(&report, &point), "value")) - 0.0002).abs() < 1e-6);
    assert!(!w.state.project.elements.contains_key(&Uuid::parse(&point).unwrap()));
    w.replays();
}

// ------------------------------------------------------------------ thickness and edges

#[test]
fn a_thickness_point_reads_its_field() {
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(step_plate(59, STEPS, |_, _| false).0));
    let line = format!("compare thickness-wall --source {} --max-thickness 5mm", id(1));
    let thickness = cli(&mut p, &line).unwrap().0[0];
    let mut w = World::new(p);
    let line = format!("compare thickness-create-points --plan plan-1 --field {thickness} {RULE}");
    let limits = "--lower 0.0025 --upper 0.0035";
    // One place on the top of the 2 mm region and one on that of the 3 mm region.
    let made = w.create(&format!("{line} {limits} --at 0.0101,0.0149,0.002,0.0301,0.0149,0.003"));
    made.iter().for_each(|p| w.declare(p, 1e-5));
    let report = w.run(&format!("compare point-evaluate --points {} {}", made[0], made[1])).unwrap();
    let scalar = w.state.project.scalar(thickness).unwrap();
    for (point, want, outcome) in [(&made[0], 0.002, "NONCONFORMS"), (&made[1], 0.003, "CONFORMS")] {
        let r = w.record(&report, point);
        assert!((r.value().value() - want).abs() < 1e-9);
        assert!(scalar.values.iter().any(|v| v.to_bits() == r.value().value().to_bits()));
        assert_eq!((r.decision().outcome(), r.algorithm().as_str()), (outcome, "scan.thk.ray@1.0.0"));
        assert_eq!(r.dmt_row().unwrap().as_str(), "dmt:asme/thickness/none@1");
    }
    w.replays();
    let mut fail = |line: String, code: &str| assert_eq!(w.run(&line).unwrap_err().code(), code, "{line}");
    fail(format!("{line} {limits} --at 0.5,0.5,0.5"), "scan.cmp.invalid_parameter");
    fail(format!("{line} {limits} --at 0.01,0.01"), "scan.cmp.invalid_parameter");
    fail(format!("{line} --lower 2 --upper 1 --indices 5"), "scan.cmp.bad_tolerance");
    fail(format!("compare point-evaluate --points {} --actual {}", made[0], id(1)), "scan.cmp.invalid_parameter");
    // By index the same point; a field that is gone is refused.
    let one = w.create(&format!("{line} {limits} --indices 5")).remove(0);
    w.state.project.elements.remove(&thickness);
    assert_eq!(w.run(&format!("compare point-evaluate --points {one}")).unwrap_err().code(), "scan.cmp.stale_source");
}

#[test]
fn edge_points_read_their_stations() {
    let mut p = Project::default();
    p.elements.insert(id(1), Element::Cad { body: Box::new(plate_body()), frame: FRAME });
    p.elements.insert(id(2), mesh(edge_fixture("edge_plate_trimmed")));
    let line = "compare edge-trim --face top --edges e2 --spacing 10mm --search 3mm --method mesh_free_boundary";
    let made = cli(&mut p, &format!("{line} --nominal {} --actual {}", id(1), id(2))).unwrap();
    let mut w = World::new(p);
    let line = format!("compare edge-create-points --plan plan-1 --edge-comparison {} {RULE}", made.0[0]);
    let trim = w.create(&format!("{line} --stations 3,7 --component trim --upper 0.0003 --lower -0.0003"));
    let normal = w.create(&format!("{line} --stations 3 --component normal --upper 0.0003 --lower -0.0003"));
    assert_eq!((trim.len(), normal.len()), (2, 1));
    trim.iter().chain(&normal).for_each(|p| w.declare(p, 1e-5));
    let all = format!("{} {} {}", trim[0], trim[1], normal[0]);
    let report = w.run(&format!("compare point-evaluate --points {all}")).unwrap();
    let rows =
        [(&trim[0], -0.0005, "NONCONFORMS"), (&trim[1], -0.0005, "NONCONFORMS"), (&normal[0], 0.0001, "CONFORMS")];
    for (point, want, outcome) in rows {
        let r = w.record(&report, point);
        assert!((r.value().value() - want).abs() < 2e-6);
        assert_eq!(r.decision().outcome(), outcome);
    }
    w.replays();
    let beyond = format!("{line} --stations 11 --component trim --upper 1 --lower 0");
    assert_eq!(w.run(&beyond).unwrap_err().code(), "scan.cmp.invalid_parameter");
}

#[test]
fn both_surfaces_reach_the_same_command() {
    let mut w = box_offset(same);
    let point = w.create(&format!("{} {TOLERANCE}", place(on(FACES[0], 0., 0., 0.), FACES[0][0]))).remove(0);
    let line = format!("compare point-evaluate --points {point} --actual {} --alignment {}", id(2), id(3));
    let (mut other, mut ids) = (w.state.clone(), w.ids.clone());
    let report = w.run(&line).unwrap();
    let env = Env { table: Some(&w.table), register: &w.register, statements: &w.statements, plans: &w.plans };
    let raw = format!(r#"{{"actual":"{}","alignment":"{}","points":["{point}"]}}"#, id(2), id(3));
    let tool = "compare_point_evaluate";
    let same = other.invoke_mcp(&env, &mut ids, Principal::Human, tool, raw.as_bytes()).unwrap();
    assert_eq!(same, report);
    assert_eq!(other.journal, w.state.journal);
    assert_eq!(command_defs().unwrap().len(), 4);
}

/// A flat sheet of 60 mm with 1 mm cells, without those that `open` names.
fn sheet(open: impl Fn(f64, f64) -> bool) -> (Vec<V3>, Vec<[u64; 3]>) {
    let n = 60u64;
    let at = |i: u64| i as f64 * 0.001;
    let points = (0..(n + 1) * (n + 1)).map(|k| [at(k % (n + 1)), at(k / (n + 1)), 0.]).collect();
    let mut t = Vec::new();
    for k in 0..n * n {
        let (i, j) = (k % n, k / n);
        if !open(at(i), at(j)) {
            let a = j * (n + 1) + i;
            t.extend([[a, a + 1, a + n + 2], [a, a + n + 2, a + n + 1]]);
        }
    }
    (points, t)
}

/// No data at the point is no value, although there is data within the search radius.
#[test]
fn a_hole_a_filled_hole_and_the_outside_of_a_rim_are_not_measured() {
    let hole = |x: f64, y: f64| (0.0285..0.0315).contains(&x) && (0.0285..0.0315).contains(&y);
    let (points, triangles) = sheet(hole);
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(Mesh::from_points(FRAME, &points, &triangles).unwrap()));
    // The cloud lacks what the mesh lacks.
    let used: Vec<V3> = points
        .iter()
        .copied()
        .filter(|q| !(q[0] > 0.0291 && q[0] < 0.0319 && q[1] > 0.0291 && q[1] < 0.0319))
        .collect();
    p.elements.insert(id(2), oriented(&used, &vec![[0., 0., 1.]; used.len()]));
    let filled = cli(&mut p, &format!("mesh fill-holes --mesh {} --max-perimeter 20mm", id(1))).unwrap().0[0];
    let mut w = World::new(p);
    let create = |w: &mut World, at: V3| {
        let point = w
            .create(&format!("{} --upper 0.1mm --lower -0.1mm --search-radius 3mm {RULE}", place(at, [0., 0., 1.])))
            .remove(0);
        w.declare(&point, 1e-5);
        point
    };
    let gone = [[0.0305, 0.0305, 0.], [0.0615, 0.03, 0.]].map(|at| create(&mut w, at));
    let there = [[0.0204, 0.0307, 0.], [0.0597, 0.03, 0.]].map(|at| create(&mut w, at));
    for (k, actual) in [id(1), filled, id(2)].into_iter().enumerate() {
        let all: Vec<&str> = gone.iter().chain(&there).map(String::as_str).collect();
        let line = format!("compare point-evaluate --points {} --actual {actual} --run r{k}", all.join(" "));
        let report = w.run(&line).unwrap();
        for point in &gone {
            assert_eq!(string(field(row(&report, point), "reason")), "no_match", "{k}");
        }
        for point in &there {
            assert_eq!(string(field(row(&report, point), "decision")), "CONFORMS", "{k}");
        }
    }
    w.replays();
}

/// Writes `value` at `path` of the payload of a point.
fn edit(w: &mut World, point: &str, path: &[&str], value: V) {
    let id = CharId::parse(point).unwrap();
    let c = w.state.gdt.get(fid_gdt::chars::dprof::Branch::Working, &id).unwrap().characteristic().clone();
    use fid_gdt::chars::model::Wire;
    let mut kind = field(&c.to_value(), "kind").clone();
    let mut at = &mut kind;
    for k in ["extension", "payload"].iter().chain(path) {
        let V::Obj(o) = at else { panic!() };
        at = o.get_mut(*k).unwrap_or_else(|| panic!("no {k}"));
    }
    *at = value;
    let set = V::Obj([("path".to_string(), V::Str("kind".into())), ("value".to_string(), kind)].into());
    let params = V::Obj([("char".to_string(), V::Str(point.into())), ("set".to_string(), V::Arr(vec![set]))].into());
    w.state.gdt.execute_edit(Principal::Human, &params, false).unwrap();
}

#[test]
fn an_edited_point_is_checked_again_and_can_be_evaluated_again() {
    let mut w = box_offset(turned);
    let line = place(turned(on(FACES[0], 0.01, 0., 0.)), turned(FACES[0][0]));
    let point = w.create(&format!("{line} --upper 0.3mm --lower -0.3mm --search-radius 2mm {RULE}")).remove(0);
    let evaluate = format!("compare point-evaluate --points {point} --actual {} --alignment {}", id(2), id(3));
    let report = w.run(&evaluate).unwrap();
    assert_eq!(string(field(row(&report, &point), "reason")), "u_missing");
    // An uncertainty that comes later, and then another tolerance, are new runs of the same data.
    w.declare(&point, 1e-5);
    let report = w.run(&evaluate).unwrap();
    assert_eq!(string(field(row(&report, &point), "decision")), "CONFORMS");
    edit(&mut w, &point, &["upper"], V::Num(0.0001));
    let report = w.run(&evaluate).unwrap();
    assert_eq!(string(field(row(&report, &point), "decision")), "NONCONFORMS");
    let bad: [(&[&str], V); 6] = [
        (&["source", "direction"], V::Arr([2., 0., 0.].map(V::Num).to_vec())),
        (&["source", "type"], V::Str("along".into())),
        (&["source", "search_radius"], V::Num(-1.)),
        (&["source", "max_angle"], V::Num(4.)),
        (&["lower"], V::Num(1.)),
        (&["decision_rule"], V::Num(1.)),
    ];
    let good = w.state.gdt.clone();
    for (path, value) in bad {
        edit(&mut w, &point, path, value);
        assert_eq!(w.run(&evaluate).unwrap_err().code(), "scan.cmp.not_a_comparison_point", "{path:?}");
        w.state.gdt = good.clone();
    }
}

/// The principal of an event and of the characteristic in it are one.
#[test]
fn an_event_with_two_principals_does_not_replay() {
    let mut w = box_offset(same);
    w.create(&format!("{} {TOLERANCE}", place(on(FACES[0], 0., 0., 0.), FACES[0][0])));
    let env = Env { table: Some(&w.table), register: &w.register, statements: &w.statements, plans: &w.plans };
    let event = String::from_utf8(w.state.journal[0].clone()).unwrap();
    let human = "\"principal\":\"human\"";
    assert_eq!(event.matches(human).count(), 2);
    let last = event.rfind(human).unwrap();
    let outer = format!("{}{}", &event[..last], event[last..].replace("human", "agent"));
    let inner =
        event.replacen(human, "\"principal\":\"agent\"", 1).replace("\"branch\":\"working\"", "\"branch\":\"agent\"");
    for bytes in [outer, inner] {
        assert_ne!(bytes, event);
        assert_ne!(w.first.clone().replay(&env, bytes.as_bytes()), ReplayOutcome::Identical);
    }
}
