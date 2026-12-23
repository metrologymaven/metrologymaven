//! A scan command computes only the earlier results that it depends on. What it answers must not depend on what
//! else is loaded: after every step the whole project is read, with every recorded command computed again.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::{Composition, InProcessHost, ProjectRef};
use fid_geo_cmd::scan_def::text;
use fid_geo_types::{FrameRef, Mesh, PointCloud};
use fid_io_mesh::builder::{BuiltMesh, MeshImportCounts, SourcePrecision};
use fid_io_mesh::tmf;
use fid_project::Uuid;
use fid_scan_cmd::{Cloud, Element};
use fid_store::OpenMode;
use fid_surface::Outcome;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Keeps the results that a full read could not compute again.
#[derive(Default)]
struct Unread(Mutex<Vec<String>>);
impl fid_compose::scan::ChunkObserver for Unread {
    fn submitted(&self, _: &fid_jobs::Jobs<V>, _: fid_jobs::JobId) {}
    fn unread(&self, id: Uuid, why: &str) {
        self.0.lock().unwrap().push(format!("{id}: {why}"));
    }
}

fn start(name: &str) -> PathBuf {
    let base = temp_dir(name);
    new_project(&base);
    std::fs::create_dir(base.join("in")).unwrap();
    base
}
fn session(base: &Path, composition: Composition) -> Track {
    let root = |id: &str, kind: &str, dir: &Path| {
        obj(&[("id", text(id)), ("kind", text(kind)), ("path", text(dir.to_str().unwrap()))])
    };
    let roots = V::Arr(vec![root("work", "export", base), root("src", "import", &base.join("in"))]);
    let roots = Roots::from_value(&roots).unwrap();
    let mut h = InProcessHost::with_host(plain_host(), PortKind::Cli, roots, composition).unwrap();
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}
/// The elements that a command made.
fn made(base: &Path, watch: &Arc<Unread>, command: &str, params: &[(&str, V)]) -> Result<Vec<String>, String> {
    let watch = Arc::clone(watch);
    let composition = Composition::workspace().unwrap().with_scan_loader(move |_, inputs| {
        inputs.chunk_observer = Some(watch.clone());
        Ok(())
    });
    let answer = send(&mut session(base, composition), command, obj(params));
    if !matches!(answer.outcome, Outcome::Committed | Outcome::Computed) {
        return Err(format!("{answer:?}"));
    }
    let Some(V::Obj(result)) = answer.result else { return Ok(Vec::new()) };
    let Some(V::Arr(rows)) = result.get("outputs") else { return Ok(Vec::new()) };
    Ok(rows.iter().filter_map(|r| text_at(r, &["element"])).collect())
}

/// A wavy sheet of `n` x `n` cells of 1 mm.
fn sheet(n: u64, wave: f64) -> Vec<u8> {
    let points: Vec<[f64; 3]> = (0..(n + 1) * (n + 1))
        .map(|k| {
            let (x, y) = ((k % (n + 1)) as f64, (k / (n + 1)) as f64);
            [x * 1e-3, y * 1e-3, wave * ((1.3 * x).sin() + (0.7 * y).cos())]
        })
        .collect();
    let faces: Vec<[u64; 3]> = (0..n * n)
        .flat_map(|k| {
            let a = k / n * (n + 1) + k % n;
            [[a, a + 1, a + n + 2], [a, a + n + 2, a + n + 1]]
        })
        .collect();
    let mesh = Mesh::from_points(FrameRef::from_bytes([1; 16]), &points, &faces).unwrap();
    let counts = MeshImportCounts {
        vertices: mesh.vertex_count(),
        faces: mesh.triangle_count(),
        degenerate_faces: 0,
        non_manifold_edges: 0,
        unreferenced_vertices: 0,
    };
    let geometry = BuiltMesh { mesh, source_precision: SourcePrecision::F64, counts, custom_attrs: BTreeMap::new() };
    tmf::write(
        &[tmf::Item { object: 1, name: "".into(), geometry: Arc::new(geometry), frames: vec![tmf::IDENTITY] }],
        None,
    )
    .unwrap()
}

/// An alignment to a result of a scan command looks for it among all of them. It is refused or not, but it reads them.
fn read_all(result: &str, run: impl Fn(&str, &[(&str, V)]) -> Result<(), String>) {
    let params = [("measured", text(result)), ("reference", text(result))];
    if let Err(why) = run("align.run_prealign@1", &params) {
        assert!(!why.contains("bad_reference") && !why.contains("pipeline"), "{why}");
    }
}

/// What a random project holds so far.
struct Random {
    base: PathBuf,
    watch: Arc<Unread>,
    meshes: Vec<String>,
    /// Those of them that were read from a file; only these can be written.
    read: Vec<String>,
    fields: Vec<String>,
    files: Vec<String>,
    /// Every result of a scan command.
    made: Vec<String>,
    dice: u64,
}
impl Random {
    fn throw(&mut self, n: usize) -> usize {
        self.dice = self.dice.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
        (self.dice >> 33) as usize % n
    }
    fn one(&mut self, of: &[String]) -> V {
        let k = self.throw(of.len());
        text(&of[k])
    }
    fn import(&mut self, file: &str) {
        let source = ("source", text(&format!("root:src/{file}")));
        if let Err(why) = made(&self.base, &self.watch, "import.mesh_3mf@1", &[source]) {
            // The same file twice.
            assert!(why.contains("id_collision"), "{why}");
            return;
        }
        let list =
            send(&mut session(&self.base, Composition::workspace().unwrap()), "project.list_elements@1", obj(&[]));
        let Some(V::Obj(result)) = list.result else { panic!("{:?}", list.error) };
        let V::Arr(rows) = &result["elements"] else { panic!() };
        for id in rows.iter().filter(|r| text_at(r, &["type"]).as_deref() == Some("geo.mesh")) {
            let id = text_at(id, &["id"]).unwrap();
            if !self.meshes.contains(&id) {
                self.read.push(id.clone());
                self.meshes.push(id);
            }
        }
    }
    /// One command. A refusal is fine: it changes nothing.
    fn step(&mut self) -> String {
        let (meshes, fields, files) = (self.meshes.clone(), self.fields.clone(), self.files.clone());
        let read = self.read.clone();
        let [a, b] = [(); 2].map(|()| if self.throw(3) > 0 { self.one(&read) } else { self.one(&meshes) });
        let (command, params): (&str, Vec<(&str, V)>) = match self.throw(10) {
            0 => {
                let most = 1e-5 * (1 + self.throw(5)) as f64;
                ("mesh.smooth@1", vec![("mesh", a), ("max_displacement", V::Num(most)), ("iterations", V::Num(2.))])
            }
            1 => ("mesh.invert_normals@1", vec![("mesh", a)]),
            2 | 3 => {
                let far = V::Num(1e-3 * (1 + self.throw(3)) as f64);
                let how = [("method", text("normal")), ("max_angle", V::Num(1.)), ("alignment", text("none"))];
                let on = [("actual", a), ("nominal", b), ("max_distance", far)];
                ("compare.surface_cad@1", on.into_iter().chain(how).collect())
            }
            4 if !fields.is_empty() => {
                let on = [("field", self.one(&fields)), ("count", V::Num(2.)), ("separation", V::Num(2e-3))];
                ("compare.extreme_search@1", on.into())
            }
            5 => {
                let name = format!("out{}.3mf", files.len());
                let target = text(&format!("root:work/in/{name}"));
                let on = [("meshes", V::Arr(vec![self.one(&read)])), ("unit", text("mm")), ("target", target)];
                self.files.push(name);
                ("export.mesh_3mf@1", on.into())
            }
            6 => {
                // What an undo takes away stays among the names: a command on it is refused.
                let command = if self.throw(3) > 0 { "journal.undo@1" } else { "journal.redo@1" };
                let done = made(&self.base, &self.watch, command, &[]).is_ok();
                return format!("{command} {done}");
            }
            _ if !files.is_empty() => {
                let k = self.throw(files.len());
                if self.base.join("in").join(&files[k]).exists() {
                    self.import(&files[k]);
                }
                return format!("import {}", files[k]);
            }
            _ => return String::new(),
        };
        let said = format!("{command} {params:?}");
        let answer = made(&self.base, &self.watch, command, &params);
        self.made.extend(answer.iter().flatten().cloned());
        match answer {
            Ok(new) if command.starts_with("mesh.") => self.meshes.extend(new),
            Ok(new) if command.starts_with("compare.surface") => self.fields.extend(new),
            _ => {}
        }
        said
    }
    /// Reads every recorded command again.
    fn whole(&mut self, history: &[String]) {
        let Some(one) = self.made.last() else { return };
        read_all(one, |command, params| made(&self.base, &self.watch, command, params).map(drop));
        let unread = std::mem::take(&mut *self.watch.0.lock().unwrap());
        assert!(unread.is_empty(), "{unread:?}\nafter {history:#?}");
    }
}

/// SCAN.CMP.CPT: an answer that was given with only the needed results loaded is the one that the whole project gives.
#[test]
fn what_a_command_answers_does_not_depend_on_what_is_loaded() {
    for seed in 0..std::env::var("HISTORIES").ok().and_then(|n| n.parse().ok()).unwrap_or(2) {
        let base = start(&format!("scan-history-{seed}"));
        std::fs::write(base.join("in/a.3mf"), sheet(6, 2e-5)).unwrap();
        std::fs::write(base.join("in/b.3mf"), sheet(6, 1e-5)).unwrap();
        let (watch, dice) = (Arc::new(Unread::default()), 7919 * (seed + 1));
        let mut r =
            Random { base, watch, meshes: vec![], read: vec![], fields: vec![], files: vec![], made: vec![], dice };
        r.import("a.3mf");
        r.import("b.3mf");
        assert_eq!(r.meshes.len(), 2);
        let mut history = Vec::new();
        for _ in 0..18 {
            history.push(r.step());
            r.whole(&history);
        }
        std::fs::remove_dir_all(&r.base).unwrap();
    }
}

/// The history that made a project unreadable: a mesh is changed, exported and read again, and what was read is
/// compared.
#[test]
fn a_mesh_that_was_written_and_read_again_keeps_its_history() {
    let base = start("scan-written");
    std::fs::write(base.join("in/a.3mf"), sheet(6, 2e-5)).unwrap();
    let watch = Arc::new(Unread::default());
    let mut r =
        Random { base, watch, meshes: vec![], read: vec![], fields: vec![], files: vec![], made: vec![], dice: 1 };
    std::fs::write(r.base.join("in/c.3mf"), sheet(6, 1e-5)).unwrap();
    r.import("a.3mf");
    r.import("c.3mf");
    let [a, c] = [0, 1].map(|k| r.meshes[k].clone());
    let smooth = [("mesh", text(&a)), ("max_displacement", V::Num(2e-5)), ("iterations", V::Num(2.))];
    let smoothed = made(&r.base, &r.watch, "mesh.smooth@1", &smooth).unwrap().remove(0);
    let params = [("meshes", V::Arr(vec![text(&a)])), ("unit", text("mm")), ("target", text("root:work/in/a2.3mf"))];
    made(&r.base, &r.watch, "export.mesh_3mf@1", &params).unwrap();
    r.import("a2.3mf");
    assert_eq!(r.meshes.len(), 3);
    let b = r.meshes[2].clone();
    // The first two name nothing of what the file was written from.
    for (actual, nominal) in [(&b, &c), (&c, &b), (&b, &a), (&b, &smoothed), (&smoothed, &b)] {
        let params = [
            ("actual", text(actual)),
            ("nominal", text(nominal)),
            ("max_distance", V::Num(1e-3)),
            ("max_angle", V::Num(1.)),
            ("method", text("normal")),
            ("alignment", text("none")),
        ];
        r.made = made(&r.base, &r.watch, "compare.surface_cad@1", &params).unwrap();
        r.whole(&[format!("{actual} {nominal}")]);
    }
    std::fs::remove_dir_all(&r.base).unwrap();
}

/// One comparison that comes out differently takes nothing else with it, is named, and can be made again.
#[test]
fn a_result_that_differs_closes_only_itself() {
    let base = start("scan-differs");
    let frame = FrameRef::from_bytes([1; 16]);
    let [nominal, good, bad] = [1, 2, 3].map(Uuid::from_u128);
    let watch = Arc::new(Unread::default());
    let run = |high: f64, command: &str, params: &[(&str, V)]| {
        let watch = Arc::clone(&watch);
        let composition = Composition::workspace().unwrap().with_scan_loader(move |_, inputs| {
            inputs.chunk_observer = Some(watch.clone());
            let pts = [[0., 0., 0.], [0.2, 0., 0.], [0.2, 0.1, 0.], [0., 0.1, 0.]];
            let mesh = Mesh::from_points(frame, &pts, &[[0, 1, 2], [0, 2, 3]]).unwrap();
            inputs.project.elements.insert(nominal, Element::Mesh(Box::new(mesh)));
            for (id, z) in [(good, 1e-4), (bad, high)] {
                let cloud = PointCloud::from_points(frame, &[[0.01, 0.025, z], [0.03, 0.025, 0.]]).unwrap();
                inputs.project.elements.insert(id, Element::Cloud(Box::new(Cloud::new(cloud))));
            }
            Ok(())
        });
        let answer = send(&mut session(&base, composition), command, obj(params));
        match answer.outcome {
            Outcome::Committed | Outcome::Computed => Ok(answer.result.unwrap()),
            _ => Err(format!("{answer:?}")),
        }
    };
    let compare = |high: f64, actual: Uuid| {
        let id = |id: Uuid| text(&id.to_string());
        let how = [("method", text("normal")), ("max_distance", V::Num(0.01)), ("max_angle", V::Num(1.))];
        let on = [("actual", id(actual)), ("nominal", id(nominal)), ("alignment", text("none"))];
        let V::Obj(o) = run(high, "compare.surface_cad@1", &[&on[..], &how[..]].concat()).unwrap() else { panic!() };
        let V::Arr(rows) = &o["outputs"] else { panic!() };
        text_at(&rows[0], &["element"]).unwrap()
    };
    let bins = |high: f64, field: &str| {
        run(high, "compare.surface_bin@1", &[("field", text(field)), ("bands", V::Arr(vec![V::Num(0.)]))])
    };
    let fields = [good, bad].map(|id| compare(2e-4, id));
    let before = bins(2e-4, &fields[0]).unwrap();
    // The host now supplies another scan under the ID of the second one.
    assert_eq!(bins(3e-4, &fields[0]).unwrap(), before);
    let why = bins(3e-4, &fields[1]).unwrap_err();
    assert!(why.contains("compare.surface_cad") && why.contains(&fields[1]), "{why}");
    read_all(&fields[0], |command, params| run(3e-4, command, params).map(drop));
    let unread = std::mem::take(&mut *watch.0.lock().unwrap());
    assert_eq!(unread.len(), 1, "{unread:?}");
    assert!(unread[0].starts_with(&fields[1]), "{unread:?}");
    // Made again, it is there again.
    let again = compare(3e-4, bad);
    assert!(bins(3e-4, &again).is_ok());
    std::fs::remove_dir_all(&base).unwrap();
}

/// The second evaluation of a point cannot be read any more. The first one, on another scan, must not come back as
/// the latest: it says "inside" where the last thing that was measured was outside.
#[test]
fn an_older_value_does_not_stand_in_for_one_that_cannot_be_read() {
    let base = start("scan-older");
    let frame = FrameRef::from_bytes([1; 16]);
    let [nominal, good, bad] = [1, 2, 3].map(Uuid::from_u128);
    let watch = Arc::new(Unread::default());
    let run = |high: f64, command: &str, params: &[(&str, V)]| {
        let watch = Arc::clone(&watch);
        let composition = Composition::workspace().unwrap().with_scan_loader(move |_, inputs| {
            inputs.chunk_observer = Some(watch.clone());
            let pts = [[0., 0., 0.], [0.2, 0., 0.], [0.2, 0.1, 0.], [0., 0.1, 0.]];
            let mesh = Mesh::from_points(frame, &pts, &[[0, 1, 2], [0, 2, 3]]).unwrap();
            inputs.project.elements.insert(nominal, Element::Mesh(Box::new(mesh)));
            for (id, z) in [(good, 0.), (bad, high)] {
                let points: Vec<[f64; 3]> =
                    (0..400).map(|i| [0.05 + 5e-4 * f64::from(i % 20), 0.05 + 5e-4 * f64::from(i / 20), z]).collect();
                let normal = std::array::from_fn(|k| vec![if k == 2 { 1. } else { 0. }; points.len()]);
                let attributes = fid_geo_types::AttributeSet { normal: Some(normal), ..Default::default() };
                let points = fid_geo_types::PointBuffer::from_points(&points);
                let cloud = PointCloud::new(frame, points, attributes).unwrap();
                inputs.project.elements.insert(id, Element::Cloud(Box::new(Cloud::new(cloud))));
            }
            Ok(())
        });
        let answer = send(&mut session(&base, composition), command, obj(params));
        match answer.outcome {
            Outcome::Committed | Outcome::Computed => Ok(answer.result.unwrap()),
            _ => Err(format!("{answer:?}")),
        }
    };
    let id = |id: Uuid| text(&id.to_string());
    let metres = |v: &[f64]| V::Arr(v.iter().map(|x| V::Num(*x)).collect());
    let point = [
        ("nominal", id(nominal)),
        ("position", metres(&[0.055, 0.055, 0.])),
        ("direction", metres(&[0., 0., 1.])),
        ("search_radius", V::Num(2e-3)),
        ("lower", V::Num(-1e-4)),
        ("upper", V::Num(1e-4)),
    ];
    let V::Obj(o) = run(2e-4, "compare.point_create@1", &point).unwrap() else { panic!() };
    let V::Arr(outputs) = &o["outputs"] else { panic!() };
    let V::Str(point) = &outputs[0] else { panic!() };
    let evaluate = |high: f64, actual: Uuid| {
        let on = [("points", V::Arr(vec![text(point)])), ("actual", id(actual)), ("alignment", text("none"))];
        run(high, "compare.point_evaluate@1", &on).unwrap();
    };
    evaluate(2e-4, good);
    evaluate(2e-4, bad);
    let listed = |high: f64| {
        let V::Obj(o) = run(high, "project.list_elements@1", &[("check_scan_results", V::Bool(true))]).unwrap() else {
            panic!()
        };
        let V::Obj(scans) = &o["scan_results"] else { panic!() };
        let V::Arr(rows) = &scans["results"] else { panic!() };
        let row = rows.iter().find(|r| text_at(r, &["id"]).as_deref() == Some(point)).unwrap();
        (scans["cannot_be_read"].clone(), text_at(row, &["readable"]).unwrap())
    };
    assert_eq!(listed(2e-4), (V::Num(0.), "yes".into()));
    // The host now supplies another second scan.
    std::mem::take(&mut *watch.0.lock().unwrap());
    assert_eq!(listed(3e-4), (V::Num(1.), "no".into()));
    let unread = std::mem::take(&mut *watch.0.lock().unwrap());
    assert!(unread.len() == 1 && unread[0].starts_with(point.as_str()), "{unread:?}");
    let why = run(3e-4, "compare.point_add_label@1", &[("source", text(point))]).unwrap_err();
    assert!(why.contains("compare.point_evaluate") && why.contains(point.as_str()), "{why}");
    // The report says it in its first lines and shows no value.
    let made = [("template", text("tmpl:deviation-summary")), ("title", text("Older"))];
    let report = run(3e-4, "report.apply_template@1", &made).unwrap();
    let report = text_at(&report, &["report_id"]).unwrap();
    let export = [("resolved", text(&report)), ("root", text("root:work")), ("name", text("older.html"))];
    run(3e-4, "report.export_html@1", &export).unwrap();
    let shown = std::fs::read_to_string(base.join("older.html")).unwrap();
    // A number and its unit stay on one line, in a tag of their own.
    let words = shown.replace("<span class=\"w\">", "").replace("</span>", "");
    assert!(words.contains("1 result of a scan command cannot be read and is not in this report"), "{shown}");
    assert!(!shown.contains("Places on scans") && shown.contains("Not shown"), "{shown}");
    // The point itself is there and can be evaluated again.
    evaluate(3e-4, bad);
    assert_eq!(listed(3e-4), (V::Num(0.), "yes".into()));
    std::fs::remove_dir_all(&base).unwrap();
}
