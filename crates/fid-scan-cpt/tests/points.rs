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
        let out = self.state.invoke_cli(&env, &mut self.ids, who, &words)?;
        quantities(&command_defs().unwrap(), &words, &out);
        Ok(out)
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
    place_on(id(1), at, direction)
}
fn place_on(nominal: Uuid, at: V3, direction: V3) -> String {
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
        // It lies on another nominal, 10 mm outside the box.
        let raised = [[-0.1, -0.1], [0.1, -0.1], [0.1, 0.1], [-0.1, 0.1]].map(|[u, v]| put(on(FACES[0], u, v, 0.01)));
        let raised = Mesh::from_points(FRAME, &raised, &[[0, 1, 2], [0, 2, 3]]).unwrap();
        w.state.project.elements.insert(id(6), mesh(raised));
        w.first.project = w.state.project.clone();
        let far = w.create(&format!("{} {TOLERANCE} {RULE}", place_on(id(6), away, plus.1))).remove(0);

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
    // The nominal is whole and goes on beyond the rim.
    let whole = [[-0.02, -0.02, 0.], [0.08, -0.02, 0.], [0.08, 0.08, 0.], [-0.02, 0.08, 0.]];
    p.elements.insert(id(3), mesh(Mesh::from_points(FRAME, &whole, &[[0, 1, 2], [0, 2, 3]]).unwrap()));
    let filled = cli(&mut p, &format!("mesh fill-holes --mesh {} --max-perimeter 20mm", id(1))).unwrap().0[0];
    let mut w = World::new(p);
    let create = |w: &mut World, at: V3| {
        let point = w
            .create(&format!(
                "{} --upper 0.1mm --lower -0.1mm --search-radius 3mm {RULE}",
                place_on(id(3), at, [0., 0., 1.])
            ))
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
    // A place moved off the nominal is not a place on it.
    let good = w.state.gdt.clone();
    let off = turned(on(FACES[0], 0.01, 0., 0.0002));
    edit(&mut w, &point, &["position"], V::Arr(off.map(V::Num).to_vec()));
    assert_eq!(w.run(&evaluate).unwrap_err().code(), "scan.cmp.off_nominal");
    w.state.gdt = good;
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

// ------------------------------------------------------------------ how a bad part could pass

const EVALUATE: &str = "compare point-evaluate --points";
fn verdict(report: &V, point: &str) -> (String, Option<String>) {
    let r = row(report, point);
    let reason = if let V::Str(s) = field(r, "reason") { Some(s.clone()) } else { None };
    (string(field(r, "decision")).to_owned(), reason)
}
fn said(outcome: &str, reason: &str) -> (String, Option<String>) {
    (outcome.into(), Some(reason.into()))
}
/// A flat 20 mm plate of 0.25 mm cells, `out(x, y)` above its nominal.
fn flat(put: fn(V3) -> V3, out: impl Fn(f64, f64) -> f64) -> Mesh {
    plate(80, put, out)
}
/// The same with `n` cells along a side.
fn plate(n: u64, put: fn(V3) -> V3, out: impl Fn(f64, f64) -> f64) -> Mesh {
    let at = |i: u64| i as f64 * (0.02 / n as f64) - 0.01;
    let points: Vec<V3> = (0..(n + 1) * (n + 1))
        .map(|k| (at(k % (n + 1)), at(k / (n + 1))))
        .map(|(x, y)| put([x, y, out(x, y)]))
        .collect();
    let cell = |k: u64| {
        let a = k / n * (n + 1) + k % n;
        [[a, a + 1, a + n + 2], [a, a + n + 2, a + n + 1]]
    };
    Mesh::from_points(FRAME, &points, &(0..n * n).flat_map(cell).collect::<Vec<_>>()).unwrap()
}
fn unit(v: V3) -> V3 {
    let len = v.iter().map(|x| x * x).sum::<f64>().sqrt();
    v.map(|x| x / len)
}
fn peak(x: f64, y: f64) -> f64 {
    0.0003 * (-(x * x + y * y) / (0.0003 * 0.0003)).exp()
}

/// AC-7: smoothing takes the peak away, and with it the right to say that the part is good.
#[test]
fn a_smoothed_peak_is_not_a_good_part() {
    for put in [same, turned] {
        let mut p = Project::default();
        p.elements.insert(id(1), mesh(flat(put, |_, _| 0.)));
        p.elements.insert(id(2), mesh(flat(put, peak)));
        let smooth = format!("mesh smooth --mesh {} --max-displacement 1mm --iterations 100", id(2));
        let smooth = cli(&mut p, &smooth).unwrap().0[0];
        let later = cli(&mut p, &format!("mesh refine --mesh {smooth} --max-edge 0.3mm")).unwrap().0[0];
        // 3 um at most: small against the tolerance, but not against the distance to its limit below.
        let little = format!("mesh smooth --mesh {} --max-displacement 0.003mm --iterations 100", id(2));
        let little = cli(&mut p, &little).unwrap().0[0];
        let mut w = World::new(p);
        let line = format!("{} {RULE} --search-radius 2mm", place(put([0.; 3]), put([0., 0., 1.])));
        let point = w.create(&format!("{line} --upper 0.1mm --lower -0.1mm")).remove(0);
        w.declare(&point, 1e-5);
        w.first = w.state.clone();
        w.first.journal.clear();
        w.state.journal.clear();
        let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
        assert_eq!(verdict(&report, &point), ("NONCONFORMS".into(), None));
        let value = num(field(row(&report, &point), "value"));
        assert!((value - 0.0003).abs() < 1e-9, "{value}");
        for actual in [smooth, later] {
            let report = w.run(&format!("{EVALUATE} {point} --actual {actual}")).unwrap();
            // The value alone would pass.
            let value = num(field(row(&report, &point), "value"));
            assert!(value.abs() < 0.00009, "{value}");
            assert_eq!(verdict(&report, &point), said("NOT_DECIDABLE", "shape_changed"));
            let named = &list(field(&report, "changed_inputs"))[0];
            assert_eq!(string(field(&list(field(named, "steps"))[0], "command")), "mesh.smooth");
            assert!(num(field(named, "max_displacement")) > 0.0002);
            let r = w.record(&report, &point);
            assert_eq!((r.decision().outcome(), r.decision().reason()), ("NOT_DECIDABLE", Some("shape_changed")));
            assert_eq!(r.decision().rule().unwrap().to_string(), "dr:simple-acceptance@1");
            // The point, the data and what had happened to it.
            assert_eq!(r.input_digests().len(), 3);
        }
        // The same small change leaves a clear answer and takes away one that hangs on it.
        let clear = format!("{EVALUATE} {point} --actual {little}");
        assert_eq!(verdict(&w.run(&clear).unwrap(), &point).0, "NONCONFORMS");
        let close = w.create(&format!("{line} --upper 0.302mm --lower -0.3mm")).remove(0);
        w.declare(&close, 1e-7);
        let report = w.run(&format!("{EVALUATE} {close} --actual {little}")).unwrap();
        let value = num(field(row(&report, &close), "value"));
        assert!(value > 0.000302, "{value}");
        assert_eq!(verdict(&report, &close), said("NOT_DECIDABLE", "shape_changed"));
        let report = w.run(&format!("{EVALUATE} {close} --actual {}", id(2))).unwrap();
        assert_eq!(verdict(&report, &close).0, "CONFORMS");
        w.first.gdt = w.state.gdt.clone();
        w.state.journal.retain(|e| !String::from_utf8_lossy(e).contains("point_create"));
        w.replays();
    }
}

/// AC-8: a mistyped place takes nothing off the deviation.
#[test]
fn a_mistyped_place_is_put_on_the_nominal_or_refused() {
    for put in [same, turned] {
        let mut w = box_offset(put);
        let n = put(FACES[0][0]);
        let at = |out: f64| put(on(FACES[0], 0.0111, -0.0203, out));
        let rest = format!("{TOLERANCE} {RULE}");
        let typed = format!("{} {rest}", place(at(0.00015), n));
        assert_eq!(w.run(&typed).unwrap_err().code(), "scan.cmp.off_nominal");
        let out = w.run(&format!("{typed} --max-offset 0.2mm")).unwrap();
        assert!((num(field(&out, "offset")) - 0.00015).abs() < 1e-9);
        let point = string(&list(field(&out, "outputs"))[0]).to_owned();
        w.declare(&point, 1e-5);
        let report = w.run(&format!("{EVALUATE} {point} --actual {} --alignment {}", id(2), id(3))).unwrap();
        assert!((num(field(row(&report, &point), "value")) - 0.0002).abs() < 1e-6);
        assert_eq!(verdict(&report, &point).0, "NONCONFORMS");
        // Beside the face, inside the box and with a direction that is not the normal there.
        let (s, c) = 0.1f64.sin_cos();
        let tilted = put(std::array::from_fn(|k| c * FACES[0][0][k] + s * FACES[0][1][k]));
        for line in [
            place(put(on(FACES[0], 0.0502, 0., 0.)), n),
            place(at(-0.03), n),
            place(at(0.), tilted),
            place(at(0.), n.map(|v| -v)),
        ] {
            assert_eq!(w.run(&format!("{line} {rest}")).unwrap_err().code(), "scan.cmp.off_nominal", "{line}");
        }
        assert_eq!(w.run(&format!("{typed} --max-offset 0")).unwrap_err().code(), "scan.cmp.invalid_parameter");
    }
}

/// AC-9: two scans of a part that is flat to 20 um fit each other nearly anywhere in its plane.
#[test]
fn a_doubtful_pose_decides_nothing() {
    let mut rng = Rng(5);
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(flat(same, |_, _| 0.)));
    for k in [2, 3] {
        let points: Vec<V3> = (0..40 * 40)
            .map(|i| {
                let mut at = |i: usize| 0.0005 * (i as f64 + 0.4 * (rng.uniform() - 0.5)) - 0.01;
                let (x, y) = (at(i % 40), at(i / 40));
                [x, y, 0.1 * (x * x + y * y)]
            })
            .collect();
        p.elements.insert(
            id(k),
            oriented(&points, &points.iter().map(|q| unit([-0.2 * q[0], -0.2 * q[1], 1.])).collect::<Vec<_>>()),
        );
    }
    let line = format!("cloud register-pair --moving {} --fixed {} --accept-not-converged", id(3), id(2));
    let (made, report) = cli(&mut p, &line).unwrap();
    let words = string(field(&report, "weakness")).to_owned();
    assert!(words.contains("times the residual"), "{words}");
    let along: Vec<f64> = words.split(['(', ')']).nth(1).unwrap().split(", ").map(|v| v.parse().unwrap()).collect();
    assert!(along[2].abs() < 0.01, "{words}");
    let merged = cli(&mut p, &format!("cloud merge-clouds --clouds {} {}", made[0], made[1])).unwrap().0[0];
    let mut w = World::new(p);
    let line = format!("{} {TOLERANCE} {RULE}", place([0.0011, 0.0023, 0.], [0., 0., 1.]));
    let point = w.create(&line).remove(0);
    w.declare(&point, 1e-5);
    for actual in [made[0], merged] {
        let report = w.run(&format!("{EVALUATE} {point} --actual {actual}")).unwrap();
        assert!(num(field(row(&report, &point), "value")).abs() < 2e-6);
        assert_eq!(verdict(&report, &point), said("NOT_DECIDABLE", "doubtful_registration"));
        assert_eq!(w.record(&report, &point).decision().reason(), Some("doubtful_registration"));
        let named: Vec<&str> = list(field(&report, "registration_warnings")).iter().map(string).collect();
        assert!(named.contains(&"weak_pose") && named.contains(&words.as_str()), "{named:?}");
    }
    let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
    assert_eq!(verdict(&report, &point), ("CONFORMS".into(), None));
}

/// AC-10: the +x face is 0.2 mm out with a tolerance of 0.1 mm; nothing makes it pass.
#[test]
fn no_poor_data_makes_a_bad_face_pass() {
    for put in [same, turned] {
        let mut w = box_offset(put);
        let n = put(FACES[0][0]);
        let at = |u: f64, v: f64| put(on(FACES[0], u, v, 0.));
        let make = |w: &mut World, u: f64, v: f64, more: &str| {
            let point = w.create(&format!("{} {TOLERANCE} {RULE} {more}", place(at(u, v), n))).remove(0);
            w.declare(&point, 1e-5);
            point
        };
        let point = make(&mut w, 0.0111, -0.0203, "");
        let wide = make(&mut w, 0.0111, -0.0203, "--max-angle 180deg");
        let with = |p: &str, actual: Uuid, run: &str| {
            format!("{EVALUATE} {p} --actual {actual} --alignment {} --run {run}", id(3))
        };

        // A surface that is out by 0.12 mm and tilted by 40 degrees: the distance along the nominal
        // direction, not the part of it along the actual normal (0.07 mm).
        let slope = 40f64.to_radians().tan();
        let middle = on(FACES[0], 0.0111, -0.0203, 0.);
        let tilted = [[-0.005, -0.005], [0.005, -0.005], [0.005, 0.005], [-0.005, 0.005]].map(|[u, v]| {
            put(std::array::from_fn(|k| {
                middle[k] + on(FACES[0], u, v, 0.00012 + slope * u)[k] - on(FACES[0], 0., 0., 0.)[k]
            }))
        });
        w.state
            .project
            .elements
            .insert(id(41), mesh(Mesh::from_points(FRAME, &tilted, &[[0, 1, 2], [0, 2, 3]]).unwrap()));
        let report = w.run(&format!("{EVALUATE} {point} --actual {} --run tilted", id(41))).unwrap();
        assert_eq!(verdict(&report, &point).0, "NONCONFORMS");
        assert!((num(field(row(&report, &point), "value")) - 0.00012).abs() < 1e-9);

        // Flipped normals: no match, or with any angle allowed the deviation all the same.
        let line = format!("mesh invert-normals --mesh {}", id(2));
        let flipped = cli(&mut w.state.project, &line).unwrap().0[0];
        let report = w.run(&with(&format!("{point} {wide}"), flipped, "flipped")).unwrap();
        assert_eq!(verdict(&report, &point), said("NOT_DECIDABLE", "no_match"));
        assert_eq!(verdict(&report, &wide).0, "NONCONFORMS");
        assert!((num(field(row(&report, &wide), "value")) - 0.0002).abs() < 1e-6);

        // A piece of the scan cut away, here and 1.9 mm beside its rim: there is no data.
        let Element::Alignment { pose, .. } = w.state.project.elements[&id(3)].clone() else { panic!() };
        let back = Transform::Rigid(pose).inverse().unwrap();
        let rim = back.apply_point(&at(0.0130, 0.)).unwrap();
        let away = back.apply_dir(&put(FACES[0][1])).unwrap();
        let line = format!(
            "mesh cut-plane --mesh {} --point {} --normal {} --side positive",
            id(2),
            comma(&rim),
            comma(&away)
        );
        let cut = cli(&mut w.state.project, &line).unwrap().0[0];
        let report = w.run(&with(&point, cut, "cut")).unwrap();
        assert_eq!(verdict(&report, &point), said("NOT_DECIDABLE", "no_match"));
        assert_eq!(
            string(field(&list(field(&list(field(&report, "changed_inputs"))[0], "steps"))[0], "command")),
            "mesh.cut_plane"
        );

        // Thinned to nearly nothing.
        let line = format!("mesh thin --mesh {} --target 1", id(2));
        let thin = cli(&mut w.state.project, &line).unwrap().0[0];
        let report = w.run(&with(&point, thin, "thin")).unwrap();
        assert_ne!(verdict(&report, &point).0, "CONFORMS");
        assert!(!list(field(&report, "changed_inputs")).is_empty());

        // The scan of another part has a frame that this alignment does not place.
        let other = flat(same, |_, _| 0.);
        w.state.project.elements.insert(id(40), mesh(other));
        assert_eq!(w.run(&with(&point, id(40), "other")).unwrap_err().code(), "geo.frame.mismatch");
        // A nominal drawn anew, here with the face where the bad part has it.
        let old = w.state.project.elements[&id(1)].clone();
        let new = box_offset(put).state.project.elements[&id(2)].clone();
        w.state.project.elements.insert(id(1), new);
        assert_eq!(w.run(&with(&point, id(2), "new")).unwrap_err().code(), "scan.cmp.stale_source");
        w.state.project.elements.insert(id(1), old);
        let report = w.run(&with(&point, id(2), "right")).unwrap();
        assert_eq!(verdict(&report, &point).0, "NONCONFORMS");
    }
}

/// A wall of the thickness and edge points: what made the scan thinner is named there as well.
#[test]
fn a_thickness_of_a_changed_mesh_decides_nothing() {
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(step_plate(59, STEPS, |_, _| false).0));
    let line = format!("mesh smooth --mesh {} --max-displacement 0.4mm --iterations 50", id(1));
    let smooth = cli(&mut p, &line).unwrap().0[0];
    let line = format!("compare thickness-wall --source {smooth} --max-thickness 5mm");
    let (made, report) = cli(&mut p, &line).unwrap();
    assert!(!list(field(&report, "changed_inputs")).is_empty());
    let mut w = World::new(p);
    let line = format!("compare thickness-create-points --plan plan-1 --field {} {RULE}", made[0]);
    let point =
        w.create(&format!("{line} --lower 0.0025 --upper 0.0035 --at 0.0301,0.0149,0.003 --snap 2mm")).remove(0);
    w.declare(&point, 1e-5);
    let report = w.run(&format!("{EVALUATE} {point}")).unwrap();
    assert_eq!(verdict(&report, &point), said("NOT_DECIDABLE", "shape_changed"));
    assert!(!list(field(&report, "changed_inputs")).is_empty());
}

/// AC-11: a peak between the vertices of a coarse mesh is lost, and the meshing is named with its height.
#[test]
fn a_peak_lost_in_meshing_decides_nothing() {
    for put in [same, turned] {
        let mut p = Project::default();
        p.elements.insert(id(1), mesh(flat(put, |_, _| 0.)));
        // 0.25 mm between points, and a peak only 0.3 mm wide.
        let bump = |x: f64, y: f64| if x.abs().max(y.abs()) < 1e-5 { 0.0003 } else { 0. };
        for (k, part) in [(2, flat(put, bump)), (3, flat(put, |_, _| 0.))] {
            let points: Vec<V3> = (0..part.vertex_count()).map(|i| part.vertex(i).unwrap()).collect();
            p.elements.insert(id(k), oriented(&points, &vec![put([0., 0., 1.]); points.len()]));
        }
        let made = [2, 3].map(|k| {
            let line = format!("mesh polygonize-cloud --cloud {} --resolution 2mm --max-gap 4mm", id(k));
            cli(&mut p, &line).unwrap()
        });
        let distance = num(field(&made[0].1, "largest_point_distance"));
        assert!((distance - 0.0003).abs() < 1e-6, "{distance}");
        let mut w = World::new(p);
        let line = format!("{} {TOLERANCE} {RULE}", place(put([0.; 3]), put([0., 0., 1.])));
        let point = w.create(&line).remove(0);
        w.declare(&point, 1e-5);
        let report = w.run(&format!("{EVALUATE} {point} --actual {}", made[0].0[0])).unwrap();
        // The value alone would pass.
        assert!(num(field(row(&report, &point), "value")).abs() < 0.00009);
        assert_eq!(verdict(&report, &point), said("NOT_DECIDABLE", "shape_changed"));
        let named = &list(field(&report, "changed_inputs"))[0];
        assert_eq!(string(field(&list(field(named, "steps"))[0], "command")), "mesh.polygonize_cloud");
        assert_eq!(num(field(named, "max_displacement")), distance);
        // The same without a peak loses nothing and is decided.
        let report = w.run(&format!("{EVALUATE} {point} --actual {}", made[1].0[0])).unwrap();
        assert_eq!(verdict(&report, &point).0, "CONFORMS");
    }
}

/// AC-12: the edge comparison of a smoothed mesh.
#[test]
fn an_edge_point_of_a_changed_mesh_decides_nothing() {
    let mut p = Project::default();
    p.elements.insert(id(1), Element::Cad { body: Box::new(plate_body()), frame: FRAME });
    p.elements.insert(id(2), mesh(edge_fixture("edge_plate_trimmed")));
    let smooth = format!("mesh smooth --mesh {} --max-displacement 1mm --iterations 20", id(2));
    let smooth = cli(&mut p, &smooth).unwrap();
    assert!(num(field(&smooth.1, "max_displacement")) > 0.);
    let line = "compare edge-trim --face top --edges e2 --spacing 10mm --search 3mm --method mesh_free_boundary";
    let mut points = Vec::new();
    for actual in [id(2), smooth.0[0]] {
        points.push(cli(&mut p, &format!("{line} --nominal {} --actual {actual}", id(1))).unwrap().0[0]);
    }
    let mut w = World::new(p);
    let mut verdicts = Vec::new();
    for comparison in points {
        // The normal deviation is 0.1 mm.
        let line = format!("compare edge-create-points --plan plan-1 --edge-comparison {comparison} {RULE}");
        let point =
            w.create(&format!("{line} --stations 3 --component normal --upper 0.0003 --lower -0.0003")).remove(0);
        w.declare(&point, 1e-5);
        let report = w.run(&format!("{EVALUATE} {point}")).unwrap();
        verdicts.push(verdict(&report, &point));
    }
    assert_eq!(verdicts, [("CONFORMS".into(), None), said("NOT_DECIDABLE", "shape_changed")]);
}

/// A global registration does not say how well it fixes the pose.
#[test]
fn a_pose_that_nobody_measured_decides_nothing() {
    let mut p = Project::default();
    p.elements.insert(id(1), mesh(flat(same, |_, _| 0.)));
    let wave = |x: f64, y: f64| 0.002 * (x / 0.002).sin() * (y / 0.0017).cos();
    for (k, shift) in [(2, 0.), (3, 0.0001), (4, 0.0002)] {
        let (mut points, mut normals) = (Vec::new(), Vec::new());
        for i in 0..81 * 81 {
            let (x, y) = ((i % 81) as f64 * 0.00025 - 0.01, (i / 81) as f64 * 0.00025 - 0.01);
            let slope =
                [(x / 0.002).cos() * (y / 0.0017).cos(), -0.002 / 0.0017 * (x / 0.002).sin() * (y / 0.0017).sin()];
            points.push([x + shift, y, wave(x, y)]);
            normals.push(unit([-slope[0], -slope[1], 1.]));
        }
        p.elements.insert(id(k), oriented(&points, &normals));
    }
    let made = cli(&mut p, &format!("cloud register-global --scans {} {} {}", id(2), id(3), id(4))).unwrap().0;
    let mut w = World::new(p);
    let point = w.create(&format!("{} {TOLERANCE} {RULE}", place([0.; 3], [0., 0., 1.]))).remove(0);
    w.declare(&point, 1e-5);
    for (actual, known) in [(id(2), true), (made[0], false)] {
        let line = format!("{EVALUATE} {point} --actual {actual}");
        let report = w.run(&line).unwrap();
        if known {
            assert_ne!(verdict(&report, &point), said("NOT_DECIDABLE", "doubtful_registration"));
            continue;
        }
        assert_eq!(verdict(&report, &point), said("NOT_DECIDABLE", "doubtful_registration"));
        let words: Vec<&str> = list(field(&report, "registration_warnings")).iter().map(string).collect();
        assert_eq!(words[0], "pose_not_known");
        assert!(words[1].starts_with("it is not known"), "{words:?}");
    }
}

// ------------------------------------------------------------------ a change counts at its place

/// Evaluates `at` on the nominal 1, each with its direction, with `limit` as tolerance on both sides.
fn decide_all(w: &mut World, at: &[(V3, V3)], limit: f64, actual: Uuid) -> (V, Vec<(String, Option<String>)>) {
    let points: Vec<String> = at
        .iter()
        .map(|(p, n)| {
            let tolerance = format!("--upper {limit} --lower -{limit} --search-radius 2mm");
            let point = w.create(&format!("{} {tolerance} {RULE}", place(*p, *n))).remove(0);
            w.declare(&point, 1e-6);
            point
        })
        .collect();
    let report = w.run(&format!("{EVALUATE} {} --actual {actual}", points.join(" "))).unwrap();
    let verdicts = points.iter().map(|p| verdict(&report, p)).collect();
    (report, verdicts)
}
/// Whether a value stays within `limit` when it is changed by the displacement at its place.
fn stays_good(row: &V, limit: f64) -> bool {
    let V::Num(value) = field(row, "value") else { return false };
    // None when the surface is too steep there for a bound.
    let V::Num(moved) = field(row, "displacement") else { return false };
    value.abs() + moved < limit - 1e-6
}
/// The points of a square scan of 20 mm, `step` apart and jittered, of the part `out` above z = 0.
fn scan_of(put: fn(V3) -> V3, step: f64, rng: &mut Rng, out: &mut dyn FnMut(f64, f64) -> f64) -> (Vec<V3>, Element) {
    let n = (0.02 / step).round() as usize + 1;
    let points: Vec<V3> = (0..n * n)
        .map(|i| {
            let mut at = |i: usize| step * (i as f64 + 0.3 * (rng.uniform() - 0.5)) - 0.01;
            let (x, y) = (at(i % n), at(i / n));
            [x, y, out(x, y)]
        })
        .collect();
    let placed: Vec<V3> = points.iter().map(|p| put(*p)).collect();
    let cloud = oriented(&placed, &vec![put([0., 0., 1.]); placed.len()]);
    (points, cloud)
}

/// AC-13: the lost peak takes the decision at its place, on both sides of a seam, and nowhere else.
#[test]
fn a_lost_peak_counts_only_at_its_place() {
    for put in [same, turned] {
        let up = put([0., 0., 1.]);
        let mut p = Project::default();
        p.elements.insert(id(1), mesh(flat(put, |_, _| 0.)));
        let bump = |x: f64, y: f64| if x.abs().max(y.abs()) < 1e-5 { 0.0003 } else { 0. };
        let part = flat(put, bump);
        let points: Vec<V3> = (0..part.vertex_count()).map(|i| part.vertex(i).unwrap()).collect();
        p.elements.insert(id(2), oriented(&points, &vec![up; points.len()]));
        let line = format!("mesh polygonize-cloud --cloud {} --resolution 2mm --max-gap 4mm", id(2));
        let whole = cli(&mut p, &line).unwrap().0[0];
        // Cut a little beside the peak and merged again, so that the peak lies at the seam.
        let line = format!(
            "mesh cut-plane --mesh {whole} --point {} --normal {} --side both",
            comma(&put([0.0001, 0., 0.])),
            comma(&put([1., 0., 0.]))
        );
        let halves = cli(&mut p, &line).unwrap().0;
        let line = format!("mesh merge-meshes --meshes {} {} --weld-tolerance 0.001mm", halves[0], halves[1]);
        let merged = cli(&mut p, &line).unwrap().0[0];
        let at = [[0., 0.], [0.0004, 0.0001], [-0.0004, 0.0001], [0.005, 0.], [-0.005, 0.0051], [0.0071, -0.0062]];
        let at = at.map(|[x, y]| (put([x, y, 0.]), up));
        let mut w = World::new(p);
        for actual in [whole, merged] {
            let (report, found) = decide_all(&mut w, &at, 0.0001, actual);
            for (k, v) in found.iter().enumerate() {
                let want = if k < 3 { said("NOT_DECIDABLE", "shape_changed") } else { ("CONFORMS".into(), None) };
                assert_eq!(*v, want, "{k}");
            }
            let rows = list(field(&report, "points"));
            for (k, r) in rows.iter().enumerate() {
                assert_eq!(string(field(r, "displacement_of")), "place");
                let d = num(field(r, "displacement"));
                assert!(if k < 3 { (d - 0.0003).abs() < 1e-5 } else { d < 1e-9 }, "{k} {d}");
            }
            let share = field(&report, "not_decidable_shape_changed");
            assert_eq!((num(field(share, "count")), num(field(share, "share"))), (3., 0.5));
        }
        w.replays();
    }
}

/// AC-14: with 0.02 mm of noise and a tolerance of 0.2 mm in all.
#[test]
fn noise_leaves_so_many_points_decided() {
    let mut decided = Vec::new();
    let mut could = Vec::new();
    for noise in [2e-5, 1e-5, 5e-6, 2e-6] {
        let mut rng = Rng(14);
        let mut p = Project::default();
        p.elements.insert(id(1), mesh(flat(same, |_, _| 0.)));
        let mut other = Rng(15);
        let (_, cloud) = scan_of(same, 0.0002, &mut rng, &mut |_, _| noise * other.normal());
        p.elements.insert(id(2), cloud);
        let line = format!("mesh polygonize-cloud --cloud {} --resolution 0.5mm --max-gap 1mm", id(2));
        let made = cli(&mut p, &line).unwrap().0[0];
        let mut w = World::new(p);
        let at: Vec<(V3, V3)> = (0..100)
            .map(|k| ([0.0015 * (k % 10) as f64 - 0.00671, 0.0015 * (k / 10) as f64 - 0.00683, 0.], [0., 0., 1.]))
            .collect();
        let (report, found) = decide_all(&mut w, &at, 0.0001, made);
        could.push(list(field(&report, "points")).iter().filter(|r| stays_good(r, 0.0001)).count());
        assert!(found.iter().all(|v| v.0 == "CONFORMS" || v.1.as_deref() == Some("shape_changed")), "{found:?}");
        decided.push(found.iter().filter(|v| v.0 == "CONFORMS").count());
    }
    println!("decided {decided:?}, clear of the limits {could:?}");
    assert!(decided[0] >= 80 && decided[1..] == [100; 3], "{decided:?}");
    assert_eq!(decided, could);
}

/// AC-15: random parts with random peaks and dents, meshed with random cells and then smoothed, thinned
/// or left. A point that the scan itself measured outside the tolerance is never called good.
#[test]
fn no_random_part_passes_for_a_better_one() {
    let mut rng = Rng(2026);
    let (mut bad, mut refused, mut caught, mut good, mut passed, mut could) = (0, 0, 0, 0, 0, 0);
    for shape in 0..200 {
        let put = if shape % 2 == 0 { same } else { turned };
        let mut between = |a: f64, b: f64| a + (b - a) * rng.uniform();
        let wave = [between(0., 0.0003), between(0.008, 0.02), between(0.008, 0.02), between(0., 6.)];
        // The tolerance, and peaks of 0.7 to 3 times it.
        let limit = between(0.0001, 0.0004);
        let base = |x: f64, y: f64| wave[0] * (x / wave[1] + wave[3]).sin() * (y / wave[2]).cos();
        let normal = |x: f64, y: f64| {
            let (u, v) = (x / wave[1] + wave[3], y / wave[2]);
            unit([-wave[0] / wave[1] * u.cos() * v.cos(), wave[0] / wave[2] * u.sin() * v.sin(), 1.])
        };
        let bumps: Vec<[f64; 4]> = (0..4)
            .map(|k| {
                let high = limit * between(0.7, 3.) * if k % 2 == 0 { 1. } else { -1. };
                [between(-0.008, 0.008), between(-0.008, 0.008), high, between(0.0001, 0.003)]
            })
            .collect();
        let bump = |x: f64, y: f64| {
            bumps.iter().map(|[a, b, h, r]| h * (-((x - a).powi(2) + (y - b).powi(2)) / (r * r)).exp()).sum::<f64>()
        };
        let step = between(0.0002, 0.0005);
        let cell = between(0.0005, 0.0025);
        let next = between(0., 3.) as u32;
        let mut p = Project::default();
        p.elements.insert(id(1), mesh(plate(20, put, base)));
        let (points, cloud) = scan_of(put, step, &mut rng, &mut |x, y| base(x, y) + bump(x, y));
        p.elements.insert(id(2), cloud);
        let line = format!("mesh polygonize-cloud --cloud {} --resolution {cell} --max-gap {}", id(2), 2. * cell);
        let mut actual = cli(&mut p, &line).unwrap().0[0];
        actual = match next {
            0 => actual,
            1 => cli(&mut p, &format!("mesh smooth --mesh {actual} --max-displacement 0.2mm")).unwrap().0[0],
            _ => cli(&mut p, &format!("mesh thin --mesh {actual} --max-deviation 0.05mm")).unwrap().0[0],
        };
        // The worst scan points, places near them and some anywhere.
        let mut order: Vec<&V3> = points.iter().filter(|q| q[0].abs().max(q[1].abs()) < 0.009).collect();
        order.sort_by(|a, b| bump(b[0], b[1]).abs().total_cmp(&bump(a[0], a[1]).abs()));
        let chosen: Vec<V3> =
            order.iter().take(150).step_by(15).chain(order.iter().step_by(order.len() / 8)).map(|q| **q).collect();
        let mut seen: Vec<V3> = Vec::new();
        for q in chosen {
            if !seen.contains(&q) {
                seen.push(q);
            }
        }
        let at: Vec<(V3, V3)> =
            seen.iter().map(|q| (put([q[0], q[1], base(q[0], q[1])]), put(normal(q[0], q[1])))).collect();
        let mut w = World::new(p);
        let (report, found) = decide_all(&mut w, &at, limit, actual);
        let rows = list(field(&report, "points"));
        for ((q, v), r) in seen.iter().zip(&found).zip(rows) {
            let true_value = bump(q[0], q[1]);
            let clear = stays_good(r, limit);
            // 3 um for the facets of the nominal.
            if true_value.abs() > limit + 0.000003 {
                bad += 1;
                // Nor would it be without the tenth of the tolerance: the displacement covers what was lost.
                assert!(!clear, "shape {shape} step {next} at {q:?}: {true_value} {r:?}");
                refused += usize::from(v.0 == "NOT_DECIDABLE");
                caught += usize::from(v.0 == "NONCONFORMS");
                assert_ne!(v.0, "CONFORMS", "shape {shape} step {next} at {q:?}: {true_value}");
            } else {
                good += 1;
                could += usize::from(clear);
                passed += usize::from(v.0 == "CONFORMS");
            }
        }
    }
    println!("{bad} bad: {refused} not decidable, {caught} not good; {good} others: {passed} good, {could} clear of the limits");
    assert!(bad > 700 && caught > 100 && passed > 300);
}

/// AC-17: one measured point 0.3 mm high is not forgotten because a neighbour is nearer, because a
/// filter took it for an outlier or because a mesh does not hold it.
#[test]
fn one_high_point_is_not_forgotten() {
    for put in [same, turned] {
        let up = put([0., 0., 1.]);
        let mut p = Project::default();
        p.elements.insert(id(1), mesh(flat(put, |_, _| 0.)));
        let part = flat(put, |x, y| if x.abs().max(y.abs()) < 1e-5 { 0.0003 } else { 0. });
        let points: Vec<V3> = (0..part.vertex_count()).map(|i| part.vertex(i).unwrap()).collect();
        let high = points.iter().position(|q| (0..3).map(|k| q[k] * up[k]).sum::<f64>() > 0.0002).unwrap();
        p.elements.insert(id(2), oriented(&points, &vec![up; points.len()]));
        let line = format!("cloud remove-outliers --cloud {} --method radius --radius 0.27mm --min-count 3", id(2));
        let (clean, report) = cli(&mut p, &line).unwrap();
        assert!(num(field(&report, "removed")) >= 1.);
        let line = format!("mesh polygonize-cloud --cloud {} --resolution 0.6mm --max-gap 1.2mm", clean[0]);
        let made = cli(&mut p, &line).unwrap().0[0];
        let mut w = World::new(p);
        let line = format!("{} {TOLERANCE} {RULE}", place(put([0.0001, 0.0001, 0.]), up));
        let point = w.create(&line).remove(0);
        w.declare(&point, 1e-6);
        w.first = w.state.clone();
        w.first.journal.clear();
        w.state.journal.clear();
        for actual in [id(2), clean[0], made] {
            let line = format!("{EVALUATE} {point} --actual {actual}");
            let report = w.run(&line).unwrap();
            let r = row(&report, &point);
            // The value alone would pass.
            assert!(num(field(r, "value")).abs() < 1e-5);
            assert_eq!(verdict(&report, &point), said("NOT_DECIDABLE", "points_outside_tolerance"));
            assert_eq!(w.record(&report, &point).decision().reason(), Some("points_outside_tolerance"));
            let beside = field(r, "points_outside");
            assert_eq!(num(field(beside, "count")), 1.);
            let worst = &list(field(beside, "worst"))[0];
            let name = string(field(worst, "point")).to_owned();
            assert_eq!(name, format!("{}:{high}", id(2)));
            assert!((num(field(worst, "deviation")) - 0.0003).abs() < 1e-9);
            // AC-18.
            let roots: Vec<&str> = list(field(&report, "history_not_known")).iter().map(string).collect();
            assert!(roots.contains(&id(2).to_string().as_str()) && !roots.contains(&made.to_string().as_str()));
            if actual != id(2) {
                let step = &list(field(&list(field(&report, "changed_inputs"))[0], "steps"))[0];
                assert_eq!(string(field(step, "command")), "cloud.remove_outliers");
                let far = num(field(step, "removed_distance"));
                assert!((0.00029..0.0006).contains(&far), "{far}");
            }

            for (more, code) in [
                (format!("--excluded {name}"), "scan.cmp.invalid_parameter"),
                (format!("--excluded {}:999999 --exclusion-reason dust", id(2)), "scan.cmp.unknown_exclusion"),
                (format!("--excluded {}:0 --exclusion-reason dust", id(1)), "scan.cmp.unknown_exclusion"),
                ("--exclusion-reason dust".to_string(), "scan.cmp.invalid_parameter"),
            ] {
                assert_eq!(w.run(&format!("{line} {more}")).unwrap_err().code(), code, "{more}");
            }
            let report = w.run(&format!("{line} --excluded {name} --exclusion-reason dust")).unwrap();
            assert_eq!(verdict(&report, &point), ("CONFORMS".into(), None));
            assert_eq!(string(field(&report, "exclusion_reason")), "dust");
            let beside = field(row(&report, &point), "points_outside");
            assert_eq!((num(field(beside, "count")), num(field(beside, "excluded"))), (0., 1.));
        }
        w.replays();
    }
}

/// The points beside a place are found through a registration, which moved them.
#[test]
fn a_high_point_is_found_through_a_registration() {
    let (mut points, mut normals) = (Vec::new(), Vec::new());
    let wave = |x: f64, y: f64| 0.002 * (x / 0.002).sin() * (y / 0.0017).cos();
    for i in 0..121 * 121 {
        let (x, y) = ((i % 121) as f64 * 0.00025 - 0.015, (i / 121) as f64 * 0.00025 - 0.015);
        let slope = [(x / 0.002).cos() * (y / 0.0017).cos(), -0.002 / 0.0017 * (x / 0.002).sin() * (y / 0.0017).sin()];
        let n = unit([-slope[0], -slope[1], 1.]);
        let high = if i == 60 * 121 + 60 { 0.0003 } else { 0. };
        points.push(std::array::from_fn(|k| [x, y, wave(x, y)][k] + high * n[k]));
        normals.push(n);
    }
    let flat: Vec<V3> = points.iter().enumerate().map(|(i, p)| if i == 60 * 121 + 60 { [0.; 3] } else { *p }).collect();
    let shift = |q: V3| [q[0] + 0.0001, q[1] - 0.0001, q[2] + 0.00005];
    let mut p = Project::default();
    let triangles: Vec<[u64; 3]> = (0..120 * 120)
        .flat_map(|k| {
            let a = k / 120 * 121 + k % 120;
            [[a, a + 1, a + 122], [a, a + 122, a + 121]]
        })
        .collect();
    p.elements.insert(id(1), mesh(Mesh::from_points(FRAME, &flat, &triangles).unwrap()));
    p.elements.insert(id(2), oriented(&flat, &normals));
    let moved: Vec<V3> = points.iter().map(|q| shift(*q)).collect();
    p.elements.insert(id(3), oriented(&moved, &normals));
    let made = cli(&mut p, &format!("cloud register-pair --moving {} --fixed {}", id(3), id(2))).unwrap().0;
    let roots = p.measured(made[0]).unwrap();
    assert_eq!(roots.len(), 1);
    assert_eq!(roots[0].0, id(3));
    let mut w = World::new(p);
    let line = format!("{} {TOLERANCE} {RULE} --max-angle 80deg", place(flat[60 * 121 + 60], normals[60 * 121 + 60]));
    let point = w.create(&line).remove(0);
    let report = w.run(&format!("{EVALUATE} {point} --actual {}", made[0])).unwrap();
    let beside = field(row(&report, &point), "points_outside");
    assert_eq!(num(field(beside, "count")), 1.);
    let worst = &list(field(beside, "worst"))[0];
    assert_eq!(string(field(worst, "point")), format!("{}:{}", id(3), 60 * 121 + 60));
    assert!((num(field(worst, "deviation")) - 0.0003).abs() < 1e-5, "{worst:?}");
}

/// On a curved face a typed place reaches the nominal along its direction, and a refusal says why.
#[test]
fn a_place_beside_a_cylinder_is_put_on_it() {
    for put in [same, turned] {
        let mut p = Project::default();
        let body = cylinder_body(0.005, 0.02, put);
        p.elements.insert(id(1), Element::Cad { body: Box::new(body), frame: FRAME });
        let mut w = World::new(p);
        let mut at = |out: f64, tilt: f64| {
            let (s, c) = 1.1f64.sin_cos();
            let (ts, tc) = (1.1 + tilt.to_radians()).sin_cos();
            let place = place(put([(0.005 + out) * c, (0.005 + out) * s, 0.007]), put([tc, ts, 0.]));
            w.run(&format!("{place} {TOLERANCE}"))
        };
        for tilt in [0., 4.] {
            let out = at(0.00005, tilt).unwrap();
            assert!((num(field(&out, "offset")) - 0.00005).abs() < 1e-9);
        }
        let e = at(0.00005, 7.).unwrap_err();
        assert!(e.code() == "scan.cmp.off_nominal" && e.to_string().contains("not the normal"), "{e}");
        let e = at(0.0002, 0.).unwrap_err();
        assert!(e.code() == "scan.cmp.off_nominal" && e.to_string().contains("more than"), "{e}");
    }
}

/// Points of the table under the part and a gross error far above it are named, not judged.
#[test]
fn points_beyond_the_search_radius_are_named() {
    for put in [same, turned] {
        let up = put([0., 0., 1.]);
        let part = flat(put, |_, _| 0.);
        let mut points: Vec<V3> = (0..part.vertex_count()).map(|i| part.vertex(i).unwrap()).collect();
        // Two of the table facing up in line with the place, one far beside it, one facing down.
        points.extend([[0.0005, 0., -0.02], [0., 0.0005, -0.021], [0.008, 0., -0.02], [0., 0., -0.015]].map(put));
        let mut normals = vec![up; points.len()];
        *normals.last_mut().unwrap() = up.map(|v| -v);
        let mut p = Project::default();
        p.elements.insert(id(1), mesh(flat(put, |_, _| 0.)));
        p.elements.insert(id(2), oriented(&points, &normals));
        p.origins.insert(id(2), "as imported from part.e57".into());
        let mut w = World::new(p);
        let point = w.create(&format!("{} {TOLERANCE} {RULE}", place(put([0.; 3]), up))).remove(0);
        w.declare(&point, 1e-6);
        let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
        assert_eq!(verdict(&report, &point), ("CONFORMS".into(), None));
        let far = field(field(row(&report, &point), "points_outside"), "not_judged");
        assert_eq!(num(field(far, "count")), 2.);
        assert!((num(field(far, "largest_distance")) - 0.021).abs() < 1e-9);
        assert!(string(field(far, "note")).contains("not judged"));
        let origin = &list(field(&report, "origins"))[0];
        assert_eq!(string(field(origin, "origin")), "as imported from part.e57, nothing changed since");
    }
}
