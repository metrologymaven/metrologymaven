//! Scan commands against a nominal CAD body of the project's geometry, over the project bus
//! (`SCAN.CMP.FIELD`, `SCAN.SECT.CUT`), and labels on what they find (`SCAN.CMP.LABEL`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
#[path = "../../fid-scan-cmd/tests/synth/mod.rs"]
mod synth;
use common::{journal_headers, new_project, obj, plain_host, roots, send, temp_dir, text_at, tracker, Track};
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_geo_cad::{body_digest, encode};
use fid_geo_cmd::scan_def::text;
use fid_geo_cmd::{ElementFacts, GeoEntry, OriginKind, TreeEntry};
use fid_geo_types::{Aabb, CadBodyRef, GeometryElement, PointCloud};
use fid_project::Uuid;
use fid_store::OpenMode;
use fid_surface::Outcome;
use std::{collections::BTreeMap, path::Path, sync::Arc};
use synth::{step_plate, step_plate_body, DEPTH, FRAME, STEPS, WIDTH};

/// How much thicker the scanned part is.
const EXCESS: f64 = 2e-5;

/// Element 1 is the CAD body, element 2 the mesh of a thicker part, element 3 the points of its underside. `intact` is whether the stored body
/// is the one the project names.
fn session(base: &Path, intact: bool) -> Track {
    let composition = Composition::workspace().unwrap().with_geometry_loader(move |_, state| {
        let body = step_plate_body();
        let digest = body_digest(&body);
        let mut bytes = encode(&body);
        if !intact {
            let last = bytes.len() - 1;
            bytes[last] ^= 1;
        }
        state.source = Arc::new(BTreeMap::from([(digest, bytes)]));
        let bounds = Aabb::new([0.; 3], [3. * WIDTH, DEPTH, STEPS[2]]);
        let cad = GeometryElement::CadBody(CadBodyRef::new(FRAME, *body.id(), digest, bounds.unwrap()));
        let mesh = GeometryElement::Mesh(step_plate(5, STEPS.map(|z| z + EXCESS), |_, _| false).0);
        let under: Vec<[f64; 3]> = (0..600).map(|i| [f64::from(i % 30) * 1e-3, f64::from(i / 30) * 1e-3, 0.]).collect();
        let under = GeometryElement::PointCloud(PointCloud::from_points(FRAME, &under).unwrap());
        for (key, element) in [(1, cad), (2, mesh), (3, under)] {
            let id = Uuid::from_u128(key);
            let facts = ElementFacts::of(&element).unwrap();
            let entry = GeoEntry { element, facts, origin: OriginKind::Imported, source_id: Some(id.to_string()) };
            state.tree.insert(id, TreeEntry::Geometry(Box::new(entry)));
        }
        Ok(())
    });
    let mut h =
        InProcessHost::with_host(plain_host(), PortKind::Cli, roots("work", "export", base), composition).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}
fn commit(t: &mut Track, command: &str, params: &[(&str, V)]) -> V {
    let response = send(t, command, obj(params));
    assert_eq!(response.outcome, Outcome::Committed, "{command}: {response:?}");
    response.result.unwrap()
}
fn at<'a>(v: &'a V, k: &str) -> &'a V {
    let V::Obj(o) = v else { panic!() };
    o.get(k).unwrap_or_else(|| panic!("{k}: {v:?}"))
}
fn number(v: &V, k: &str) -> f64 {
    let V::Num(x) = at(v, k) else { panic!("{k}: {v:?}") };
    *x
}
fn element(result: &V) -> V {
    let V::Arr(outputs) = at(result, "outputs") else { panic!() };
    text(&text_at(&outputs[0], &["element"]).unwrap())
}

#[test]
fn a_scan_is_compared_with_the_cad_body_of_the_project() {
    let base = temp_dir("scan-cad");
    let dir = new_project(&base);
    let id = |k| text(&Uuid::from_u128(k).to_string());
    let mut t = session(&base, true);

    // A section along the steps: the top is 0.02 mm high everywhere, the bottom fits.
    let definition = text("single:y=0.01");
    let without = [("definition", definition), ("actual", id(2)), ("nominal", id(1))];
    // Every command that puts a scan on a nominal asks by which alignment.
    let refusal = format!("{:?}", send(&mut t, "compare.section_create@1", obj(&without)));
    assert!(refusal.contains("no_active_alignment"), "{refusal}");
    let section = [&without[..], &[("alignment", text("none"))]].concat();
    let made = commit(&mut t, "compare.section_create@1", &section);
    let compare = [("section", element(&made)), ("spacing", V::Num(5e-4)), ("max_distance", V::Num(1e-4))];
    let compared = commit(&mut t, "compare.section_compare@1", &compare);
    let V::Arr(planes) = at(at(&compared, "report"), "planes") else { panic!() };
    assert_eq!(planes.len(), 1);
    assert!((number(&planes[0], "max") - EXCESS).abs() < 1e-12 && number(&planes[0], "min").abs() < 1e-12);

    let surface = [
        ("actual", id(2)),
        ("nominal", id(1)),
        ("alignment", text("none")),
        ("method", text("normal")),
        ("max_distance", V::Num(1e-4)),
        ("max_angle", V::Num(0.5)),
    ];
    let field = commit(&mut t, "compare.surface_cad@1", &surface);
    let report = at(&field, "report");
    assert!(number(report, "valid") > 3000. && number(report, "no_match") == 0.);
    drop(t);

    // The project opens again and gives the same answers.
    let mut t = session(&base, true);
    assert_eq!(commit(&mut t, "compare.section_compare@1", &compare), compared);
    assert_eq!(commit(&mut t, "compare.surface_cad@1", &surface), field);
    assert_eq!(journal_headers(&dir).len(), 5);
}

#[test]
fn a_damaged_cad_body_is_refused() {
    let base = temp_dir("scan-cad-damaged");
    let dir = new_project(&base);
    let id = |k| text(&Uuid::from_u128(k).to_string());
    let mut t = session(&base, false);
    let section = [("definition", text("single:y=0.01")), ("nominal", id(1))];
    let answer = send(&mut t, "compare.section_create@1", obj(&section));
    assert_eq!(answer.outcome, Outcome::Failed);
    assert!(format!("{answer:?}").contains("body_corrupt"), "{answer:?}");
    assert_eq!(journal_headers(&dir).len(), 0);
}

#[test]
fn deviations_are_labelled_on_the_project_bus() {
    let base = temp_dir("scan-labels");
    let dir = new_project(&base);
    let id = |k| text(&Uuid::from_u128(k).to_string());
    let mut t = session(&base, true);
    let surface = [
        ("actual", id(2)),
        ("nominal", id(1)),
        ("alignment", text("none")),
        ("method", text("normal")),
        ("max_distance", V::Num(1e-4)),
        ("max_angle", V::Num(0.5)),
    ];
    let field = element(&commit(&mut t, "compare.surface_cad@1", &surface));
    let at = V::Arr([WIDTH / 2., DEPTH / 2., STEPS[0] + EXCESS].map(V::Num).to_vec());
    let one = [("source", field.clone()), ("at", at), ("snap", V::Num(0.001))];
    let label = commit(&mut t, "compare.point_add_label@1", &one);
    let report = crate::at(&label, "report");
    assert!((number(report, "value") - EXCESS).abs() < 1e-12);
    let frame = Uuid::from_bytes(FRAME.to_bytes()).to_string();
    assert_eq!((crate::at(report, "frame"), crate::at(report, "quantity")), (&text(&frame), &text("deviation")));
    let search = [("field", field), ("count", V::Num(4.)), ("separation", V::Num(0.005))];
    let extremes = [("extremes", element(&commit(&mut t, "compare.extreme_search@1", &search)))];
    let labels = commit(&mut t, "compare.point_add_labels_extremes@1", &extremes);
    let V::Arr(made) = crate::at(&labels, "outputs") else { panic!() };
    assert!(made.len() >= 4, "{}", made.len());
    drop(t);
    // They are there again when the project is opened, with the same content.
    let mut t = session(&base, true);
    assert_eq!(commit(&mut t, "compare.point_add_label@1", &one), label);
    assert_eq!(commit(&mut t, "compare.point_add_labels_extremes@1", &extremes), labels);
    let missing = [("source", id(9)), one[1].clone()];
    assert_eq!(send(&mut t, "compare.point_add_label@1", obj(&missing)).outcome, Outcome::Failed);
    assert_eq!(journal_headers(&dir).len(), 6);
}

/// Comparison points through the bus (`SCAN.CMP.CPT` REQ-024): the value, its limits and what speaks against
/// the place, but no decision and no record. The project opens again with them.
#[test]
fn comparison_points_are_read_on_the_project_bus() {
    let base = temp_dir("scan-points");
    let dir = new_project(&base);
    let id = |k| text(&Uuid::from_u128(k).to_string());
    let mut t = session(&base, true);
    let numbers = |v: [f64; 3]| V::Arr(v.map(V::Num).to_vec());
    let place = |upper: f64| {
        [
            ("nominal", id(1)),
            ("position", numbers([WIDTH / 2., DEPTH / 2., STEPS[0]])),
            ("direction", numbers([0., 0., 1.])),
            // The mesh has cells of 1 mm.
            ("search_radius", V::Num(6e-3)),
            ("lower", V::Num(-1e-5)),
            ("upper", V::Num(upper)),
        ]
    };
    let mut points = Vec::new();
    for upper in [5e-5, 1e-5] {
        let made = commit(&mut t, "compare.point_create@1", &place(upper));
        let V::Arr(made) = at(&made, "outputs") else { panic!() };
        points.push(made[0].clone());
    }
    let mut evaluate = vec![("points", V::Arr(points.clone())), ("actual", id(2))];
    // Nothing says where the scan lies until an alignment is chosen or none is asked for.
    let refusal = format!("{:?}", send(&mut t, "compare.point_evaluate@1", obj(&evaluate)));
    assert!(refusal.contains("no_active_alignment"), "{refusal}");
    evaluate.push(("alignment", text("none")));
    let report = commit(&mut t, "compare.point_evaluate@1", &evaluate);
    let V::Arr(rows) = at(&report, "points") else { panic!() };
    for (row, inside) in rows.iter().zip([true, false]) {
        assert!((number(row, "value") - EXCESS).abs() < 1e-12, "{row:?}");
        assert_eq!(at(at(row, "comparison"), "inside"), &V::Bool(inside));
        assert_eq!((at(row, "decision"), at(row, "record")), (&text("NOT_DECIDABLE"), &V::Null));
        assert_eq!(at(row, "reason"), &text("sampled_only"));
        let V::Arr(against) = at(row, "speaks_against") else { panic!() };
        let codes: Vec<&V> = against.iter().map(|a| at(a, "reason")).collect();
        let out = if inside { None } else { Some("points_outside_limits") };
        let want: Vec<V> = out.into_iter().chain(["no_governing_spec", "no_uncertainty"]).map(text).collect();
        assert!(codes.into_iter().eq(&want), "{row:?}");
    }
    // Not with the axes of another frame, and not in a plan that is not there.
    for extra in [("frame", id(3)), ("plan", text("other"))] {
        let wrong = [&place(5e-5)[..], &[("type", text("axis_x")), extra]].concat();
        assert_eq!(send(&mut t, "compare.point_create@1", obj(&wrong)).outcome, Outcome::Failed);
    }
    // A plan of the project can be named.
    let part = commit(&mut t, "project.create_part@1", &[("label", text("Housing"))]);
    let in_part = [("part", at(&part, "part").clone()), ("label", text("A"))];
    let revision = commit(&mut t, "project.create_revision@1", &in_part);
    let plan = commit(&mut t, "project.create_plan@1", &[("revision", at(&revision, "revision").clone())]);
    let own = [&place(5e-5)[..], &[("plan", at(&plan, "plan").clone())]].concat();
    commit(&mut t, "compare.point_create@1", &own);
    let label = commit(&mut t, "compare.point_add_label@1", &[("source", points[0].clone())]);
    assert!((number(at(&label, "report"), "value") - EXCESS).abs() < 1e-12);
    drop(t);
    let mut t = session(&base, true);
    assert_eq!(commit(&mut t, "compare.point_evaluate@1", &evaluate), report);
    assert_eq!(commit(&mut t, "compare.point_add_label@1", &[("source", points[0].clone())]), label);
    assert_eq!(journal_headers(&dir).len(), 10);
}

/// SCAN.CLOUD.NORM: the nominal chooses the side of a patch whose side was guessed, through the alignment that every
/// command needs that puts a scan on a nominal.
#[test]
fn the_nominal_turns_a_patch_that_was_guessed_wrong() {
    let base = temp_dir("scan-vote");
    let dir = new_project(&base);
    let id = |k| text(&Uuid::from_u128(k).to_string());
    let mut t = session(&base, true);
    let raw = element(&commit(&mut t, "cloud.estimate_normals@1", &[("cloud", id(3)), ("k", V::Num(8.))]));
    let orient = [("cloud", raw), ("mode", text("propagate")), ("nominal", id(1))];
    let refusal = format!("{:?}", send(&mut t, "cloud.orient_normals@1", obj(&orient)));
    assert!(refusal.contains("no_active_alignment"), "{refusal}");
    let orient = [&orient[..], &[("alignment", text("none"))]].concat();
    let made = commit(&mut t, "cloud.orient_normals@1", &orient);
    // Alone, the underside is guessed to face up.
    assert_eq!(number(at(at(&made, "report"), "nominal_vote"), "turned"), 1., "{made:?}");
    drop(t);
    let mut t = session(&base, true);
    assert_eq!(commit(&mut t, "cloud.orient_normals@1", &orient), made);
    assert_eq!(journal_headers(&dir).len(), 3);
}

/// Limits given with a comparison are a step of the same command: the comparison is the one that it is without them,
/// undo takes both back at once, and a replay gives the same (SCAN.CMP.BAND).
#[test]
fn a_comparison_takes_limits_with_it() {
    let base = temp_dir("scan-limits");
    new_project(&base);
    let id = |k| text(&Uuid::from_u128(k).to_string());
    let mut t = session(&base, true);
    let surface = [
        ("actual", id(2)),
        ("nominal", id(1)),
        ("alignment", text("none")),
        ("method", text("normal")),
        ("max_distance", V::Num(1e-4)),
        ("max_angle", V::Num(0.5)),
    ];
    // There has to be something before what is undone.
    commit(&mut t, "project.create_group@1", &[("name", text("first"))]);
    let limits = [("lower", V::Num(-1e-5)), ("upper", V::Num(1e-5))];
    let both = [&surface[..], &limits].concat();
    // Limits that cross are refused before anything is measured.
    let crossed = [&surface[..], &[("lower", V::Num(1.)), ("upper", V::Num(0.))]].concat();
    assert!(format!("{:?}", send(&mut t, "compare.surface_cad@1", obj(&crossed))).contains("--lower is above --upper"));
    let made = commit(&mut t, "compare.surface_cad@1", &both);
    let field = [("field", element(&made))];
    let told = at(at(&made, "report"), "limits").clone();
    // The top is 0.02 mm too high, everything else fits.
    let points = at(&told, "points");
    let [of, above] = ["of", "above"].map(|k| number(points, k));
    assert!(above > 100. && above < of && number(points, "below") == 0., "{told:?}");
    assert_eq!(number(points, "within") + above, of);
    let show = |t: &mut Track| send(t, "compare.show_limits@1", obj(&field)).result;
    assert_eq!(show(&mut t), Some(told.clone()));
    commit(&mut t, "journal.undo@1", &[]);
    assert!(show(&mut t).is_none(), "the comparison is still there");
    commit(&mut t, "journal.redo@1", &[]);
    assert_eq!(show(&mut t), Some(told.clone()));
    // Without the limits it is the same comparison, and that keeps them.
    let without = commit(&mut t, "compare.surface_cad@1", &surface);
    assert_eq!(at(&without, "outputs"), at(&made, "outputs"));
    let V::Obj(mut report) = at(&made, "report").clone() else { panic!() };
    report.remove("limits");
    assert_eq!(at(&without, "report"), &V::Obj(report));
    assert_eq!(show(&mut t), Some(told.clone()));
    // One limit replaces both, and the other one is said to be gone.
    let upper = commit(&mut t, "compare.set_limits@1", &[field[0].clone(), ("upper", V::Num(1e-4))]);
    let said = text_at(&upper, &["text"]).unwrap();
    assert!(said.starts_with("The lower limit -0.01 mm was removed. None of the "), "{said}");
    commit(&mut t, "compare.remove_limits@1", &field);
    assert_eq!(at(&show(&mut t).unwrap(), "limits"), &V::Null);
    let again = format!("{:?}", send(&mut t, "compare.remove_limits@1", obj(&field)));
    assert!(again.contains("scan.cmp.no_limits"), "{again}");
    commit(&mut t, "journal.undo@1", &[("steps", V::Num(2.))]);
    drop(t);
    // Opened again, and run again from the journal.
    let mut t = session(&base, true);
    assert_eq!(show(&mut t), Some(told));
    let report = send(&mut t, "journal.replay_exact@1", obj(&[])).result.unwrap();
    let V::Arr(entries) = at(&report, "entries") else { panic!() };
    for entry in entries {
        let not_yet = text_at(entry, &["reason"]).is_some_and(|r| r.ends_with("are not replayed yet"));
        assert!(not_yet || text_at(entry, &["outcome"]).as_deref() == Some("IDENTICAL"), "{entry:?}");
    }
}
