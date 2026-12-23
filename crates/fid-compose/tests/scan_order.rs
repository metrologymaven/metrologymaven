//! What a scan command answers must not depend on what else happened to be loaded: a call that computes only the
//! earlier results it needs records its answer in the journal, and every later reading of the whole project computes
//! it again among all the others. Where the two differ, the project can no longer be read.
//!
//! So random commands run in a project of the built program, and after each of them something reads all of it. The
//! sequence that first broke a project (1a7558b3) is a test of its own. `ORDER_SEED` and `ORDER_STEPS` choose what
//! the long run does.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
mod computer;

use computer::*;
use fid_canon::CValue as V;
use fid_geo_types::{FrameRef, Mesh};
use fid_io_mesh::builder::{BuiltMesh, MeshImportCounts, SourcePrecision};
use fid_io_mesh::tmf;
use std::collections::BTreeMap;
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
    /// Steps after the start, which may be undone; what the full reading names is made before them.
    steps: usize,
    files: usize,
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
        let mut shop =
            Shop { pc, nominal: none.clone(), imported: Vec::new(), meshes, derived: none, done, steps: 0, files: 0 };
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
        shop.steps = 0;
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
        let (code, envelope) = self.pc.fid(PROJECT, args);
        let refused = envelope.error.map(|e| e.message);
        self.done.push(format!("{} -> {}", args.join(" "), refused.as_deref().unwrap_or("done")));
        assert!(!refused.is_some_and(|m| m.contains("replay_mismatch")), "{:#?}", self.done);
        let result = envelope.result.filter(|_| code == 0)?;
        self.steps = if args[1] == "undo" { self.steps - 1 } else { self.steps + 1 };
        let V::Obj(o) = &result else { return None };
        let Some(V::Arr(made)) = o.get("outputs") else { return None };
        Some(match made.first()? {
            V::Str(id) => id.clone(),
            row => text(row, "element"),
        })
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
        match dice.below(14) {
            0 => {
                let by = ["0.01mm", "0.03mm"][dice.below(2)];
                let made = shop.run(&["mesh", "smooth", "--mesh", &mesh, "--max-displacement", by]);
                shop.meshes.extend(made);
            }
            1 => {
                let made = shop.run(&["mesh", "remove-spikes", "--mesh", &mesh, "--threshold", "0.02mm"]);
                shop.meshes.extend(made);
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
                let what = ["compare", "point-create", "--nominal", &nominal];
                points.extend(shop.run(&[&what[..], &at, &up, &limits].concat()));
            }
            10 if !points.is_empty() => {
                let point = dice.of(&points);
                let what = ["compare", "point-evaluate", "--points", &point, "--actual", &mesh, "--alignment", "none"];
                shop.run(&what);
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
            12 if shop.steps > 0 => {
                // What was undone is refused from here on, which is right, or comes back.
                shop.run(&["journal", "undo"]);
                if dice.below(3) > 0 {
                    shop.run(&["journal", "redo"]);
                }
            }
            _ => continue,
        }
        shop.read_all();
    }
}
