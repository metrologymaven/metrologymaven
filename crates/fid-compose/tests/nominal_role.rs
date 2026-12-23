//! The design is no measurement, whatever a command makes from it (`role`). On the composed bus.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::{ProjectRef, UNWIRED};
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use std::fs;
use std::path::PathBuf;

fn s(t: &str) -> V {
    V::Str(t.into())
}
fn list<'a>(v: &'a V, key: &str) -> &'a [V] {
    let V::Obj(fields) = v else { panic!("{v:?}") };
    let V::Arr(items) = &fields[key] else { panic!("{key}: {v:?}") };
    items
}

/// A project with an import folder `src` and an export folder `work`.
struct Bench {
    base: PathBuf,
    bus: Track,
}
impl Bench {
    fn new(name: &str) -> Bench {
        let base = temp_dir(name);
        new_project(&base);
        fs::create_dir(base.join("in")).unwrap();
        let root =
            |dir: PathBuf, id, kind| obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))]);
        let roots = V::Arr(vec![root(base.clone(), "work", "export"), root(base.join("in"), "src", "import")]);
        let mut h = host(plain_host(), PortKind::Cli, Roots::from_value(&roots).unwrap());
        h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
        Bench { base, bus: tracker(h.into_transport()) }
    }
    fn call(&mut self, command: &str, params: &[(&str, V)]) -> Envelope {
        send(&mut self.bus, command, obj(params))
    }
    fn commit(&mut self, command: &str, params: &[(&str, V)]) -> V {
        let answer = self.call(command, params);
        assert_eq!(answer.outcome, Outcome::Committed, "{command}: {answer:?}");
        answer.result.unwrap()
    }
    fn refusal(&mut self, command: &str, params: &[(&str, V)]) -> String {
        let answer = self.call(command, params);
        assert_eq!(answer.outcome, Outcome::Failed, "{command}: {answer:?}");
        answer.error.unwrap().message
    }
    /// The points in millimetres as a table with a stated role.
    fn points(&mut self, name: &str, role: &str, points: &[[f64; 3]]) -> String {
        let rows: String = points.iter().map(|[x, y, z]| format!("{x},{y},{z}\n")).collect();
        fs::write(self.base.join(format!("in/{name}.csv")), format!("x,y,z\n{rows}")).unwrap();
        let options = obj(&[("role", s(role)), ("map", s("x=x,y=y,z=z"))]);
        let source = s(&format!("root:src/{name}.csv"));
        let made = self.commit("import.cloud_ascii@1", &[("source", source), ("unit", s("mm")), ("options", options)]);
        element(&made)
    }
    /// Writes an element to a file and moves it into the import folder.
    fn export(&mut self, format: &str, element: &str, file: &str) -> V {
        let mut params = vec![("target", s(&format!("root:work/{file}")))];
        match format {
            "mesh_3mf" => params.push(("meshes", V::Arr(vec![s(element)]))),
            _ => params.push(("source", s(element))),
        }
        if format != "cloud_las" && format != "mesh_3mf" {
            params.push(("options", obj(&[("unit", s("mm"))])));
        }
        if format == "mesh_3mf" {
            params.push(("unit", s("mm")));
        }
        let report = self.commit(&format!("export.{format}@1"), &params);
        fs::rename(self.base.join(file), self.base.join("in").join(file)).unwrap();
        report
    }
    /// Whether a comparison refuses `element` as the measured side for its role.
    fn refused_as_actual(&mut self, element: &str) -> bool {
        let params = [
            ("actual", s(element)),
            ("reference", s(element)),
            ("method", s("shortest")),
            ("max_distance", V::Num(0.001)),
        ];
        let answer = self.call("compare.surface_actual@1", &params);
        answer.error.is_some_and(|e| e.message.contains("nominal_as_actual"))
    }
}
impl Drop for Bench {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}
/// The first element that an import or a scan command made.
fn element(result: &V) -> String {
    elements(result).remove(0)
}
fn elements(result: &V) -> Vec<String> {
    let V::Obj(fields) = result else { panic!("{result:?}") };
    match (fields.get("outputs"), fields.get("elements")) {
        (Some(V::Arr(made)), _) => made.iter().map(|o| text_at(o, &["element"]).unwrap()).collect(),
        (_, Some(V::Arr(made))) => {
            made.iter().map(|id| if let V::Str(id) = id { id.clone() } else { panic!() }).collect()
        }
        _ => vec![text_at(result, &["element"]).unwrap()],
    }
}

/// A plate of 24 × 24 points, 1 mm apart, with a window in it: a hole to fill.
fn part() -> Vec<[f64; 3]> {
    let plate = (0..576).map(|i| [f64::from(i % 24), f64::from(i / 24), 0.0]);
    let plate = plate.filter(|p| !((9.0..14.0).contains(&p[0]) && (9.0..14.0).contains(&p[1])));
    plate.collect()
}
/// A box of 10 mm without a lid, moved by `by`, as an STL file.
fn open_box(by: f64) -> String {
    let corner = |k: usize| [k & 1, k >> 1 & 1, k >> 2].map(|bit| 10.0 * bit as f64 + by);
    let walls = [[0, 2, 3, 1], [0, 1, 5, 4], [1, 3, 7, 5], [3, 2, 6, 7], [2, 0, 4, 6]];
    let mut out = String::from("solid box\n");
    for t in walls.iter().flat_map(|[a, b, c, d]| [[a, b, c], [a, c, d]]) {
        let at = t.map(|k| corner(*k)).map(|[x, y, z]| format!("vertex {x} {y} {z}\n")).concat();
        out += &format!("facet normal 0 0 0\nouter loop\n{at}endloop\nendfacet\n");
    }
    out + "endsolid box\n"
}
/// Three faces of a corner.
fn corner() -> Vec<[f64; 3]> {
    let mut points = Vec::new();
    for axis in 0..3 {
        for i in 1..13 {
            for j in 1..13 {
                let mut p = [0.0; 3];
                (p[(axis + 1) % 3], p[(axis + 2) % 3]) = (f64::from(i), f64::from(j));
                points.push(p);
            }
        }
    }
    points
}

/// Where the plate is cut, in metres.
const HALF: [f64; 3] = [0.0052, 0.0, 0.0];
fn point(p: [f64; 3]) -> V {
    V::Arr(p.map(V::Num).to_vec())
}
/// Things made from one part, by their `$` names.
struct Source {
    names: Vec<(&'static str, String)>,
    corners: [String; 3],
}

/// The scan commands that make a cloud or a mesh, each with what it is given: `$cloud`, `$normals`
/// (a cloud with normals), `$mesh`, `$half` (a part of that mesh), `$patch` (the triangles of the mesh in that part), `$corners` (three clouds with
/// normals), of which `$one` and `$two` are the first, `$placed` (the three, registered) and `$open` (a box without a lid).
const MAKERS: &[(&str, &str)] = &[
    ("cloud.estimate_normals@1", r#"{"cloud":"$cloud","k":12}"#),
    ("cloud.merge_clouds@1", r#"{"clouds":["$cloud","$normals"]}"#),
    ("cloud.orient_normals@1", r#"{"cloud":"$normals","mode":"propagate","axis":"z"}"#),
    ("cloud.register_global@1", r#"{"scans":["$corners"]}"#),
    ("cloud.register_pair@1", r#"{"moving":"$two","fixed":"$one","accept_not_converged":true}"#),
    ("cloud.remove_outliers@1", r#"{"cloud":"$cloud","method":"statistical","k":8,"multiplier":3}"#),
    ("cloud.split_cloud@1", r#"{"cloud":"$cloud","by":"grid","cell":0.01}"#),
    ("cloud.subsample_count@1", r#"{"cloud":"$cloud","target":100}"#),
    ("cloud.subsample_curvature@1", r#"{"cloud":"$cloud","min_spacing":0.001,"max_spacing":0.003}"#),
    ("cloud.subsample_grid@1", r#"{"cloud":"$cloud","spacing":0.002}"#),
    ("cloud.subsample_random@1", r#"{"cloud":"$cloud","seed":1,"target":100}"#),
    ("geo.convert_chunks@1", r#"{"element":"$cloud","to":"chunked","max_chunk_points":100}"#),
    ("mesh.clip_box@1", r#"{"mesh":"$mesh","min":[-1,-1,-1],"max":[$x,1,1]}"#),
    ("mesh.clip_halfspace@1", r#"{"mesh":"$mesh","point":[$x,0,0],"normal":[1,0,0]}"#),
    ("mesh.close@1", r#"{"mesh":"$open"}"#),
    ("mesh.cut_curve@1", r#"{"mesh":"$mesh","polyline":[$loop],"direction":[0,0,-1],"side":"both"}"#),
    ("mesh.cut_plane@1", r#"{"mesh":"$mesh","point":[$x,0,0],"normal":[1,0,0],"side":"both"}"#),
    ("mesh.cut_selection@1", r#"{"mesh":"$mesh","selection":"$patch","mode":"keep"}"#),
    ("mesh.delete_selection@1", r#"{"mesh":"$mesh","selection":"$patch"}"#),
    ("mesh.fill_hole@1", r#"{"mesh":"$mesh","loop_id":0}"#),
    ("mesh.fill_holes@1", r#"{"mesh":"$mesh","max_perimeter":0.03}"#),
    ("mesh.invert_normals@1", r#"{"mesh":"$mesh"}"#),
    ("mesh.isolate_selection@1", r#"{"mesh":"$mesh","selection":"$patch"}"#),
    ("mesh.merge_meshes@1", r#"{"meshes":["$mesh","$half"]}"#),
    ("mesh.polygonize_cloud@1", r#"{"cloud":"$normals","resolution":0.0005,"max_gap":0.0015}"#),
    (
        "mesh.polygonize_scans@1",
        r#"{"scans":["$placed"],"rule":"local_noise","overlap_distance":0.001,"resolution":0.0005,"max_gap":0.0015}"#,
    ),
    ("mesh.refine@1", r#"{"mesh":"$mesh","max_edge":0.0003}"#),
    ("mesh.remove_noise@1", r#"{"mesh":"$mesh","min_triangles":2}"#),
    ("mesh.remove_spikes@1", r#"{"mesh":"$mesh","threshold":3}"#),
    ("mesh.repair@1", r#"{"mesh":"$mesh"}"#),
    ("mesh.smooth@1", r#"{"mesh":"$mesh","max_displacement":0.0001}"#),
    ("mesh.thin@1", r#"{"mesh":"$mesh","target_triangles":200}"#),
];
/// The imports that make a cloud, a mesh or a body. A cloud table has to state the role, a body is the
/// design, and the others can state it. Without that the project knows only the files that it wrote itself.
const IMPORTS: &[&str] = &[
    "import.cad_step@1",
    "import.cloud_ascii@1",
    "import.cloud_e57@1",
    "import.cloud_las@1",
    "import.file@1",
    "import.mesh_3mf@1",
    "import.mesh_obj@1",
    "import.mesh_ply@1",
    "import.mesh_stl@1",
];
/// Commands of these domains that make neither a cloud nor a mesh but a group or a selection, or only one that a person types in,
/// for which nobody states a role.
const OTHERS: &[&str] = &[
    "cloud.group_clouds@1",
    "geo.assign_group@1",
    "geo.assign_layer@1",
    "geo.create_group@1",
    "geo.create_layer@1",
    "geo.create_point_set@1",
    "geo.delete_group@1",
    "geo.delete_layer@1",
    "geo.extract_nominal@1",
    "geo.hide_layer@1",
    "geo.rename_group@1",
    "geo.rename_layer@1",
    "geo.show_layer@1",
    "import.qif_json@1",
    "import.results_aqdef@1",
    "import.results_csv@1",
    "mesh.select_curvature@1",
    "mesh.select_on_surface@1",
    "mesh.select_patch@1",
    "mesh.select_visible@1",
];

/// The exports of clouds and meshes with the file that the test below writes and reads again.
const EXPORTS: &[(&str, &str)] = &[
    ("export.cloud_ascii@1", "table.csv"),
    ("export.cloud_las@1", "copy.las"),
    ("export.mesh_3mf@1", "copy.3mf"),
    ("export.mesh_obj@1", "copy.obj"),
    ("export.mesh_ply@1", "copy.ply"),
    ("export.mesh_stl@1", "copy.stl"),
];

/// A new command that makes a cloud or a mesh has to be in [`MAKERS`] or [`IMPORTS`], where the test below
/// runs it. A new export of one has to be in [`EXPORTS`].
#[test]
fn every_command_that_makes_geometry_is_known_here() {
    let mut bench = Bench::new("role-commands");
    let answer = bench.call("registry.list_commands@1", &[]).result.unwrap();
    let (mut writes, mut exports) = (Vec::new(), Vec::new());
    for command in list(&answer, "commands") {
        let id = format!("{}@1", text_at(command, &["id"]).unwrap());
        let writing = !text_at(command, &["side_effect"]).unwrap().starts_with('R');
        if !writing || UNWIRED.iter().any(|(unwired, _)| *unwired == id) {
            continue;
        }
        if id.starts_with("export.cloud_") || id.starts_with("export.mesh_") {
            exports.push(id);
        } else if ["cloud", "geo", "import", "mesh", "scan"].contains(&id.split('.').next().unwrap()) {
            writes.push(id);
        }
    }
    writes.sort();
    let mut known: Vec<&str> = MAKERS.iter().map(|(id, _)| id).chain(IMPORTS).chain(OTHERS).copied().collect();
    known.sort_unstable();
    assert_eq!(writes, known);
    assert_eq!(exports, EXPORTS.iter().map(|(id, _)| *id).collect::<Vec<_>>());
}

#[test]
fn what_is_made_from_the_design_is_the_design() {
    let mut bench = Bench::new("role-derived");
    let mut sources = Vec::new();
    // The project does not take the same points twice, so each import is of others.
    let beside = |points: Vec<[f64; 3]>, by: f64| -> Vec<_> { points.iter().map(|p| p.map(|x| x + by)).collect() };
    for (role, by) in [("nominal", 0.0), ("actual", 0.05)] {
        let cloud = bench.points(&format!("part-{role}"), role, &beside(part(), by));
        let normals = bench.commit("cloud.estimate_normals@1", &[("cloud", s(&cloud)), ("k", V::Num(12.0))]);
        let up = [("cloud", s(&element(&normals))), ("mode", s("propagate")), ("axis", s("z"))];
        let normals = element(&bench.commit("cloud.orient_normals@1", &up));
        let mesh = [("cloud", s(&normals)), ("resolution", V::Num(0.0005)), ("max_gap", V::Num(0.0015))];
        let mesh = element(&bench.commit("mesh.polygonize_cloud@1", &mesh));
        // Three scans of one corner, each a little beside the one before.
        let corners = [0.0, 0.01, 0.02].map(|more| {
            let scan = bench.points(&format!("corner-{role}-{more}"), role, &beside(corner(), by + more));
            element(&bench.commit("cloud.estimate_normals@1", &[("cloud", s(&scan)), ("k", V::Num(8.0))]))
        });
        let half = [("mesh", s(&mesh)), ("point", point(HALF)), ("normal", point([1.0, 0.0, 0.0]))];
        let half = element(&bench.commit("mesh.clip_halfspace@1", &half));
        let patch = [("mesh", s(&mesh)), ("reference", s(&half)), ("distance", V::Num(1e-6))];
        let patch = element(&bench.commit("mesh.select_on_surface@1", &patch));
        let scans = V::Arr(corners.iter().map(|c| s(c)).collect());
        let placed = elements(&bench.commit("cloud.register_global@1", &[("scans", scans)]));
        fs::write(bench.base.join(format!("in/box-{role}.stl")), open_box(by)).unwrap();
        let source = s(&format!("root:src/box-{role}.stl"));
        let options = obj(&[("role", s(role))]);
        let open = [("source", source), ("unit", s("mm")), ("options", options)];
        let open = element(&bench.commit("import.mesh_stl@1", &open));
        let around = [[0.002, 0.002], [0.007, 0.002], [0.007, 0.007], [0.002, 0.007], [0.002, 0.002]];
        let around: Vec<String> = around.iter().map(|[x, y]| format!("{x},{y},0")).collect();
        sources.push(Source {
            names: vec![
                ("$cloud", cloud),
                ("$normals", normals),
                ("$mesh", mesh),
                ("$half", half),
                ("$patch", patch),
                ("$one", corners[0].clone()),
                ("$two", corners[1].clone()),
                ("$corners", corners.join("\",\"")),
                ("$placed", placed.join("\",\"")),
                ("$open", open),
                ("$x", HALF[0].to_string()),
                ("$loop", around.join(",")),
            ],
            corners,
        });
    }
    for (command, template) in MAKERS {
        for (of, source) in sources.iter().enumerate() {
            let text = source.names.iter().fold(template.to_string(), |t, (k, v)| t.replace(k, v));
            let answer = send(&mut bench.bus, command, fid_canon::parse(text.as_bytes()).unwrap());
            assert_eq!(answer.outcome, Outcome::Committed, "{command}: {answer:?}");
            let made = elements(&answer.result.unwrap());
            assert!(!made.is_empty(), "{command}");
            for element in made {
                assert_eq!(bench.refused_as_actual(&element), of == 0, "{command}");
            }
        }
    }
    // One of the scans is the design, so none of the registered ones counts as measured.
    let [design, actual] = &sources[..] else { panic!() };
    let scans = vec![s(&actual.corners[0]), s(&design.corners[1]), s(&actual.corners[2])];
    let of = |source: &Source, name: &str| s(&source.names.iter().find(|n| n.0 == name).unwrap().1);
    let mixed = [
        ("cloud.register_global@1", vec![("scans", V::Arr(scans))], 3),
        ("cloud.register_pair@1", vec![("moving", of(actual, "$two")), ("fixed", of(design, "$one"))], 2),
        ("cloud.register_pair@1", vec![("moving", of(design, "$two")), ("fixed", of(actual, "$one"))], 2),
        ("cloud.merge_clouds@1", vec![("clouds", V::Arr(vec![of(actual, "$cloud"), of(design, "$cloud")]))], 1),
        ("mesh.merge_meshes@1", vec![("meshes", V::Arr(vec![of(actual, "$mesh"), of(design, "$half")]))], 1),
    ];
    for (command, params, made) in mixed {
        let found = elements(&bench.commit(command, &params));
        assert_eq!(found.len(), made, "{command}");
        for element in found {
            assert!(bench.refused_as_actual(&element), "{command}");
        }
    }
}

/// The refusal stays when the points have been used before.
#[test]
fn a_command_on_the_design_does_not_make_it_a_measurement() {
    let mut bench = Bench::new("role-again");
    let design = bench.points("part", "nominal", &part());
    assert!(bench.refused_as_actual(&design));
    bench.commit("cloud.subsample_grid@1", &[("cloud", s(&design)), ("spacing", V::Num(0.002))]);
    assert!(bench.refused_as_actual(&design));
}

#[test]
fn a_file_that_the_project_wrote_from_the_design_comes_back_as_the_design() {
    let mut bench = Bench::new("role-files");
    let design = bench.points("part", "nominal", &part());
    let normals = bench.commit("cloud.estimate_normals@1", &[("cloud", s(&design)), ("k", V::Num(12.0))]);
    let params = [("cloud", s(&element(&normals))), ("resolution", V::Num(0.0005)), ("max_gap", V::Num(0.0015))];
    let mesh = element(&bench.commit("mesh.polygonize_cloud@1", &params));
    let table = ("export.cloud_ascii@1", "table.csv");
    let files = EXPORTS.iter().filter(|e| **e != table).chain(&[("export.mesh_ply@1", "points.ply")]);
    for (command, file) in files {
        let format = command.strip_prefix("export.").unwrap().strip_suffix("@1").unwrap();
        let points = format.starts_with("cloud_") || *file == "points.ply";
        let source = if points { &design } else { &mesh };
        let report = bench.export(format, source, file);
        let warned = list(&report, "warnings").iter().any(|w| {
            text_at(w, &["code"]).as_deref() == Some("role_not_in_file")
                && text_at(w, &["detail", "text"]).is_some_and(|t| t.contains("the file does not say so"))
        });
        assert!(warned, "{file}: {report:?}");
        let mut params = vec![("source", s(&format!("root:src/{file}")))];
        if !["cloud_las", "mesh_3mf"].contains(&format) {
            params.push(("unit", s("mm")));
        }
        let back = bench.commit(&format!("import.{format}@1"), &params);
        assert_eq!(text_at(&list(&back, "created")[0], &["role"]).as_deref(), Some("nominal"), "{file}");
        assert!(bench.refused_as_actual(&element(&back)), "{file}");
        // And what is made from it.
        if format == "cloud_las" {
            let params = [("cloud", s(&element(&back))), ("spacing", V::Num(0.002))];
            let sample = element(&bench.commit("cloud.subsample_grid@1", &params));
            assert!(bench.refused_as_actual(&sample));
        }
    }
    // A table has to state the role. For this file it can only be one.
    let params = [("cloud", s(&design)), ("spacing", V::Num(0.003))];
    let sample = element(&bench.commit("cloud.subsample_grid@1", &params));
    bench.export("cloud_ascii", &sample, "table.csv");
    let import = |role: &str| {
        let options = obj(&[("role", s(role)), ("map", s("x=x,y=y,z=z"))]);
        [("source", s("root:src/table.csv")), ("unit", s("mm")), ("options", options)]
    };
    let said = bench.refusal("import.cloud_ascii@1", &import("actual"));
    assert!(said.contains("nominal_as_actual") && said.contains("wrote this file itself"), "{said}");
    bench.commit("import.cloud_ascii@1", &import("nominal"));
    // Measured points go out without a warning, and come back without a role.
    let other: Vec<[f64; 3]> = part().iter().map(|[x, y, z]| [*x, *y, z + 0.01]).collect();
    let measured = bench.points("other", "actual", &other);
    let report = bench.export("cloud_las", &measured, "measured.las");
    assert!(list(&report, "warnings").is_empty(), "{report:?}");
    let back = bench.commit("import.cloud_las@1", &[("source", s("root:src/measured.las"))]);
    assert_eq!(text_at(&list(&back, "created")[0], &["role"]).as_deref(), Some("not_stated"));
    assert!(!bench.refused_as_actual(&element(&back)));
    // A file that was changed since is not recognised: its content is all that there is to go by.
    let path = bench.base.join("in/copy.obj");
    let changed = format!("# seen by somebody\n{}", fs::read_to_string(&path).unwrap());
    fs::write(path, changed).unwrap();
    let back = bench.commit("import.mesh_obj@1", &[("source", s("root:src/copy.obj")), ("unit", s("mm"))]);
    assert_eq!(text_at(&list(&back, "created")[0], &["role"]).as_deref(), Some("not_stated"));
}

/// Some programs name an uncompressed LAS file `.laz`. A compressed one gets the advice what to do.
#[test]
fn a_laz_file_is_read_or_gets_advice() {
    let mut bench = Bench::new("role-laz");
    let cloud = bench.points("scan", "actual", &part());
    bench.export("cloud_las", &cloud, "copy.las");
    fs::copy(bench.base.join("in/copy.las"), bench.base.join("in/plain.laz")).unwrap();
    bench.commit("import.cloud_las@1", &[("source", s("root:src/plain.laz"))]);
    let said = bench.refusal("import.file@1", &[("source", s("root:src/plain.laz"))]);
    assert!(said.contains("already imported"), "{said}");
    let mut bytes = fs::read(bench.base.join("in/copy.las")).unwrap();
    bytes[104] |= 0x80;
    fs::write(bench.base.join("in/small.laz"), bytes).unwrap();
    for command in ["import.cloud_las@1", "import.file@1"] {
        let said = bench.refusal(command, &[("source", s("root:src/small.laz"))]);
        assert!(
            said.contains("container_unsupported") && said.contains("convert it to LAS first"),
            "{command}: {said}"
        );
    }
    // It is not listed as a format that works.
    let V::Arr(formats) = bench.call("import.list_formats@1", &[]).result.unwrap() else { panic!() };
    assert!(!formats.iter().any(|f| list(f, "extensions").contains(&s("laz"))), "{formats:?}");
    let files = bench.call("import.list_files@1", &[]).result.unwrap();
    let small = list(&files, "files").iter().find(|f| text_at(f, &["name"]).as_deref() == Some("small.laz")).unwrap();
    assert_eq!(text_at(small, &["kind"]).as_deref(), Some("not_readable"));
    assert!(text_at(small, &["reason"]).unwrap().contains("convert it to LAS first"), "{small:?}");
}

/// Every import of points or meshes takes the role, and a comparison refuses the two the wrong way round.
#[test]
fn a_scan_and_a_design_are_not_swapped_without_a_word() {
    let mut bench = Bench::new("role-stated");
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io");
    let corners = [[0, 0, 0], [40, 0, 0], [0, 30, 0], [40, 30, 0]];
    let vertices: String = corners.iter().map(|[x, y, z]| format!("v {x} {y} {z}\n")).collect();
    fs::write(bench.base.join("in/design.obj"), format!("{vertices}f 1 2 3\nf 2 4 3\n")).unwrap();
    fs::write(bench.base.join("in/scan.obj"), format!("{vertices}f 1 2 4\nf 1 4 3\n")).unwrap();
    fs::write(bench.base.join("in/open.obj"), format!("{vertices}f 1 2 3\n")).unwrap();
    let mm = ("unit", s("mm"));
    let source = |file: &str| ("source", s(&format!("root:src/{file}")));
    let role = |role: &str| ("role", s(role));
    let of = |made: &V| text_at(&list(made, "created")[0], &["role"]).unwrap();
    let design = bench.commit("import.mesh_obj@1", &[source("design.obj"), mm.clone(), role("nominal")]);
    let scan =
        bench.commit("import.file@1", &[source("scan.obj"), ("format", s("mesh-obj")), mm.clone(), role("actual")]);
    let open = bench.commit("import.mesh_obj@1", &[source("open.obj"), mm.clone()]);
    assert_eq!([of(&design), of(&scan), of(&open)], ["nominal", "actual", "not_stated"]);
    let [design, scan, open] = [design, scan, open].map(|made| element(&made));
    let compare = |actual: &str, nominal: &str| {
        let far = ("max_distance", V::Num(0.001));
        let [actual, nominal] = [("actual", s(actual)), ("nominal", s(nominal))];
        let angle = ("max_angle", V::Num(1.0));
        [actual, nominal, ("alignment", s("none")), ("method", s("shortest")), far, angle]
    };
    let warned = |made: &V| {
        let V::Obj(report) = made else { panic!("{made:?}") };
        let V::Obj(report) = &report["report"] else { panic!("{report:?}") };
        report.get("warnings").map(|w| format!("{w:?}")).unwrap_or_default()
    };
    assert_eq!(warned(&bench.commit("compare.surface_cad@1", &compare(&scan, &design))), "");
    assert!(bench.refusal("compare.surface_cad@1", &compare(&design, &scan)).contains("nominal_as_actual"));
    let said = bench.refusal("compare.surface_cad@1", &compare(&open, &scan));
    assert!(said.contains("actual_as_nominal") && said.contains("compare.surface_actual"), "{said}");
    let said = warned(&bench.commit("compare.surface_cad@1", &compare(&scan, &open)));
    assert!(said.contains("role_not_stated") && said.contains("`nominal` is the design"), "{said}");
    let said = warned(&bench.commit("compare.surface_cad@1", &compare(&open, &design)));
    assert!(said.contains("`actual` is the measurement"), "{said}");
    fs::write(bench.base.join("in/other.obj"), format!("{vertices}f 2 4 3\n")).unwrap();
    let other = element(&bench.commit("import.mesh_obj@1", &[source("other.obj"), mm.clone()]));
    let said = warned(&bench.commit("compare.surface_cad@1", &compare(&open, &other)));
    assert!(said.contains("which of the two is the measurement"), "{said}");
    // What is made from the scan is a measurement as well.
    let made = bench.commit("mesh.remove_noise@1", &[("mesh", s(&scan)), ("min_triangles", V::Num(2.0))]);
    let said = bench.refusal("compare.surface_cad@1", &compare(&scan, &element(&made)));
    assert!(said.contains("actual_as_nominal"), "{said}");
    // The other formats, and the ways to say it wrong.
    for (command, from, to, unit) in [
        ("import.mesh_stl@1", "mesh/stl/cube_bin.stl", "a.stl", true),
        ("import.mesh_3mf@1", "mesh/tmf/cube_mm.3mf", "a.3mf", false),
        ("import.cloud_las@1", "cloud/las/cmd/small_mm.las", "a.las", false),
        ("import.cloud_e57@1", "cloud/e57/read/two_scans.e57", "a.e57", false),
    ] {
        fs::copy(fixtures.join(from), bench.base.join("in").join(to)).unwrap();
        let mut params = vec![source(to), role("actual")];
        params.extend(unit.then(|| mm.clone()));
        let made = bench.commit(command, &params);
        assert!(list(&made, "created").iter().all(|e| text_at(e, &["role"]).as_deref() == Some("actual")), "{made:?}");
    }
    fs::copy(fixtures.join("cad/step/brep/cube_ap242.stp"), bench.base.join("in/cube.stp")).unwrap();
    let said = bench.refusal("import.file@1", &[source("cube.stp"), role("actual")]);
    assert!(said.contains("a CAD body is the design"), "{said}");
    bench.refusal("import.cad_step@1", &[source("cube.stp"), role("actual")]);
    bench.refusal("import.mesh_obj@1", &[source("other.obj"), mm, role("both")]);
    fs::write(bench.base.join("in/measured.csv"), "x,y,z\n0,0,0\n1,0,0\n").unwrap();
    let map = obj(&[("role", s("nominal")), ("map", s("x=x,y=y,z=z"))]);
    let twice = [source("measured.csv"), ("unit", s("mm")), role("actual"), ("options", map)];
    assert!(bench.refusal("import.cloud_ascii@1", &twice).contains("role"));
}
