//! Programs that inspect a scan: recorded on one part, run on the next (decision D-099). What a run finds on
//! the second part is what a person finds there by hand, and not what the recorded part had.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "../../fid-scan-cmd/tests/synth/mod.rs"]
mod synth;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_geo_cad::{body_digest, encode, Body};
use fid_geo_cmd::{ElementFacts, GeoEntry, OriginKind, TreeEntry};
use fid_geo_types::{Aabb, AttributeSet, CadBodyRef, GeometryElement, Mesh, PointBuffer, PointCloud};
use fid_io_mesh::builder::{BuiltMesh, MeshImportCounts, SourcePrecision};
use fid_io_mesh::tmf;
use fid_project::Uuid;
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use synth::{edge_fixture, icosphere, plate_body, step_plate, step_plate_body, DEPTH, FRAME, STEPS, WIDTH};

fn s(text: &str) -> CValue {
    CValue::Str(text.to_owned())
}

/// The nominal body, its mesh, the plate with the edge, and of each part the mesh, two scans, the sheet and a ball with a
/// hole.
const NOMINAL: u128 = 1;
const NOMINAL_MESH: u128 = 2;
const PLATE: u128 = 3;
/// The things of the recorded part; those of the next one are 10 more.
const PART: u128 = 10;
const SCAN_A: u128 = 11;
const SCAN_B: u128 = 12;
const SHEET: u128 = 13;
const BALL: u128 = 14;

fn id(n: u128) -> String {
    Uuid::from_u128(n).to_string()
}

/// A scan of 60 by 40 points on a surface with bumps `high`, lifted by `z`.
fn scan(x0: f64, z: f64, high: f64) -> PointCloud {
    let (mut points, mut normal) = (Vec::new(), [Vec::new(), Vec::new(), Vec::new()]);
    for i in 0..2400 {
        let (x, y) = (x0 + 0.0005 * f64::from(i % 60), 0.0005 * f64::from(i / 60));
        let (u, v) = (x / 0.006, y / 0.005);
        let slope = [high / 0.006 * u.cos() * v.cos(), -high / 0.005 * u.sin() * v.sin()];
        let len = (slope[0] * slope[0] + slope[1] * slope[1] + 1.).sqrt();
        points.push([x, y, z + high * u.sin() * v.cos()]);
        [-slope[0] / len, -slope[1] / len, 1. / len].iter().zip(&mut normal).for_each(|(c, n)| n.push(*c));
    }
    let attrs = AttributeSet { normal: Some(normal), ..Default::default() };
    PointCloud::new(FRAME, PointBuffer::from_points(&points), attrs).unwrap()
}

/// A ball with one triangle missing.
fn ball(radius: f64) -> Mesh {
    let whole = icosphere(radius, 2);
    let points: Vec<[f64; 3]> = (0..whole.vertex_count()).map(|i| whole.vertex(i).unwrap()).collect();
    Mesh::from_points(FRAME, &points, &whole.triangles().skip(1).collect::<Vec<_>>()).unwrap()
}

/// A mesh of the stepped plate with every step `excess` higher than the nominal.
fn part_with(seed: u64, excess: [f64; 3]) -> Mesh {
    step_plate(seed, std::array::from_fn(|k| STEPS[k] + excess[k]), |_, _| false).0
}

fn part(seed: u64, excess: f64) -> Mesh {
    part_with(seed, [excess; 3])
}

fn session(base: &Path) -> Track {
    session_of(base, Composition::workspace().unwrap())
}

fn session_of(base: &Path, program: Composition) -> Track {
    let composition = program.with_geometry_loader(|_, state| {
        let mut bodies = BTreeMap::new();
        let mut cad = |body: &Body, low: [f64; 3], high: [f64; 3]| {
            let digest = body_digest(body);
            bodies.insert(digest, encode(body));
            GeometryElement::CadBody(CadBodyRef::new(FRAME, *body.id(), digest, Aabb::new(low, high).unwrap()))
        };
        let mesh = GeometryElement::Mesh;
        let cloud = |x0, z, high| GeometryElement::PointCloud(scan(x0, z, high));
        let all = [
            (NOMINAL, cad(&step_plate_body(), [0.; 3], [3. * WIDTH, DEPTH, STEPS[2]])),
            (PLATE, cad(&plate_body(), [-0.1, -0.05, 0.], [0.1, 0.05, 0.])),
            (NOMINAL_MESH, mesh(part(5, 0.))),
            (PART, mesh(part(6, 2e-5))),
            (PART + 10, mesh(part(7, 5e-5))),
            (SCAN_A, cloud(0., 0., 0.0015)),
            (SCAN_B, cloud(0.01, 0.0001, 0.0015)),
            (SCAN_A + 10, cloud(0., 0., 0.0014)),
            (SCAN_B + 10, cloud(0.01, 0.0001, 0.0014)),
            (BALL, mesh(ball(0.01))),
            (BALL + 10, mesh(ball(0.011))),
            (SHEET, mesh(edge_fixture("edge_plate_notch"))),
            (SHEET + 10, mesh(edge_fixture("edge_plate_trimmed"))),
        ];
        for (key, element) in all {
            let facts = ElementFacts::of(&element).unwrap();
            let id = Uuid::from_u128(key);
            let entry = GeoEntry { element, facts, origin: OriginKind::Imported, source_id: Some(id.to_string()) };
            state.tree.insert(id, TreeEntry::Geometry(Box::new(entry)));
        }
        state.source = Arc::new(bodies);
        Ok(())
    });
    let mut h =
        InProcessHost::with_host(confirming_host(), PortKind::Cli, roots("work", "export", base), composition).unwrap();
    h.confirm_human().unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}

fn done(what: &str, e: Envelope) -> CValue {
    assert!(matches!(e.outcome, Outcome::Committed | Outcome::Computed), "{what}: {e:?}");
    e.result.unwrap()
}

fn go(t: &mut Track, command: &str, args: &[(&str, CValue)]) -> CValue {
    let answer = send(t, command, obj(args));
    done(command, answer)
}

fn text(v: &CValue, key: &str) -> String {
    text_at(v, &[key]).unwrap_or_else(|| panic!("{key}: {v:?}"))
}

fn list<'a>(v: &'a CValue, key: &str) -> &'a [CValue] {
    let CValue::Obj(o) = v else { panic!("{v:?}") };
    let Some(CValue::Arr(items)) = o.get(key) else { panic!("{key}: {v:?}") };
    items
}

/// A step of a session: the name of what it makes, the command and its arguments. `$name` is what an earlier
/// step made, `$name.1` its second output.
type Step = (&'static str, &'static str, &'static str);

/// Does `steps` with the `things` that have a name: the entry of each step, and the names it gave.
fn by_hand(t: &mut Track, steps: &[Step], things: &mut BTreeMap<String, String>) -> Vec<String> {
    let mut entries = Vec::new();
    for (name, command, args) in steps {
        let mut args = (*args).to_owned();
        for (name, id) in things.iter() {
            args = args.replace(&format!("\"${name}\""), &format!("\"{id}\""));
        }
        assert!(!args.contains("\"$"), "{command}: {args}");
        let answer = send(t, &format!("{command}@1"), fid_canon::parse(args.as_bytes()).unwrap());
        entries.push(answer.journal_entry_hash.clone().unwrap_or_else(|| panic!("{command}: {answer:?}")));
        let made = done(command, answer);
        for (i, output) in list(&made, "outputs").iter().enumerate() {
            let id = text(output, "element");
            things.insert(if i == 0 { (*name).to_owned() } else { format!("{name}.{i}") }, id);
        }
    }
    entries
}

/// What the scan commands of `branch` made, one row for each: the command with what it was given, what it made and
/// the digest of everything it answered.
fn made_on(dir: &Path, branch: &str) -> Vec<(String, CValue)> {
    let store = fid_store::Store::open(dir, OpenMode::Read).unwrap();
    let mut out = Vec::new();
    fid_journal::Journal::visit_verified_store(&store, "record", |e| {
        let events = e.payload().values.get(&fid_journal::Field::Events).filter(|_| e.header().branch == branch);
        if let Some(CValue::Arr(events)) = events {
            for event in events {
                let CValue::Obj(event) = event else { panic!() };
                let CValue::Obj(body) = &event["body"] else { panic!() };
                let Some(CValue::Str(command)) = body.get("command") else { continue };
                let row = obj(&["params", "project_outputs", "result_digest"].map(|k| (k, body[k].clone())));
                out.push((command.clone(), row));
            }
        }
        Ok::<(), fid_bus::error::BusError>(())
    })
    .unwrap()
    .unwrap();
    out
}

/// Records `steps` on the first part, makes a program of them, runs it on the next part and does the same
/// there by hand. `own` are the names of the things of a part, and `shared` those of the program.
fn on_the_next_part(
    name: &str,
    before: &[Step],
    steps: &[Step],
    own: &[(&str, u128)],
    shared: &[(&str, u128)],
) -> Again {
    let base = temp_dir(name);
    let dir = new_project(&base);
    let mut t = session(&base);
    let named = |all: &[(&str, u128)], more: u128| -> BTreeMap<String, String> {
        all.iter().map(|(name, n)| ((*name).to_owned(), id(n + more))).collect()
    };
    let mut kept = named(shared, 0);
    by_hand(&mut t, before, &mut kept);
    let with = |own: BTreeMap<String, String>| kept.clone().into_iter().chain(own).collect::<BTreeMap<_, _>>();
    let entries = by_hand(&mut t, steps, &mut with(named(own, 0)));

    let used = |id: &&String| {
        let name = kept.iter().find(|(_, other)| other == id).unwrap().0;
        steps.iter().any(|(_, _, args)| args.contains(&format!("\"${name}\"")))
    };
    let mut all: Vec<String> = kept.values().filter(used).cloned().collect();
    all.extend(own.iter().map(|(_, n)| id(*n)));
    let range = [
        ("from", s(&entries[0])),
        ("shared", CValue::Arr(all.iter().map(|id| s(id)).collect())),
        ("to", s(entries.last().unwrap())),
    ];
    let made = go(&mut t, "program.from_journal@1", &range);
    let (program, mut digest) = (text(&made, "program_id"), text(&made, "draft_digest"));
    let shown = go(&mut t, "program.show@1", &[("program", s(&program)), ("view", s("command"))]);
    let mut binding = Vec::new();
    for ((_, command, args), item) in steps.iter().zip(list(&shown, "items")) {
        let CValue::Obj(args) = fid_canon::parse(args.as_bytes()).unwrap() else { panic!() };
        for (arg, value) in args {
            let Some((_, n)) = own.iter().find(|(name, _)| value == s(&format!("${name}"))) else { continue };
            let param = format!("p{}", binding.len());
            let ask = [
                ("arg", s(&arg)),
                ("expected_digest", s(&digest)),
                ("name", s(&param)),
                ("program", s(&program)),
                ("step", s(&text(item, "step_id"))),
            ];
            let lifted = done(command, send(&mut t, "program.lift_value@1", obj(&ask)));
            digest = text(&lifted, "draft_digest");
            binding.push((param, s(&id(n + 10))));
        }
    }
    let checked = go(&mut t, "program.check@1", &[("program_id", s(&program))]);
    assert!(matches!(&checked, CValue::Obj(o) if o["passed"] == CValue::Bool(true)), "{checked:?}");

    let ask = [
        ("binding", CValue::Obj(binding.into_iter().collect())),
        ("program", s(&program)),
        ("program_digest", s(&digest)),
        ("trial", CValue::Bool(true)),
    ];
    let ran = go(&mut t, "program.run@1", &ask);
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    by_hand(&mut t, steps, &mut with(named(own, 10)));
    drop(t);

    let (main, run) = (made_on(&dir, "main"), made_on(&dir, &text(&ran, "branch")));
    let hand = &main[main.len() - steps.len()..];
    let recorded = &main[main.len() - 2 * steps.len()..][..steps.len()];
    assert_eq!(run.len(), steps.len());
    for ((run, hand), recorded) in run.iter().zip(hand).zip(recorded) {
        assert_eq!(run, hand, "{} on the next part", run.0);
        assert!(run != recorded, "{} has the recorded part", run.0);
    }
    Again { base, ask: ask.map(|(k, v)| (k, v)).into() }
}

/// The run of the program on the next part, to be sent again.
struct Again {
    base: std::path::PathBuf,
    ask: Vec<(&'static str, CValue)>,
}

impl Again {
    /// What a run by a `fid` made of the sources `of` warns of; `None` is this program.
    fn told(&self, of: Option<u8>) -> String {
        let program = Composition::workspace().unwrap();
        let program = match of {
            Some(n) => program.with_sources(fid_types::Digest::from_bytes([n; 32])),
            None => program,
        };
        let ran = go(&mut session_of(&self.base, program), "program.run@1", &self.ask);
        assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
        list(&ran, "warnings").iter().map(|w| text(w, "message")).collect()
    }
}

#[test]
fn meshes_are_worked_on_part_by_part() {
    on_the_next_part(
        "scan-programs-mesh",
        &[],
        &[
            ("turned", "mesh.invert_normals", r#"{"mesh":"$part"}"#),
            ("back", "mesh.invert_normals", r#"{"mesh":"$turned"}"#),
            ("half", "mesh.cut_plane", r#"{"mesh":"$part","normal":[1,0,0],"point":[0.031,0,0],"side":"both"}"#),
            ("clipped", "mesh.clip_halfspace", r#"{"mesh":"$part","normal":[0,1,0],"point":[0,0.0205,0]}"#),
            ("boxed", "mesh.clip_box", r#"{"max":[0.03,0.02,0.01],"mesh":"$part","min":[-0.01,-0.01,-0.01]}"#),
            (
                "round",
                "mesh.cut_curve",
                r#"{"direction":[0,0,1],"mesh":"$part","polyline":[0.005,0.005,0.01,0.015,0.005,0.01,0.015,0.015,0.01,0.005,0.015,0.01,0.005,0.005,0.01],"side":"outside"}"#,
            ),
            ("both", "mesh.merge_meshes", r#"{"meshes":["$half","$half.1"],"weld_tolerance":0.0000001}"#),
            ("fine", "mesh.refine", r#"{"max_edge":0.004,"mesh":"$ball"}"#),
            ("thin", "mesh.thin", r#"{"mesh":"$ball","target_triangles":200}"#),
            ("sound", "mesh.repair", r#"{"allow_partial":true,"mesh":"$ball"}"#),
            ("closed", "mesh.close", r#"{"mesh":"$ball","shape":"flat"}"#),
        ],
        &[("part", PART), ("ball", BALL)],
        &[],
    );
}

#[test]
fn parts_of_a_mesh_are_selected_part_by_part() {
    on_the_next_part(
        "scan-programs-select",
        &[],
        &[
            ("flat", "mesh.select_curvature", r#"{"max":"1","mesh":"$part","min":"-1"}"#),
            (
                "seen",
                "mesh.select_visible",
                r#"{"direction":[0,0,-1],"mesh":"$part","projection":"orthographic","selection":"$flat"}"#,
            ),
            ("top", "mesh.select_on_surface", r#"{"distance":0.0001,"mesh":"$part","reference":"$nominal"}"#),
            ("without", "mesh.delete_selection", r#"{"mesh":"$part","selection":"$seen"}"#),
            ("only", "mesh.isolate_selection", r#"{"mesh":"$part","selection":"$seen"}"#),
            ("cut", "mesh.cut_selection", r#"{"mesh":"$part","mode":"keep","selection":"$seen"}"#),
        ],
        &[("part", PART)],
        &[("nominal", NOMINAL)],
    );
}

#[test]
fn a_part_is_compared_and_measured_part_by_part() {
    let again = on_the_next_part(
        "scan-programs-compare",
        &[("bottom", "mesh.select_patch", r#"{"max_dihedral":0.1,"mesh":"$mesh","seed_triangle":3700}"#)],
        &[
            (
                "field",
                "compare.surface_cad",
                r#"{"actual":"$part","alignment":"none","max_angle":0.5,"max_distance":0.0002,"method":"normal","nominal":"$nominal"}"#,
            ),
            ("worst", "compare.extreme_search", r#"{"count":3,"field":"$field","separation":0.005}"#),
            ("labels", "compare.point_add_labels_extremes", r#"{"extremes":"$worst"}"#),
            ("label", "compare.point_add_label", r#"{"at":[0.01,0.015,0.002],"source":"$field"}"#),
            (
                "section",
                "compare.section_create",
                r#"{"actual":"$part","alignment":"none","definition":"single:y=0.01","nominal":"$nominal"}"#,
            ),
            ("whiskers", "compare.section_compare", r#"{"max_distance":0.0002,"section":"$section","spacing":0.001}"#),
            ("wall", "compare.thickness_wall", r#"{"max_thickness":0.01,"method":"ray","source":"$part"}"#),
            ("limits", "compare.thickness_stats", r#"{"field":"$wall","max":0.0035,"min":0.0025}"#),
        ],
        &[("part", PART)],
        &[("nominal", NOMINAL), ("mesh", NOMINAL_MESH)],
    );
    // D-125, 13: with the same fid nothing is told. Another one says once which steps it cannot judge.
    assert_eq!(again.told(None), "");
    let other = again.told(Some(9));
    assert!(other.contains("another version of fid, and nobody can tell whether steps "), "{other}");
    assert_eq!(again.told(Some(9)), "");
    assert_eq!(again.told(None), other);
}

#[test]
fn the_edge_of_a_sheet_is_measured_part_by_part() {
    on_the_next_part(
        "scan-programs-edge",
        &[],
        &[(
            "edge",
            "compare.edge_trim",
            r#"{"actual":"$sheet","alignment":"none","edges":"e2","face":"top","method":"mesh_free_boundary","nominal":"$plate","search":0.003,"spacing":0.01}"#,
        )],
        &[("sheet", SHEET)],
        &[("plate", PLATE)],
    );
}

#[test]
fn scans_are_joined_and_cut_part_by_part() {
    on_the_next_part(
        "scan-programs-clouds",
        &[],
        &[
            ("placed", "cloud.register_pair", r#"{"fixed":"$a","max_corr_distance":0.0003,"moving":"$b"}"#),
            ("group", "cloud.group_clouds", r#"{"clouds":["$placed","$placed.1"],"name":"both"}"#),
            ("merged", "cloud.merge_clouds", r#"{"clouds":["$placed","$placed.1"]}"#),
            ("scans", "cloud.split_cloud", r#"{"by":"scan","cloud":"$merged"}"#),
            (
                "mesh",
                "mesh.polygonize_scans",
                r#"{"max_gap":0.001,"overlap_distance":0.0003,"resolution":0.0005,"rule":"local_noise","scans":["$placed","$placed.1"]}"#,
            ),
            (
                "slice",
                "compare.section_slice_cloud",
                r#"{"cloud":"$placed.1","definition":"single:y=0.01","thickness":0.0006}"#,
            ),
            ("line", "compare.section_fit_slice", r#"{"fit":"fit.ls_line2","slice":"$slice"}"#),
        ],
        &[("a", SCAN_A), ("b", SCAN_B)],
        &[],
    );
}

/// The plate with its middle step `high` too high, as a file.
fn write_plate(base: &Path, name: &str, high: f64) {
    let mesh = part_with(8, [0., high, 0.]);
    let counts = MeshImportCounts {
        vertices: mesh.vertex_count(),
        faces: mesh.triangle_count(),
        degenerate_faces: 0,
        non_manifold_edges: 0,
        unreferenced_vertices: 0,
    };
    let geometry = BuiltMesh { mesh, source_precision: SourcePrecision::F64, counts, custom_attrs: BTreeMap::new() };
    let item = tmf::Item { object: 1, name: Arc::from(""), geometry: Arc::new(geometry), frames: vec![tmf::IDENTITY] };
    std::fs::write(base.join(name), tmf::write(&[item], None).unwrap()).unwrap();
}

fn imported(t: &mut Track, file: &str, known: &mut Vec<String>) -> (String, String) {
    let answer = send(t, "import.mesh_3mf@1", obj(&[("source", s(&format!("root:in/{file}")))]));
    let entry = answer.journal_entry_hash.clone().unwrap();
    done(file, answer);
    let all = go(t, "project.list_elements@1", &[]);
    let new = list(&all, "elements").iter().map(|e| text(e, "id")).find(|id| !known.contains(id)).unwrap();
    known.push(new.clone());
    (entry, new)
}

/// What the run of `branch` says came from its inputs: once before each report, and once with its outcome.
fn from_inputs(dir: &Path, branch: &str) -> Vec<CValue> {
    let store = fid_store::Store::open(dir, OpenMode::Read).unwrap();
    let mut out = Vec::new();
    fid_journal::Journal::visit_verified_store(&store, "record", |e| {
        let events = e.payload().values.get(&fid_journal::Field::Events).filter(|_| e.header().branch == branch);
        if let Some(CValue::Arr(events)) = events {
            for event in events {
                let CValue::Obj(event) = event else { panic!() };
                let CValue::Obj(body) = &event["body"] else { panic!() };
                out.extend(body.get("from_inputs").cloned());
            }
        }
        Ok::<(), fid_bus::error::BusError>(())
    })
    .unwrap()
    .unwrap();
    out
}

/// From the file to the report: a scan is imported, aligned to the nominal and compared. The
/// report of the run has the values of the next part and says nothing against where they come from.
#[test]
fn the_report_of_a_scanned_part_has_its_own_values() {
    let base = temp_dir("scan-programs-report");
    new_project(&base);
    std::fs::create_dir_all(base.join("in")).unwrap();
    for (name, high) in [("nominal", 0.), ("part1", 1e-4), ("part2", 3e-4)] {
        write_plate(&base.join("in"), &format!("{name}.3mf"), high);
    }
    let session = |base: &Path| {
        let row = |id: &str, kind: &str, path: &Path| {
            obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(&path.to_string_lossy()))])
        };
        let both = CValue::Arr(vec![row("work", "export", base), row("in", "import", &base.join("in"))]);
        let mut h = host(confirming_host(), PortKind::Cli, Roots::from_value(&both).unwrap());
        h.confirm_human().unwrap();
        h.open_project(ProjectRef::Handle("root:work/p".to_string()), OpenMode::Write).unwrap();
        tracker(h.into_transport())
    };
    let mut t = session(&base);
    let mut known = Vec::new();
    let (_, nominal) = imported(&mut t, "nominal.3mf", &mut known);
    let (from, scan) = imported(&mut t, "part1.3mf", &mut known);
    let inspect = |t: &mut Track, scan: &str, name: &str| {
        let pair = [
            // Without its scatter a plate slides on the nominal, so only its height is fitted.
            ("dof_locks", CValue::Arr(["tx", "ty", "rx", "ry", "rz"].map(s).to_vec())),
            ("measured", s(scan)),
            ("metric", s("point_to_plane")),
            ("objective_rel_tol", CValue::Num(1e-6)),
            ("reference", s(&nominal)),
        ];
        let alignment = text(&go(t, "align.run_bestfit@1", &pair), "alignment");
        let compare = [
            ("actual", s(scan)),
            ("alignment", s(&alignment)),
            ("max_angle", CValue::Num(0.5)),
            ("max_distance", CValue::Num(1e-3)),
            ("method", s("normal")),
            ("nominal", s(&nominal)),
        ];
        let compared = send(t, "compare.surface_cad@1", obj(&compare)).journal_entry_hash.unwrap();
        let template = [("template", s("tmpl:deviation-summary")), ("title", s("Plate")), ("version", s("1"))];
        let report = text(&go(t, "report.apply_template@1", &template), "report_id");
        let export = [("name", s(name)), ("resolved", s(&report)), ("root", s("root:work"))];
        let to = send(t, "report.export_html@1", obj(&export)).journal_entry_hash.unwrap();
        (alignment, compared, to)
    };
    let (alignment, compared, to) = inspect(&mut t, &scan, "first.html");
    let shared = CValue::Arr(vec![s(&nominal)]);
    let made = go(&mut t, "program.from_journal@1", &[("from", s(&from)), ("shared", shared), ("to", s(&to))]);
    let program = text(&made, "program_id");
    let ask = [("expected_digest", s(&text(&made, "draft_digest"))), ("program", s(&program))];
    let digest = text(&go(&mut t, "program.lift_parameters@1", &ask), "draft_digest");
    let checked = go(&mut t, "program.check@1", &[("program_id", s(&program))]);
    assert!(matches!(&checked, CValue::Obj(o) if o["passed"] == CValue::Bool(true)), "{checked:?}");
    let ask = [
        ("inputs", obj(&[("input_1", s("root:in/part2.3mf"))])),
        ("program", s(&program)),
        ("program_digest", s(&digest)),
        ("serial", s("SN-2")),
        ("trial", CValue::Bool(true)),
    ];
    let ran = go(&mut t, "program.run@1", &ask);
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    // What was compared is the file that the run was given, and the run says so.
    let branch = text(&ran, "branch");
    let compared_on = made_on(&base.join("p"), &branch).remove(0).1;
    let CValue::Obj(o) = &compared_on else { panic!() };
    let own = text(&o["params"], "actual");
    let told = from_inputs(&base.join("p"), &branch);
    assert_eq!(told.len(), 2, "{told:?}");
    for rows in told {
        let CValue::Arr(rows) = rows else { panic!() };
        let row = |r: &CValue| ["element", "parameter", "input", "digest"].map(|k| text(r, k));
        let file = fid_types::Digest::from_bytes(
            fid_canon::digest_bytes(&std::fs::read(base.join("in/part2.3mf")).unwrap()).0,
        );
        let want = [own.as_str(), "source", "input_1", file.as_str()].map(str::to_owned);
        assert!(rows.iter().any(|r| row(r) == want), "{want:?}: {rows:?}");
    }
    let (_, second) = imported(&mut t, "part2.3mf", &mut known);
    inspect(&mut t, &second, "second.html");
    drop(t);

    let largest = |file: &str| {
        // A span keeps a number and its unit together.
        let shown = std::fs::read_to_string(base.join(file)).unwrap();
        let shown = shown.replace("<span class=\"w\">", "").replace("</span>", "");
        let highest = shown.split_once("Highest deviation ").unwrap_or_else(|| panic!("{file}")).1;
        (highest.split_once(" at x ").unwrap().0.to_owned(), shown)
    };
    let (own, shown) = largest(&format!("first-{}.html", text(&ran, "run_id")));
    assert!(own.ends_with(" mm"), "{own}");
    // By hand the project has the comparisons of both parts, in the order of their IDs.
    assert!(largest("second.html").1.contains(&format!("Highest deviation {own} at x ")));
    assert_ne!(own, largest("first.html").0);
    assert!(!shown.contains("Remark on the scan"), "the scan is of this part: {shown}");

    // A program that shares the scan of the recorded part compares that one, and its report says so.
    let shared = CValue::Arr([&nominal, &scan, &alignment].map(|id| s(id)).to_vec());
    let mut t = session(&base);
    let made = go(&mut t, "program.from_journal@1", &[("from", s(&compared)), ("shared", shared), ("to", s(&to))]);
    let ask = [("expected_digest", s(&text(&made, "draft_digest"))), ("program", s(&text(&made, "program_id")))];
    let digest = text(&go(&mut t, "program.lift_parameters@1", &ask), "draft_digest");
    let ask = [("program", ask[1].1.clone()), ("program_digest", s(&digest)), ("trial", CValue::Bool(true))];
    let ran = go(&mut t, "program.run@1", &ask);
    assert_eq!(text(&ran, "outcome"), "succeeded", "{ran:?}");
    let (older, shown) = largest(&format!("first-{}.html", text(&ran, "run_id")));
    assert_eq!(older, largest("first.html").0);
    assert!(shown.contains("Remark on the scan") && shown.contains("Not measured on this part"), "{shown}");
}
