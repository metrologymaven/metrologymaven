//! What a scan command answers must not depend on what else happened to be loaded, and a value that is shown must be
//! the newest one of its place, or be named as left out: never an older one in its stead.
//!
//! Random commands run in a project of the built program. Some of their results are then made to differ: the step is
//! undone and recorded again as if it had given something else, which is how a project looks that another version
//! made. After every step a copy of the project, which is also a reopened one, is read in full: a report, its lists
//! and the results of the scan commands. `ORDER_SEED` and `ORDER_STEPS` choose what the long run does.
//!
//! The sequence that first broke a project (1a7558b3) is a test of its own.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
mod computer;
mod recorded;

use computer::*;
use fid_canon::CValue as V;
use fid_geo_types::{FrameRef, Mesh};
use fid_io_mesh::builder::{BuiltMesh, MeshImportCounts, SourcePrecision};
use fid_io_mesh::tmf;
use fid_journal::{Field, VerifiedEntry};
use recorded::{entries, record};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

type V3 = [f64; 3];

fn file(points: &[V3], triangles: &[[u64; 3]]) -> Vec<u8> {
    let mesh = Mesh::from_points(FrameRef::from_bytes([1; 16]), points, triangles).unwrap();
    let counts = MeshImportCounts {
        vertices: mesh.vertex_count(),
        faces: mesh.triangle_count(),
        degenerate_faces: 0,
        non_manifold_edges: 0,
        unreferenced_vertices: 0,
    };
    let geometry = BuiltMesh { mesh, source_precision: SourcePrecision::F64, counts, custom_attrs: BTreeMap::new() };
    tmf::write(&[tmf::Item { object: 1, geometry: Arc::new(geometry), frames: vec![tmf::IDENTITY] }], None).unwrap()
}
/// A plate of 100 x 100 x 5 mm with its top at z = 0.
fn plate() -> Vec<u8> {
    let corner = |i: usize| [0.1 * (i & 1) as f64, 0.1 * (i >> 1 & 1) as f64, if i & 4 == 0 { -0.005 } else { 0. }];
    let quads: [[u64; 4]; 6] = [[1, 3, 7, 5], [0, 4, 6, 2], [2, 6, 7, 3], [0, 1, 5, 4], [4, 5, 7, 6], [0, 2, 3, 1]];
    let faces: Vec<[u64; 3]> = quads.iter().flat_map(|q| [[q[0], q[1], q[2]], [q[0], q[2], q[3]]]).collect();
    file(&(0..8).map(corner).collect::<Vec<_>>(), &faces)
}
/// Its top as `n` x `n` points with a bump and a dent.
fn top(n: u64) -> Vec<u8> {
    let at = |i: u64| 0.0002 + 0.0996 * i as f64 / (n - 1) as f64;
    let high = |x: f64, y: f64| {
        let bell = |a: f64, b: f64, w: f64| (-((x - a).powi(2) + (y - b).powi(2)) / (w * w)).exp();
        0.0003 * bell(0.03, 0.04, 0.006) - 0.0002 * bell(0.07, 0.06, 0.005)
    };
    let points: Vec<V3> = (0..n * n).map(|k| (at(k % n), at(k / n))).map(|(x, y)| [x, y, high(x, y)]).collect();
    let cell = |k: u64| {
        let a = k / (n - 1) * n + k % (n - 1);
        [[a, a + 1, a + n + 1], [a, a + n + 1, a + n]]
    };
    file(&points, &(0..(n - 1) * (n - 1)).flat_map(cell).collect::<Vec<_>>())
}

/// A project with the plate and two scans of its top, and what was made in it.
struct Shop {
    pc: Computer,
    nominal: String,
    /// Elements that an import made and those that a command made.
    imported: Vec<String>,
    meshes: Vec<String>,
    derived: String,
    done: Vec<String>,
    files: usize,
    /// The name of each place by its ID.
    names: BTreeMap<String, String>,
    /// What has to be shown, after every step that can be undone and after those that were. What the full reading
    /// names is made before the first of them.
    past: Vec<Shown>,
    undone: Vec<Shown>,
}

/// What a report has to show of the project.
#[derive(Clone, Default, Debug)]
struct Shown {
    /// The newest value of each place that was evaluated, by its ID, in millimetres; `None` where it has none.
    values: BTreeMap<String, Option<f64>>,
    /// The results that cannot be read, also those of places.
    unread: BTreeSet<String>,
}
const PROJECT: Option<&str> = Some("root:work/order");
const NEAR: [&str; 8] = ["--alignment", "none", "--method", "normal", "--max-distance", "2mm", "--max-angle", "45deg"];

impl Shop {
    fn open(name: &str) -> Shop {
        let pc = Computer::new(name);
        let (work, scans) = (pc.base.join("work"), pc.base.join("in"));
        pc.approve(&[("work", "export", &work), ("scans", "import", &scans)]);
        for (name, bytes) in [("plate", plate()), ("a", top(26)), ("b", top(31))] {
            std::fs::write(scans.join(format!("{name}.3mf")), bytes).unwrap();
        }
        pc.done(None, &["project", "create-project", "--target", "root:work/order", "--label", "Order"]);
        let none = String::new();
        let (meshes, done) = (Vec::new(), Vec::new());
        let mut shop = Shop {
            pc,
            nominal: none.clone(),
            imported: Vec::new(),
            meshes,
            derived: none,
            done,
            files: 0,
            names: BTreeMap::new(),
            past: vec![],
            undone: vec![],
        };
        shop.nominal = shop.import("plate");
        for name in ["a", "b"] {
            let made = shop.import(name);
            shop.imported.push(made);
        }
        shop.meshes = shop.imported.clone();
        let a = shop.imported[0].clone();
        shop.derived =
            shop.run(&["mesh", "smooth", "--mesh", &a, "--max-displacement", "0.02mm"]).expect("a smoothed mesh");
        shop.meshes.push(shop.derived.clone());
        shop.past = vec![Shown::default()];
        shop
    }
    fn elements(&self) -> Vec<String> {
        let list = self.pc.done(PROJECT, &["project", "list-elements"]).1;
        items(&list, "elements").iter().map(|e| text(e, "id")).collect()
    }
    /// An import does not say what it made: the new one in the list is it.
    fn import(&self, name: &str) -> String {
        let known = self.elements();
        self.pc.done(PROJECT, &["import", "mesh-3mf", "--source", &format!("root:scans/{name}.3mf")]);
        self.elements().into_iter().find(|id| !known.contains(id)).expect("a new element")
    }
    /// Runs a command, which may be refused; the first element that it made.
    fn run(&mut self, args: &[&str]) -> Option<String> {
        self.made(args)?.into_iter().next()
    }
    /// Runs a command, which may be refused; all elements that it made, or whose newest result it is.
    fn made(&mut self, args: &[&str]) -> Option<Vec<String>> {
        let (code, envelope) = self.pc.fid(PROJECT, args);
        let refused = envelope.error.map(|e| e.message);
        self.done.push(format!("{} -> {}", args.join(" "), refused.as_deref().unwrap_or("done")));
        let known = self.past.last().is_some_and(|now| !now.unread.is_empty());
        assert!(known || !refused.is_some_and(|m| m.contains("replay_mismatch")), "{:#?}", self.done);
        let result = envelope.result.filter(|_| code == 0)?;
        match args[1] {
            "undo" => self.undone.extend(self.past.pop()),
            "redo" => self.past.extend(self.undone.pop()),
            // An undo passes over an export and does not count it.
            _ if args[0] == "export" => {}
            _ => {
                self.undone.clear();
                self.past.extend(self.past.last().cloned());
            }
        }
        let id = |row: &V| if let V::Str(id) = row { id.clone() } else { text(row, "element") };
        let V::Obj(o) = &result else { return Some(vec![]) };
        let rows = |key: &str| if let Some(V::Arr(rows)) = o.get(key) { rows.clone() } else { vec![] };
        let points = if args[1] == "point-evaluate" { rows("points") } else { vec![] };
        let mut made: Vec<String> = rows("outputs").iter().map(id).collect();
        for point in &points {
            let V::Obj(p) = point else { panic!() };
            let value = if let Some(V::Num(x)) = p.get("value") { Some(x * 1e3) } else { None };
            made.push(text(point, "char"));
            self.past.last_mut().unwrap().values.insert(text(point, "char"), value);
        }
        if let Some(now) = self.past.last_mut() {
            made.iter().for_each(|id| _ = now.unread.remove(id));
        }
        Some(made)
    }
    /// The last command gave another result than it recorded: `made` cannot be read.
    fn differ(&mut self, made: &[String], how: Other) {
        let folder = self.pc.base.join("work/order");
        let last = entries(&folder).pop().unwrap();
        let events = other(&last, how).expect("a scan result");
        self.pc.done(PROJECT, &["journal", "undo"]);
        record(&folder, &last, events);
        self.done.push(format!("which was made to differ ({how:?})"));
        self.past.last_mut().unwrap().unread.extend(made.iter().cloned());
    }
    /// What a copy of the project shows is the newest of everything, and what cannot be read is named.
    fn look(&self) {
        let (from, to) = (self.pc.base.join("work/order"), self.pc.base.join("work/look"));
        let _ = std::fs::remove_dir_all(&to);
        assert!(std::process::Command::new("cp").arg("-r").args([&from, &to]).status().unwrap().success());
        let look = Some("root:work/look");
        let made = ["report", "apply-template", "--template", "tmpl:deviation-summary", "--title", "T"];
        let report = text(&self.pc.done(look, &made).1, "report_id");
        let page = self.pc.base.join("work/look.html");
        let _ = std::fs::remove_file(&page);
        let to = ["--root", "root:work", "--name", "look.html"];
        self.pc.done(look, &[&["report", "export-html", "--resolved", &report], &to[..]].concat());
        // A number and its unit stay on one line, in a tag of their own.
        let page = std::fs::read_to_string(page).unwrap().replace("<span class=\"w\">", "").replace("</span>", "");
        let cells: Vec<&str> =
            page.split('<').filter_map(|t| t.split_once('>')).map(|t| t.1.trim()).filter(|t| !t.is_empty()).collect();
        let now = self.past.last().unwrap();
        let why = || format!("{now:?} after {:#?}", self.done);
        for (id, value) in &now.values {
            let row = cells.iter().position(|c| c.starts_with(&format!("{} at ", self.names[id])));
            if now.unread.contains(id) {
                assert!(
                    row.is_none(),
                    "{id} cannot be read, but {:?} is shown, {}",
                    &cells[row.unwrap()..][..2],
                    why()
                );
                assert!(page.contains(id.as_str()), "{id} cannot be read and is not named, {}", why());
                continue;
            }
            let shown = cells[row.unwrap_or_else(|| panic!("{id} is not shown, {}", why())) + 1];
            let shown = shown.strip_suffix(" mm").map(|x| x.replace('\u{2212}', "-").parse::<f64>().unwrap());
            let same = match (shown, value) {
                (Some(a), Some(b)) => (a - b).abs() < 6e-5,
                (a, b) => a.is_none() && b.is_none(),
            };
            assert!(same, "{id} shows {shown:?} and not {value:?}, {}", why());
        }
        for id in &now.unread {
            assert!(page.contains(id.as_str()), "{id} cannot be read and is not named, {}", why());
        }
        let list = self.pc.done(PROJECT, &["project", "list-elements", "--check-scan-results", "true"]).1;
        let V::Obj(list) = &list else { panic!() };
        let results = items(&list["scan_results"], "results");
        let unread = results.iter().filter(|r| text(r, "readable") == "no").map(|r| text(r, "id"));
        assert_eq!(unread.collect::<BTreeSet<_>>(), now.unread, "{}", why());
    }
    /// Exports an imported mesh and imports the file: an element that the project itself wrote. None if the
    /// project has that very file already, or no such mesh any more.
    fn again(&mut self, mesh: &str) -> Option<String> {
        self.files += 1;
        let name = format!("again{}.3mf", self.files);
        let (list, target) = (format!("[\"{mesh}\"]"), format!("root:work/{name}"));
        self.run(&["export", "mesh-3mf", "--meshes", &list, "--target", &target]);
        // Refused if the mesh was undone meanwhile.
        std::fs::copy(self.pc.base.join("work").join(&name), self.pc.base.join("in").join(&name)).ok()?;
        let known = self.elements();
        self.run(&["import", "mesh-3mf", "--source", &format!("root:scans/{name}")]);
        self.elements().into_iter().find(|id| !known.contains(id))
    }
    /// Something that reads the whole project, and changes nothing.
    fn read_all(&self) {
        let args = ["align", "run-prealign", "--measured", &self.derived, "--reference", &self.nominal, "--dry-run"];
        let (code, envelope) = self.pc.fid(PROJECT, &args);
        assert_eq!(code, 0, "the project can no longer be read: {:?} after {:#?}", envelope.error, self.done);
    }
}

/// A mesh of a file that the project itself wrote is compared after its original was used.
#[test]
fn a_mesh_that_the_project_wrote_itself_keeps_it_readable() {
    let mut shop = Shop::open("scan-order-again");
    shop.read_all();
    let original = shop.imported[0].clone();
    let copy = shop.again(&original).expect("a new element");
    shop.read_all();
    let nominal = shop.nominal.clone();
    let compare = ["compare", "surface-cad", "--actual", &copy, "--nominal", &nominal];
    shop.run(&[&compare[..], &NEAR].concat()).expect("a comparison");
    shop.read_all();
}

/// The newest value of a place cannot be read: the older one does not stand in for it, whatever went wrong. An undo
/// brings the older one back, for then it is the newest.
#[test]
fn an_older_value_never_stands_in_for_one_that_cannot_be_read() {
    let mut shop = Shop::open("scan-order-older");
    let nominal = shop.nominal.clone();
    let scans = shop.imported.clone();
    let at = ["--position", "30mm", "--position", "40mm", "--position", "0mm"];
    let up = ["--direction", "0", "--direction", "0", "--direction", "1"];
    let limits = ["--upper", "0.1mm", "--lower", "-0.1mm", "--search-radius", "8mm"];
    let what = ["compare", "point-create", "--nominal", &nominal, "--name", "Q"];
    let place = shop.run(&[&what[..], &at, &up, &limits].concat()).expect("a place");
    shop.names.insert(place.clone(), "Q".into());
    let read = |scan| ["compare", "point-evaluate", "--points", &place, "--actual", scan, "--alignment", "none"];
    shop.made(&read(&scans[0])).expect("a value");
    shop.look();
    for how in [Other::Digest, Other::Event] {
        let made = shop.made(&read(&scans[1])).expect("another value");
        shop.look();
        shop.differ(&made, how);
        shop.look();
        shop.run(&["journal", "undo"]);
        shop.look();
        shop.run(&["journal", "redo"]);
        shop.look();
        // Read again, it is there again.
        shop.made(&read(&scans[1])).expect("the value again");
        shop.look();
    }
}

/// The advice is to run the command again. That has to work for each place by itself, and for a field whose colour map
/// is as old as the comparison was.
#[test]
fn what_cannot_be_read_can_be_made_again() {
    let mut shop = Shop::open("scan-order-again-made");
    let (nominal, scan) = (shop.nominal.clone(), shop.imported[0].clone());
    let folder = shop.pc.base.join("work/order");
    let mut wrong = Vec::new();

    // Two places are read by one command, and one of them is read again.
    let mut places = Vec::new();
    for (name, x) in [("Q", "30mm"), ("R", "60mm")] {
        let at = ["--position", x, "--position", "40mm", "--position", "0mm"];
        let up = ["--direction", "0", "--direction", "0", "--direction", "1"];
        let limits = ["--upper", "0.1mm", "--lower", "-0.1mm", "--search-radius", "8mm"];
        let what = ["compare", "point-create", "--nominal", &nominal, "--name", name];
        places.push(shop.run(&[&what[..], &at, &up, &limits].concat()).expect("a place"));
        shop.names.insert(places.last().unwrap().clone(), name.into());
    }
    let on = ["--actual", &scan, "--alignment", "none"];
    let both = ["compare", "point-evaluate", "--points", &places[0], "--points", &places[1]];
    let made = shop.made(&[&both[..], &on].concat()).expect("two values");
    shop.differ(&made, Other::Digest);
    if shop.made(&[&["compare", "point-evaluate", "--points", &places[0]], &on[..]].concat()).is_none() {
        wrong.push("one place alone cannot be read again");
    }
    // Then the other one, and both can be used.
    if shop.made(&[&["compare", "point-evaluate", "--points", &places[1]], &on[..]].concat()).is_none() {
        wrong.push("the other place cannot be read again");
    }
    for place in &places {
        if shop.made(&["compare", "point-add-label", "--source", place]).is_none() {
            wrong.push("a place that was read again cannot get a label");
        }
    }

    // A comparison and its colour map, of which the comparison gives something else now.
    let compare = ["compare", "surface-cad", "--actual", &scan, "--nominal", &nominal];
    let compare = [&compare[..], &NEAR].concat();
    let field = shop.run(&compare).expect("a field");
    let spec = include_str!("../../../fixtures/viz/devfield-10k/cmap-5bin.json");
    std::fs::write(shop.pc.base.join("in/map.json"), format!(r#"{{"field":"{field}","spec":{spec}}}"#)).unwrap();
    let map = ["view", "set-colormap", "--params", "root:scans/map.json"];
    shop.made(&map).expect("a colour map");
    let all = entries(&folder);
    let [.., compared, mapped] = all.as_slice() else { panic!() };
    shop.pc.done(PROJECT, &["journal", "undo", "--steps", "2"]);
    record(&folder, compared, other(compared, Other::Digest).unwrap());
    let head = entries(&folder).pop().unwrap().header.hash;
    let Some(V::Arr(events)) = mapped.payload.values.get(&Field::Events).cloned() else { panic!() };
    let mut mapped = mapped.clone();
    mapped.header.logical_parent = Some(head);
    record(&folder, &mapped, events);
    shop.past.last_mut().unwrap().unread.insert(field.clone());
    shop.run(&compare).expect("the comparison again");
    if shop.made(&["compare", "extreme-search", "--field", &field, "--count", "1", "--separation", "5mm"]).is_none() {
        wrong.push("nothing can be done with the field, because of its colour map");
    }
    if shop.made(&map).is_none() {
        wrong.push("the colour map cannot be set again");
    }
    assert!(wrong.is_empty(), "{wrong:#?} after {:#?}", shop.done);
}

/// Where the face looks along the measured axis, the limits hold for the part of each deviation along that axis, as
/// they do half a degree beside it.
#[test]
fn limits_along_an_axis_mean_the_same_on_the_crest_of_a_cylinder() {
    let shop = Shop::open("scan-order-crest");
    // A half cylinder of 10 mm along z, and its scan, 0.15 mm too large from 46 to 63 degrees.
    let half = |n: usize, rows: usize, more: &dyn Fn(f64) -> f64| {
        let point = |k: usize| {
            let a = (k % n) as f64 / (n - 1) as f64 * std::f64::consts::PI - std::f64::consts::FRAC_PI_2;
            let r = 0.01 + more(a.to_degrees().abs());
            [r * a.cos(), r * a.sin(), (k / n) as f64 / (rows - 1) as f64 * 0.02]
        };
        let points: Vec<V3> = (0..n * rows).map(point).collect();
        let cell = |k: usize| {
            let a = k / (n - 1) * n + k % (n - 1);
            [[a, a + 1, a + n + 1], [a, a + n + 1, a + n]].map(|t| t.map(|v| v as u64))
        };
        file(&points, &(0..(n - 1) * (rows - 1)).flat_map(cell).collect::<Vec<_>>())
    };
    let scans = shop.pc.base.join("in");
    std::fs::write(scans.join("cylinder.3mf"), half(721, 2, &|_| 0.)).unwrap();
    let raised = |a: f64| if (46. ..63.).contains(&a) { 1.5e-4 } else { 0. };
    std::fs::write(scans.join("measured.3mf"), half(181, 41, &raised)).unwrap();
    let (nominal, scan) = (shop.import("cylinder"), shop.import("measured"));
    let outside = |degrees: f64| {
        let (y, x) = degrees.to_radians().sin_cos();
        let at = [format!("{}mm", 10. * x), format!("{}mm", 10. * y), x.to_string(), y.to_string()];
        let place = ["--position", &at[0], "--position", &at[1], "--position", "10mm"];
        let up = ["--direction", &at[2], "--direction", &at[3], "--direction", "0", "--type", "axis_x"];
        let limits = ["--upper", "0.1mm", "--lower", "-0.1mm", "--search-radius", "9mm", "--max-angle", "60deg"];
        let what = ["compare", "point-create", "--nominal", &nominal];
        let made = shop.pc.done(PROJECT, &[&what[..], &place, &up, &limits].concat()).1;
        let V::Str(id) = &items(&made, "outputs")[0] else { panic!() };
        let what = ["compare", "point-evaluate", "--points", id, "--actual", &scan, "--alignment", "none"];
        let read = shop.pc.done(PROJECT, &what).1;
        let V::Obj(point) = &items(&read, "points")[0] else { panic!() };
        let V::Obj(told) = &point["statement"] else { panic!() };
        let V::Obj(face) = &told["this_face"] else { panic!() };
        let V::Num(n) = face["outside_limits"] else { panic!() };
        n
    };
    let (crest, beside) = (outside(0.), outside(0.5));
    assert!((crest - beside).abs() < 0.2 * beside, "{crest} points are outside at the crest, {beside} beside it");
}

#[test]
fn a_few_random_commands_keep_the_project_readable() {
    random(9, 10);
}

#[test]
#[ignore = "a long search; run with --release"]
fn many_random_commands_keep_the_project_readable() {
    let of = |name: &str, or: u64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(or);
    let first = of("ORDER_SEED", 9);
    std::thread::scope(|s| {
        for seed in first..first + 4 {
            s.spawn(move || random(seed, of("ORDER_STEPS", 25)));
        }
    });
}

/// How a result is made to differ.
#[derive(Clone, Copy, Debug)]
enum Other {
    /// The recorded digest is not that of what the command gives.
    Digest,
    /// What was recorded of a comparison point cannot be computed at all.
    Event,
}

/// The events of `entry`, of which one has another result. `None` if it has no scan result.
fn other(entry: &VerifiedEntry, how: Other) -> Option<Vec<V>> {
    let Some(V::Arr(mut events)) = entry.payload.values.get(&Field::Events).cloned() else { return None };
    let wrong = V::Str(format!("sha256:{}", "7".repeat(64)));
    let bodies = events.iter_mut().filter_map(|e| if let V::Obj(e) = e { e.get_mut("body") } else { None });
    for body in bodies {
        let V::Obj(body) = body else { continue };
        if body.get("domain") != Some(&V::Str("scan@1".into())) {
            continue;
        }
        if let (Other::Event, Some(V::Obj(event))) = (how, body.get_mut("points_event")) {
            event.insert("schema".into(), wrong);
        } else if let Some(V::Obj(row)) = match body.get_mut("project_outputs") {
            Some(V::Arr(rows)) => rows.first_mut(),
            _ => None,
        } {
            row.insert("digest".into(), wrong);
        } else {
            body.insert("result_digest".into(), wrong);
        }
        return Some(events);
    }
    None
}

/// SplitMix64.
struct Dice(u64);
impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    }
    fn of(&mut self, all: &[String]) -> String {
        all[self.below(all.len())].clone()
    }
}

fn random(seed: u64, steps: u64) {
    let mut dice = Dice(seed);
    let mut shop = Shop::open(&format!("scan-order-{seed}"));
    let nominal = shop.nominal.clone();
    let (mut fields, mut extremes, mut points) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..steps {
        // Half of the time the newest mesh, so that what was just made or imported again is used.
        let newest = shop.meshes.last().unwrap().clone();
        let mesh = if dice.below(2) == 0 { newest } else { dice.of(&shop.meshes) };
        let other = dice.of(&shop.meshes);
        let (x, y) = (format!("{}mm", 10 + dice.below(80)), format!("{}mm", 10 + dice.below(80)));
        match dice.below(17) {
            0 => {
                let by = ["0.01mm", "0.03mm"][dice.below(2)];
                let made = shop.run(&["mesh", "smooth", "--mesh", &mesh, "--max-displacement", by]);
                shop.meshes.extend(made);
            }
            1 => {
                let made = shop.run(&["mesh", "remove-spikes", "--mesh", &mesh, "--threshold", "0.02mm"]);
                if let Some(made) = made {
                    if dice.below(2) == 0 {
                        shop.differ(std::slice::from_ref(&made), Other::Digest);
                    }
                    shop.meshes.push(made);
                }
            }
            2 => {
                let at = ["--point", &x, "--point", "50mm", "--point", "0mm"];
                let across = ["--normal", "1", "--normal", "0", "--normal", "0", "--side", "positive"];
                let made = shop.run(&[&["mesh", "cut-plane", "--mesh", &mesh], &at[..], &across].concat());
                shop.meshes.extend(made);
            }
            3 => {
                let made = shop.run(&["mesh", "merge-meshes", "--meshes", &mesh, "--meshes", &other]);
                shop.meshes.extend(made);
            }
            4 | 5 => {
                let what = ["compare", "surface-cad", "--actual", &mesh, "--nominal", &nominal];
                fields.extend(shop.run(&[&what[..], &NEAR].concat()));
            }
            6 => {
                let what = ["compare", "surface-actual", "--actual", &mesh, "--reference", &other];
                fields.extend(shop.run(&[&what[..], &NEAR].concat()));
            }
            7 if !fields.is_empty() => {
                let field = dice.of(&fields);
                let how = ["--count", "2", "--separation", "5mm"];
                extremes.extend(shop.run(&[&["compare", "extreme-search", "--field", &field], &how[..]].concat()));
            }
            8 if !extremes.is_empty() => {
                shop.run(&["compare", "point-add-labels-extremes", "--extremes", &dice.of(&extremes)]);
            }
            9 => {
                let at = ["--position", &x, "--position", &y, "--position", "0mm"];
                let up = ["--direction", "0", "--direction", "0", "--direction", "1"];
                let limits = ["--upper", "0.1mm", "--lower", "-0.1mm", "--search-radius", "8mm"];
                let name = format!("P{}", shop.names.len());
                let what = ["compare", "point-create", "--nominal", &nominal, "--name", &name];
                if let Some(point) = shop.run(&[&what[..], &at, &up, &limits].concat()) {
                    shop.names.insert(point.clone(), name);
                    points.push(point);
                }
            }
            10 | 14..=16 if !points.is_empty() => {
                let point = dice.of(&points);
                let second = dice.of(&points);
                let mut what = vec!["compare", "point-evaluate", "--points", &point];
                if second != point && dice.below(2) == 0 {
                    what.extend(["--points", &second]);
                }
                what.extend(["--actual", &mesh, "--alignment", "none"]);
                let made = shop.made(&what);
                if let Some(made) = made.filter(|_| dice.below(3) == 0) {
                    shop.differ(&made, [Other::Digest, Other::Event][dice.below(2)]);
                }
                if dice.below(2) == 0 {
                    shop.run(&["compare", "point-add-label", "--source", &point]);
                }
            }
            11 | 13 => {
                let original = dice.of(&shop.imported);
                if let Some(copy) = shop.again(&original) {
                    shop.imported.push(copy.clone());
                    shop.meshes.push(copy);
                }
            }
            12 if shop.past.len() > 1 => {
                // What was undone is refused from here on, which is right, or comes back.
                shop.run(&["journal", "undo"]);
                if dice.below(3) > 0 {
                    shop.run(&["journal", "redo"]);
                }
            }
            _ => continue,
        }
        shop.read_all();
        shop.look();
    }
}

/// A result that cannot be read any more can be deleted like any other, and nothing speaks of it after that; undone,
/// it is named again. The same for a place, whose definition goes with it.
#[test]
fn what_cannot_be_read_can_be_deleted() {
    let mut shop = Shop::open("scan-order-deleted");
    let (nominal, scan) = (shop.nominal.clone(), shop.imported[0].clone());
    let compare = ["compare", "surface-cad", "--actual", &scan, "--nominal", &nominal];
    let made = shop.made(&[&compare[..], &NEAR].concat()).expect("a comparison");
    shop.differ(&made, Other::Digest);
    let field = made[0].clone();
    let at = ["--position", "30mm,40mm,0mm", "--direction", "0,0,1", "--name", "Q"];
    let limits = ["--upper", "0.1mm", "--lower", "-0.1mm", "--search-radius", "8mm"];
    let what = ["compare", "point-create", "--nominal", &nominal];
    let place = shop.run(&[&what[..], &at, &limits].concat()).expect("a place");
    let scans = |shop: &Shop| {
        let list = shop.pc.done(PROJECT, &["project", "list-elements", "--check-scan-results"]).1;
        let V::Obj(list) = list else { panic!() };
        let V::Obj(scans) = &list["scan_results"] else { panic!("{list:?}") };
        let V::Num(unread) = scans["cannot_be_read"] else { panic!("{scans:?}") };
        let all = format!("{:?}", scans["results"]);
        (unread, all.contains(&field), all.contains(&place))
    };
    assert_eq!(scans(&shop), (1., true, true));
    shop.pc.done(PROJECT, &["project", "delete-element", "--ids", &field]);
    assert_eq!(scans(&shop), (0., false, true));
    shop.pc.done(PROJECT, &["project", "delete-element", "--ids", &place]);
    assert_eq!(scans(&shop), (0., false, false));
    let read = ["compare", "point-evaluate", "--points", &place, "--actual", &scan, "--alignment", "none"];
    let (code, why) = shop.pc.refused(PROJECT, &read);
    assert!(why.contains(&format!("the point {place} was deleted")), "{code:?} {why}");
    // The same comparison again has the same ID, and it is there.
    assert_eq!(shop.run(&[&compare[..], &NEAR].concat()).as_ref(), Some(&field));
    assert_eq!(scans(&shop), (0., true, false));
    for want in [(0., false, false), (0., false, true), (1., true, true)] {
        shop.pc.done(PROJECT, &["journal", "undo"]);
        assert_eq!(scans(&shop), want);
    }
}

/// The alignment was wrong: it is deleted with what was measured in it, and the same place is measured again. The new
/// value is there for every command and stays, also when the project is opened again and after an undo and a redo.
#[test]
fn a_place_is_measured_again_after_its_alignment_was_deleted() {
    let mut shop = Shop::open("scan-order-aligned-again");
    let (nominal, scan) = (shop.nominal.clone(), shop.imported[0].clone());
    let at = ["--position", "30mm,40mm,0mm", "--direction", "0,0,1", "--name", "Q"];
    let limits = ["--upper", "0.1mm", "--lower", "-0.1mm", "--search-radius", "8mm"];
    let what = ["compare", "point-create", "--nominal", &nominal];
    let place = shop.run(&[&what[..], &at, &limits].concat()).expect("a place");
    let align = |shop: &Shop, by: &str| {
        let matrix = format!("1,0,0,0,0,1,0,0,0,0,1,{by},0,0,0,1");
        let form = ["--form", "matrix4", "--order", "row_major", "--length-unit", "mm"];
        let what = ["align", "set-matrix", "--direction", "data_to_reference", "--matrix", &matrix];
        text(&shop.pc.done(PROJECT, &[&what[..], &form].concat()).1, "alignment")
    };
    let measure = |shop: &mut Shop, alignment: &str| {
        let read = ["compare", "point-evaluate", "--points", &place, "--actual", &scan, "--alignment", alignment];
        shop.made(&read).expect("a value");
    };
    let label = |shop: &Shop| shop.pc.fid(PROJECT, &["compare", "point-add-label", "--source", &place]).0;
    let first = align(&shop, "0.25");
    measure(&mut shop, &first);
    assert_eq!(label(&shop), 0);
    shop.pc.done(PROJECT, &["align", "delete-alignment", "--alignment", &first, "--mode", "cascade"]);
    assert_ne!(label(&shop), 0, "its value went with the alignment");
    let second = align(&shop, "0.01");
    for alignment in [second.as_str(), "none"] {
        measure(&mut shop, alignment);
        assert_eq!(label(&shop), 0, "{alignment}");
    }
    for step in ["undo", "redo"] {
        shop.pc.done(PROJECT, &["journal", step]);
    }
    assert_eq!(label(&shop), 0);
    // It is an element of the project like any other.
    shop.pc.done(PROJECT, &["project", "show-dependencies", "--element", &place]);
}

/// A comparison that was deleted and is made again has the same ID. What came with the first one is gone: its limits,
/// its labels and its extremes. New ones are there and stay (SCAN.CMP.BAND).
#[test]
fn a_comparison_that_was_deleted_and_made_again_starts_afresh() {
    let mut shop = Shop::open("scan-order-made-again");
    let (nominal, scan) = (shop.nominal.clone(), shop.imported[0].clone());
    let compare = ["compare", "surface-cad", "--actual", &scan, "--nominal", &nominal];
    let compare = [&compare[..], &NEAR].concat();
    let field = shop.run(&compare).expect("a comparison");
    let set = |shop: &Shop, upper: &str| {
        shop.pc.fid(PROJECT, &["compare", "set-limits", "--field", &field, "--upper", upper]).0
    };
    let show = |shop: &Shop| {
        let shown = shop.pc.done(PROJECT, &["compare", "show-limits", "--field", &field]).1;
        let V::Obj(shown) = shown else { panic!() };
        shown["limits"].clone()
    };
    let extremes = ["compare", "extreme-search", "--field", &field, "--count", "1", "--separation", "5mm"];
    let section = |shop: &mut Shop| {
        let made = shop.run(&extremes).expect("extremes");
        shop.made(&["compare", "point-add-labels-extremes", "--extremes", &made]).expect("labels");
        made
    };
    assert_eq!(set(&shop, "0.1mm"), 0);
    let old = section(&mut shop);
    let results = |shop: &Shop| -> Vec<String> {
        let list = shop.pc.done(PROJECT, &["project", "list-elements", "--check-scan-results", "true"]).1;
        let V::Obj(list) = &list else { panic!() };
        items(&list["scan_results"], "results").iter().map(|r| text(r, "id")).collect()
    };
    // With what was made from it.
    shop.pc.done(PROJECT, &["project", "delete-element", "--ids", &results(&shop).join(",")]);
    assert_ne!(set(&shop, "0.1mm"), 0, "it is deleted");
    // The same command gives the same ID.
    assert_eq!(shop.run(&compare).as_deref(), Some(field.as_str()));
    assert_eq!(show(&shop), V::Null, "the limits of the deleted one came back");
    assert_eq!(set(&shop, "0.2mm"), 0);
    assert_eq!(section(&mut shop), old);
    for step in ["undo", "redo"] {
        shop.pc.done(PROJECT, &["journal", step]);
    }
    assert_ne!(show(&shop), V::Null);
    let made = results(&shop);
    assert!(made.contains(&field) && made.contains(&old), "{made:?}");
}
