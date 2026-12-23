//! Acceptance tests of SCAN.CMP.CPT, and of the points and labels of SCAN.THK.TFIELD (AC-3),
//! SCAN.EDGE.EDEV (AC-3) and SCAN.CMP.LABEL (REQ-002). The parts have closed-form truth; the
//! mapping-table rows are synthetic test rows and read no standard.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "../../fid-scan-cmd/tests/synth/mod.rs"]
mod synth;
mod world;
use fid_canon::CValue as V;
use fid_gdt::chars::dprof::CharId;
use fid_geo_frame::{Rigid, Transform};
use fid_geo_types::{FrameRef, Mesh};
use fid_gps::dmt::DmtTable;
use fid_io_reg::Principal;
use fid_kunc::EvidenceClass;
use fid_replay::ReplayOutcome;
use fid_scan_cmd::{Element, Project};
use fid_scan_cpt::{command_defs, Env};
use fid_uuid::Uuid;
use synth::*;
use world::*;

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

#[test]
fn an_offset_face_is_measured_and_described() {
    for put in [same, turned] {
        let mut w = box_offset(put);
        // The points of the scan are 2 mm apart.
        let wide = TOLERANCE.replace("2mm", "12mm");
        let [plus, minus] = [0, 1].map(|k| (put(on(FACES[k], 0.0111, -0.0203, 0.)), put(FACES[k][0])));
        let points: Vec<String> = [plus, minus]
            .iter()
            .map(|(at, n)| w.create(&format!("{} {wide} --name p1", place(*at, *n))).remove(0))
            .collect();
        // The axis of the box frame, the axis of the part frame, and a point far from any data.
        let axis = format!("{} {wide} --type axis_x", place(plus.0, plus.1));
        let own = w.create(&format!("{axis} --frame {}", id(5))).remove(0);
        let part = w.create(&axis).remove(0);
        let away = std::array::from_fn(|k| plus.0[k] + 0.01 * plus.1[k]);
        // It lies on another nominal, 10 mm outside the box.
        let raised = [[-0.1, -0.1], [0.1, -0.1], [0.1, 0.1], [-0.1, 0.1]].map(|[u, v]| put(on(FACES[0], u, v, 0.01)));
        let raised = Mesh::from_points(FRAME, &raised, &[[0, 1, 2], [0, 2, 3]]).unwrap();
        w.state.project.elements.insert(id(6), mesh(raised));
        w.first.project = w.state.project.clone();
        let far = w.create(&format!("{} {TOLERANCE}", place_on(id(6), away, plus.1))).remove(0);

        let all = format!("--points {} {} {own} {part} {far}", points[0], points[1]);
        let first = format!("compare point-evaluate {all} --actual {} --alignment {} --json", id(2), id(3));
        let report = w.run(&first).unwrap();
        for (point, want) in [(&points[0], 0.0002), (&points[1], 0.)] {
            let r = w.record(&report, point);
            assert!((r.value().value() - want).abs() < 1e-6, "{}", r.value().value());
            assert_eq!((r.value().unit(), r.evaluation_basis().wire()), ("si:m", "POINTS"));
            assert_eq!(r.uncertainty().class(), EvidenceClass::Uec0);
            assert_eq!((r.decision().outcome(), r.decision().reason()), ("NOT_DECIDABLE", Some("sampled_only")));
            assert_eq!(r.algorithm().as_str(), "scan.cmp_dev.normal@1.0.3");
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
        assert!(w.record(&report, &own).decision().rule().is_none());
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
            for (point, place) in points.iter().zip(["OUT", "IN"]) {
                assert_eq!(verdict(&report, point).0, place);
                let r = w.record(&report, point);
                assert_eq!(
                    (r.decision().reason(), r.uncertainty().class()),
                    (Some("sampled_only"), EvidenceClass::Uec1)
                );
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
        let drawn = p.label(label.0[0]).unwrap();
        assert_eq!((drawn.frame, drawn.quantity.as_str(), drawn.note), (FRAME, "deviation", None));
        // The limits, the decision and its evidence are those of the record.
        let (judged, record) = (drawn.judged.unwrap(), w.record(&report, &point));
        assert_eq!(judged.characteristic, point);
        assert_eq!((judged.decision.as_str(), judged.reason.as_deref()), ("NOT_DECIDABLE", Some("sampled_only")));
        assert!(judged.told.words().contains("in the file that"), "{judged:?}");
        assert_eq!(judged.record, Some(record.digest()));
        assert_eq!(judged.uncertainty.as_deref(), Some(record.uncertainty().class().wire()));
        assert!((judged.lower + 1e-4).abs() < 1e-15 && (judged.upper - 1e-4).abs() < 1e-15);
        assert!(!drawn.stale && judged.provisional);
        replays(&p, w.state.project.clone());
        assert!(cli(&mut p, &format!("compare point-add-label --source {point} --at 0,0,0")).is_err());
        // A later evaluation gives the label another source digest.
        let line = format!("compare point-evaluate --points {point} --actual {} --alignment {} --run b", id(4), id(3));
        w.run(&line).unwrap();
        let later = cli(&mut w.state.project, &format!("compare point-add-label --source {point}")).unwrap();
        assert_ne!(field(&later.1, "source_digest"), field(&label.1, "source_digest"));
        // The earlier label says that it is out of date and shows no decision that is not its own.
        let label = label.0[0];
        w.state.project.elements.insert(label, p.elements[&label].clone());
        let old = w.state.project.label(label).unwrap();
        assert!(old.stale && old.judged.is_none() && old.value == drawn.value);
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
    // Nothing decides a place, and at a wider angle the wall of a hole would count as the face.
    fail(format!("{good} {TOLERANCE} --decision-rule dr:simple-acceptance@1"), "scan.cloud.invalid_parameter");
    fail(format!("{good} {TOLERANCE} --max-angle 61deg"), "scan.cmp.invalid_parameter");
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
    fail(format!("{evaluate} {point} --actual {}", id(2)), "geo.frame.mismatch");
    fail(format!("{evaluate} {point} --actual {} --alignment {}", id(2), id(5)), "geo.frame.mismatch");
    fail(format!("{evaluate} {point} {point} {scan}"), "duplicate_result");
    fail(format!("{evaluate} {} {scan}", id(77)), "not_found");
    // Without a governing spec a place is described all the same, and has no record.
    let report = w.run(&format!("{evaluate} {bare} {scan}")).unwrap();
    assert_eq!(field(row(&report, &bare), "record"), &V::Null);
    assert!((num(field(row(&report, &bare), "value")) - 0.0002).abs() < 1e-6);
    assert!(against(row(&report, &bare)).contains(&"no_governing_spec".to_owned()));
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
    let line = format!("compare thickness-create-points --plan plan-1 --field {thickness}");
    let limits = "--lower 0.0025 --upper 0.0035";
    // One place on the top of the 2 mm region and one on that of the 3 mm region.
    let made = w.create(&format!("{line} {limits} --at 0.0101,0.0149,0.002,0.0301,0.0149,0.003"));
    made.iter().for_each(|p| w.declare(p, 1e-5));
    let report = w.run(&format!("compare point-evaluate --points {} {}", made[0], made[1])).unwrap();
    let scalar = w.state.project.scalar(thickness).unwrap();
    for (point, want, inside) in [(&made[0], 0.002, false), (&made[1], 0.003, true)] {
        let mut p = w.state.project.clone();
        let label = cli(&mut p, &format!("compare point-add-label --source {point}")).unwrap().0[0];
        let shown = p.label(label).unwrap().judged.unwrap();
        assert_eq!((shown.inside, shown.lower, shown.upper), (Some(inside), 0.0025, 0.0035));
        assert_eq!(shown.told.against[0], "surroundings_not_looked_at");
        assert_eq!(shown.told.words(), "Nobody looked at the measured points around this place.");
        let r = w.record(&report, point);
        assert!((r.value().value() - want).abs() < 1e-9);
        assert!(scalar.values.iter().any(|v| v.to_bits() == r.value().value().to_bits()));
        assert_eq!(r.algorithm().as_str(), "scan.thk.ray@1.0.0");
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
    let line = format!("compare edge-create-points --plan plan-1 --edge-comparison {}", made.0[0]);
    let trim = w.create(&format!("{line} --stations 3,7 --component trim --upper 0.0003 --lower -0.0003"));
    let normal = w.create(&format!("{line} --stations 3 --component normal --upper 0.0003 --lower -0.0003"));
    assert_eq!((trim.len(), normal.len()), (2, 1));
    trim.iter().chain(&normal).for_each(|p| w.declare(p, 1e-5));
    let all = format!("{} {} {}", trim[0], trim[1], normal[0]);
    let report = w.run(&format!("compare point-evaluate --points {all}")).unwrap();
    let rows = [(&trim[0], -0.0005, "OUT"), (&trim[1], -0.0005, "OUT"), (&normal[0], 0.0001, "IN")];
    for (point, want, outcome) in rows {
        let r = w.record(&report, point);
        assert!((r.value().value() - want).abs() < 2e-6);
        assert_eq!(verdict(&report, point), said(outcome, "surroundings_not_looked_at"));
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
    let env = Env {
        table: Some(&w.table),
        register: &w.register,
        statements: &w.statements,
        plans: &w.plans,
        pose_doubts: None,
    };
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
            .create(&format!("{} --upper 0.1mm --lower -0.1mm --search-radius 6mm", place_on(id(3), at, [0., 0., 1.])))
            .remove(0);
        w.declare(&point, 1e-5);
        point
    };
    let gone = [[0.0305, 0.0305, 0.], [0.0615, 0.03, 0.]].map(|at| create(&mut w, at));
    // The last one is beside the rim.
    let there = [[0.0204, 0.0307, 0.], [0.0534, 0.03, 0.], [0.0597, 0.03, 0.]].map(|at| create(&mut w, at));
    for (k, actual) in [id(1), filled, id(2)].into_iter().enumerate() {
        let all: Vec<&str> = gone.iter().chain(&there).map(String::as_str).collect();
        let line = format!("compare point-evaluate --points {} --actual {actual} --run r{k}", all.join(" "));
        let report = w.run(&line).unwrap();
        for point in &gone {
            assert_eq!(string(field(row(&report, point), "reason")), "no_match", "{k}");
        }
        for point in &there {
            assert_eq!(verdict(&report, point), clean(), "{k}");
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
    let point = w.create(&format!("{line} --upper 0.3mm --lower -0.3mm --search-radius 12mm")).remove(0);
    let evaluate = format!("compare point-evaluate --points {point} --actual {} --alignment {}", id(2), id(3));
    let report = w.run(&evaluate).unwrap();
    assert_eq!(verdict(&report, &point), clean());
    // An uncertainty that comes later, and then another tolerance, are new runs of the same data.
    w.declare(&point, 1e-5);
    let report = w.run(&evaluate).unwrap();
    assert_eq!(w.record(&report, &point).uncertainty().class(), EvidenceClass::Uec1);
    edit(&mut w, &point, &["upper"], V::Num(0.0001));
    let report = w.run(&evaluate).unwrap();
    assert_eq!(verdict(&report, &point).0, "OUT");
    // A place moved off the nominal is not a place on it.
    let good = w.state.gdt.clone();
    let off = turned(on(FACES[0], 0.01, 0., 0.0002));
    edit(&mut w, &point, &["position"], V::Arr(off.map(V::Num).to_vec()));
    assert_eq!(w.run(&evaluate).unwrap_err().code(), "scan.cmp.off_nominal");
    w.state.gdt = good;
    let bad: [(&[&str], V); 5] = [
        (&["source", "direction"], V::Arr([2., 0., 0.].map(V::Num).to_vec())),
        (&["source", "type"], V::Str("along".into())),
        (&["source", "search_radius"], V::Num(-1.)),
        (&["source", "max_angle"], V::Num(4.)),
        (&["lower"], V::Num(1.)),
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
    let env = Env {
        table: Some(&w.table),
        register: &w.register,
        statements: &w.statements,
        plans: &w.plans,
        pose_doubts: None,
    };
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
        let line = format!("{} --search-radius 2mm", place(put([0.; 3]), put([0., 0., 1.])));
        let point = w.create(&format!("{line} --upper 0.1mm --lower -0.1mm")).remove(0);
        w.declare(&point, 1e-5);
        w.first = w.state.clone();
        w.first.journal.clear();
        w.state.journal.clear();
        let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
        assert_eq!(verdict(&report, &point).0, "OUT");
        let value = num(field(row(&report, &point), "value"));
        assert!((value - 0.0003).abs() < 1e-9, "{value}");
        for actual in [smooth, later] {
            let report = w.run(&format!("{EVALUATE} {point} --actual {actual}")).unwrap();
            // The value alone would pass.
            let value = num(field(row(&report, &point), "value"));
            assert!(value.abs() < 0.00009, "{value}");
            assert!(says(&report, &point, "shape_changed"), "{:?}", row(&report, &point));
            let named = &list(field(&report, "changed_inputs"))[0];
            assert_eq!(string(field(&list(field(named, "steps"))[0], "command")), "mesh.smooth");
            assert!(num(field(named, "max_displacement")) > 0.0002);
            let r = w.record(&report, &point);
            // The point, the data and what had happened to it.
            assert_eq!(r.input_digests().len(), 3);
        }
        // The same small change leaves a clear answer and takes away one that hangs on it.
        let clear = format!("{EVALUATE} {point} --actual {little}");
        assert_eq!(verdict(&w.run(&clear).unwrap(), &point).0, "OUT");
        let close = w.create(&format!("{line} --upper 0.302mm --lower -0.3mm")).remove(0);
        w.declare(&close, 1e-7);
        let report = w.run(&format!("{EVALUATE} {close} --actual {little}")).unwrap();
        let value = num(field(row(&report, &close), "value"));
        assert!(value > 0.000302, "{value}");
        assert!(verdict(&report, &close) == said("OUT", "shape_changed"), "{:?}", row(&report, &close));
        let report = w.run(&format!("{EVALUATE} {close} --actual {}", id(2))).unwrap();
        assert_eq!(verdict(&report, &close).0, "IN");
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
        let rest = TOLERANCE;
        let typed = format!("{} {rest}", place(at(0.00015), n));
        assert_eq!(w.run(&typed).unwrap_err().code(), "scan.cmp.off_nominal");
        let out = w.run(&format!("{typed} --max-offset 0.2mm")).unwrap();
        assert!((num(field(&out, "offset")) - 0.00015).abs() < 1e-9);
        let point = string(&list(field(&out, "outputs"))[0]).to_owned();
        w.declare(&point, 1e-5);
        let report = w.run(&format!("{EVALUATE} {point} --actual {} --alignment {}", id(2), id(3))).unwrap();
        assert!((num(field(row(&report, &point), "value")) - 0.0002).abs() < 1e-6);
        assert_eq!(verdict(&report, &point).0, "OUT");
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
    let wide = TOLERANCE.replace("2mm", "4mm");
    let line = format!("{} {wide}", place([0.0011, 0.0023, 0.], [0., 0., 1.]));
    let point = w.create(&line).remove(0);
    w.declare(&point, 1e-5);
    for actual in [made[0], merged] {
        let report = w.run(&format!("{EVALUATE} {point} --actual {actual}")).unwrap();
        assert!(num(field(row(&report, &point), "value")).abs() < 2e-6);
        assert!(says(&report, &point, "pose_in_doubt"), "{:?}", row(&report, &point));
        // Only a lower bound of the error of a registration is known, so no size is told.
        let untold = list(field(field(row(&report, &point), "statement"), "could_miss_not_told")).to_vec();
        assert!(untold.iter().any(|c| string(c) == "placed_by_registration"), "{untold:?}");
        let named: Vec<&str> = list(field(&report, "registration_warnings")).iter().map(string).collect();
        assert!(named.contains(&"weak_pose") && named.contains(&words.as_str()), "{named:?}");
    }
    let report = w.run(&format!("{EVALUATE} {point} --actual {}", id(2))).unwrap();
    assert_eq!(verdict(&report, &point), clean());
    // A scan whose registration did not settle is not judged, and it gives no value: neither alone nor merged with
    // one that is judged.
    let line = format!("cloud register-pair --moving {} --fixed {}", id(3), id(2));
    let (made, _) =
        cli(&mut w.state.project, &format!("{line} --accept-not-converged --max-iterations 1 --max-samples 1000"))
            .unwrap();
    let marker = |c: Uuid| w.state.project.cloud(c).unwrap().registration.clone().unwrap().marker;
    assert_eq!(marker(made[0]).status().as_str(), "not_converged");
    let line = format!("cloud merge-clouds --clouds {} {}", made[0], made[1]);
    let merged = cli(&mut w.state.project, &line).unwrap().0[0];
    for actual in [made[0], merged] {
        let report = w.run(&format!("{EVALUATE} {point} --actual {actual}")).unwrap();
        let r = row(&report, &point);
        assert_eq!(verdict(&report, &point), said("NONE", "no_match"), "{r:?}");
        assert!(num(field(field(field(r, "statement"), "not_judged"), "scan_in_doubt")) > 0., "{r:?}");
        // Whatever else is left out by name.
        let far = w.state.project.cloud(id(2)).unwrap().data.clone();
        let far = (0..far.len()).find(|i| {
            let q = far.point(*i).unwrap();
            (2.5e-3..3.5e-3).contains(&(q[0] - 0.0011).hypot(q[1] - 0.0023))
        });
        let roots = w.state.project.measured(actual).unwrap();
        if let (Some(i), true) = (far, roots.iter().any(|r| r.0 == id(2))) {
            let line = format!("{EVALUATE} {point} --actual {actual} --excluded {}:{i} --exclusion-reason dust", id(2));
            let report = w.run(&line).unwrap();
            assert_eq!(verdict(&report, &point), said("NONE", "no_match"), "{:?}", row(&report, &point));
        }
    }
}

/// AC-10: the +x face is 0.2 mm out with a tolerance of 0.1 mm; nothing makes it pass.
#[test]
fn no_poor_data_makes_a_bad_face_pass() {
    for put in [same, turned] {
        let mut w = box_offset(put);
        let n = put(FACES[0][0]);
        let at = |u: f64, v: f64| put(on(FACES[0], u, v, 0.));
        let make = |w: &mut World, u: f64, v: f64, more: &str| {
            let point = w.create(&format!("{} {TOLERANCE} {more}", place(at(u, v), n))).remove(0);
            w.declare(&point, 1e-5);
            point
        };
        let point = make(&mut w, 0.0111, -0.0203, "");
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
        assert_eq!(verdict(&report, &point).0, "OUT");
        assert!((num(field(row(&report, &point), "value")) - 0.00012).abs() < 1e-9);

        // Flipped normals: no match.
        let line = format!("mesh invert-normals --mesh {}", id(2));
        let flipped = cli(&mut w.state.project, &line).unwrap().0[0];
        let report = w.run(&with(&point, flipped, "flipped")).unwrap();
        assert_eq!(verdict(&report, &point), said("NONE", "no_match"));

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
        assert_eq!(verdict(&report, &point), said("NONE", "no_match"));
        assert_eq!(
            string(field(&list(field(&list(field(&report, "changed_inputs"))[0], "steps"))[0], "command")),
            "mesh.cut_plane"
        );

        // Thinned to nearly nothing.
        let line = format!("mesh thin --mesh {} --target 1", id(2));
        let thin = cli(&mut w.state.project, &line).unwrap().0[0];
        let report = w.run(&with(&point, thin, "thin")).unwrap();
        assert_ne!(verdict(&report, &point), clean());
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
        assert_eq!(verdict(&report, &point).0, "OUT");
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
    let line = format!("compare thickness-create-points --plan plan-1 --field {}", made[0]);
    let point =
        w.create(&format!("{line} --lower 0.0025 --upper 0.0035 --at 0.0301,0.0149,0.003 --snap 2mm")).remove(0);
    w.declare(&point, 1e-5);
    let report = w.run(&format!("{EVALUATE} {point}")).unwrap();
    assert!(says(&report, &point, "shape_changed"), "{:?}", row(&report, &point));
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
        let line = format!("{} {TOLERANCE}", place(put([0.; 3]), put([0., 0., 1.])));
        let point = w.create(&line).remove(0);
        w.declare(&point, 1e-5);
        let report = w.run(&format!("{EVALUATE} {point} --actual {}", made[0].0[0])).unwrap();
        // The value alone would pass.
        assert!(num(field(row(&report, &point), "value")).abs() < 0.00009);
        assert!(says(&report, &point, "shape_changed"), "{:?}", row(&report, &point));
        let named = &list(field(&report, "changed_inputs"))[0];
        assert_eq!(string(field(&list(field(named, "steps"))[0], "command")), "mesh.polygonize_cloud");
        assert_eq!(num(field(named, "max_displacement")), distance);
        // The same without a peak loses nothing and is decided.
        let report = w.run(&format!("{EVALUATE} {point} --actual {}", made[1].0[0])).unwrap();
        assert_eq!(verdict(&report, &point), clean());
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
        let line = format!("compare edge-create-points --plan plan-1 --edge-comparison {comparison}");
        let point =
            w.create(&format!("{line} --stations 3 --component normal --upper 0.0003 --lower -0.0003")).remove(0);
        w.declare(&point, 1e-5);
        let report = w.run(&format!("{EVALUATE} {point}")).unwrap();
        verdicts.push(against(row(&report, &point)));
    }
    assert_eq!(verdicts, [["surroundings_not_looked_at"].as_slice(), &["surroundings_not_looked_at", "shape_changed"]]);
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
    let point = w.create(&format!("{} {TOLERANCE}", place([0.; 3], [0., 0., 1.]))).remove(0);
    w.declare(&point, 1e-5);
    for (actual, known) in [(id(2), true), (made[0], false)] {
        let line = format!("{EVALUATE} {point} --actual {actual}");
        let report = w.run(&line).unwrap();
        if known {
            assert_ne!(verdict(&report, &point), said("IN", "pose_in_doubt"));
            continue;
        }
        assert!(says(&report, &point, "pose_in_doubt"), "{:?}", row(&report, &point));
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
            let point = w.create(&format!("{} {tolerance}", place(*p, *n))).remove(0);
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
            for (k, (v, r)) in found.iter().zip(list(field(&report, "points"))).enumerate() {
                let lost = against(r).contains(&"shape_changed".to_owned());
                assert!(lost == (k < 3) && (k < 3 || *v == clean()), "{k}: {r:?}");
            }
            let rows = list(field(&report, "points"));
            for (k, r) in rows.iter().enumerate() {
                assert_eq!(string(field(r, "displacement_of")), "place");
                let d = num(field(r, "displacement"));
                assert!(if k < 3 { (d - 0.0003).abs() < 1e-5 } else { d < 1e-9 }, "{k} {d}");
            }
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
        assert!(found.iter().all(|v| *v == clean() || v.1.as_deref() == Some("shape_changed")), "{found:?}");
        decided.push(found.iter().filter(|v| **v == clean()).count());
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
                refused += usize::from(v.0 != "OUT");
                caught += usize::from(v.0 == "OUT");
                assert_ne!(*v, clean(), "shape {shape} step {next} at {q:?}: {true_value}");
            } else {
                good += 1;
                could += usize::from(clear);
                passed += usize::from(*v == clean());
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
        let (kept, report) = cli(&mut p, &line).unwrap();
        assert!(num(field(&report, "removed")) >= 1.);
        let line = format!("mesh polygonize-cloud --cloud {} --resolution 0.6mm --max-gap 1.2mm", kept[0]);
        let made = cli(&mut p, &line).unwrap().0[0];
        let mut w = World::new(p);
        let line = format!("{} {TOLERANCE}", place(put([0.0001, 0.0001, 0.]), up));
        let point = w.create(&line).remove(0);
        w.declare(&point, 1e-6);
        w.first = w.state.clone();
        w.first.journal.clear();
        w.state.journal.clear();
        for actual in [id(2), kept[0], made] {
            let line = format!("{EVALUATE} {point} --actual {actual}");
            let report = w.run(&line).unwrap();
            let r = row(&report, &point);
            // The value alone would pass.
            assert!(num(field(r, "value")).abs() < 1e-5);
            assert!(says(&report, &point, "points_outside_limits"), "{:?}", row(&report, &point));
            let beside = field(field(r, "statement"), "this_face");
            assert_eq!(num(field(beside, "outside_limits")), 1.);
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
            assert_eq!(verdict(&report, &point), clean());
            assert_eq!(string(field(&report, "exclusion_reason")), "dust");
            let said = field(row(&report, &point), "statement");
            let count = |of: &str, k: &str| num(field(field(said, of), k));
            assert_eq!((count("this_face", "outside_limits"), count("not_judged", "left_out")), (0., 1.));
            assert_eq!(count("not_judged", "left_out_outside_limits"), 1.);
            assert!(
                string(field(said, "text")).contains("1 point was left out by name, 1 of them outside"),
                "{said:?}"
            );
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
    // And a chain: what is left after the outliers were removed is registered to another scan.
    let line = format!("cloud remove-outliers --cloud {} --method radius --radius 0.4mm --min-count 6", made[0]);
    let kept = cli(&mut p, &line).unwrap();
    assert!(num(field(&kept.1, "removed")) >= 1.);
    let other: Vec<V3> = flat.iter().map(|q| [q[0] - 0.00005, q[1], q[2] + 0.00002]).collect();
    p.elements.insert(id(4), oriented(&other, &normals));
    let chain = cli(&mut p, &format!("cloud register-pair --moving {} --fixed {}", kept.0[0], id(4))).unwrap().0;
    for cloud in [made[0], chain[0]] {
        let roots = p.measured(cloud).unwrap();
        assert_eq!(roots.iter().map(|r| r.0).collect::<Vec<_>>(), [id(3)]);
    }
    let mut w = World::new(p);
    let line = format!("{} {TOLERANCE} --max-angle 60deg", place(flat[60 * 121 + 60], normals[60 * 121 + 60]));
    let point = w.create(&line).remove(0);
    // The second scan was moved by so much, and the first one with it.
    let up = normals[60 * 121 + 60];
    for (actual, moved) in [(made[0], 0.), (chain[0], 0.00002 * up[2] - 0.00005 * up[0])] {
        let report = w.run(&format!("{EVALUATE} {point} --actual {actual}")).unwrap();
        let beside = field(field(row(&report, &point), "statement"), "this_face");
        assert_eq!(num(field(beside, "outside_limits")), 1., "{:?}", row(&report, &point));
        let worst = &list(field(beside, "worst"))[0];
        assert_eq!(string(field(worst, "point")), format!("{}:{}", id(3), 60 * 121 + 60));
        assert!((num(field(worst, "deviation")) - 0.0003 - moved).abs() < 1e-5, "{worst:?}");
    }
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
