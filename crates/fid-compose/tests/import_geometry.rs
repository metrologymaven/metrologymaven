//! Real files into a project and on into the alignment, comparison, mesh and cloud commands,
//! through the bus and the project store, with every command in a session of its own.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use common::*;
use fid_bus::policy::fs::Roots;
use fid_bus_api::PortKind;
use fid_canon::CValue as V;
use fid_compose::ProjectRef;
use fid_store::OpenMode;
use fid_surface::{Envelope, Outcome};
use fid_types::CommandId;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

type Point = [f64; 3];

fn s(t: &str) -> V {
    V::Str(t.into())
}
fn start(name: &str) -> PathBuf {
    let base = temp_dir(name);
    new_project(&base);
    fs::create_dir(base.join("in")).unwrap();
    base
}
fn session(base: &Path) -> Track {
    let root = |dir: &Path, id, kind| obj(&[("id", s(id)), ("kind", s(kind)), ("path", s(dir.to_str().unwrap()))]);
    let roots = V::Arr(vec![root(base, "work", "export"), root(&base.join("in"), "src", "import")]);
    let mut h = host(plain_host(), PortKind::Cli, Roots::from_value(&roots).unwrap());
    h.open_project(ProjectRef::Handle("root:work/p".into()), OpenMode::Write).unwrap();
    tracker(h.into_transport())
}
fn call(base: &Path, command: &str, params: &[(&str, V)]) -> Envelope {
    send(&mut session(base), command, obj(params))
}
fn commit(base: &Path, command: &str, params: &[(&str, V)]) -> V {
    let response = call(base, command, params);
    assert_eq!(response.outcome, Outcome::Committed, "{command}: {response:?}");
    response.result.unwrap()
}
fn list<'a>(v: &'a V, key: &str) -> &'a [V] {
    let V::Obj(fields) = v else { panic!("{v:?}") };
    let V::Arr(items) = &fields[key] else { panic!("{key}: {v:?}") };
    items
}
fn number(v: &V, key: &str) -> f64 {
    let V::Obj(fields) = v else { panic!("{v:?}") };
    match &fields[key] {
        V::Num(n) => *n,
        V::Str(t) => t.parse().unwrap(),
        other => panic!("{key}: {other:?}"),
    }
}
/// The one element that an import made.
fn imported(result: &V) -> String {
    let [V::Str(id)] = list(result, "elements") else { panic!("{result:?}") };
    id.clone()
}
fn output(result: &V) -> String {
    text_at(&list(result, "outputs")[0], &["element"]).unwrap()
}

/// A closed box from the origin to `size`, each side cut into `n` × `n` squares: shared corners,
/// and triangles that face outwards.
fn block(size: Point, n: usize) -> (Vec<Point>, Vec<[usize; 3]>) {
    let mut points: Vec<[usize; 3]> = Vec::new();
    let mut at = std::collections::BTreeMap::new();
    let mut triangles = Vec::new();
    for axis in 0..3 {
        let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
        for top in [false, true] {
            for i in 0..n {
                for j in 0..n {
                    let quad = [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)].map(|(a, b)| {
                        let mut p = [0; 3];
                        (p[axis], p[u], p[v]) = (if top { n } else { 0 }, a, b);
                        *at.entry(p).or_insert_with(|| {
                            points.push(p);
                            points.len() - 1
                        })
                    });
                    let [a, b, c, d] = quad;
                    triangles.extend(if top { [[a, b, c], [a, c, d]] } else { [[a, c, b], [a, d, c]] });
                }
            }
        }
    }
    let place = |p: [usize; 3]| std::array::from_fn(|k| size[k] * p[k] as f64 / n as f64);
    (points.into_iter().map(place).collect(), triangles)
}

/// A binary STL file.
fn stl(points: &[Point], triangles: &[[usize; 3]]) -> Vec<u8> {
    let mut out = vec![b' '; 80];
    out.extend((triangles.len() as u32).to_le_bytes());
    for t in triangles {
        out.extend([0u8; 12]);
        for v in t {
            out.extend(points[*v].iter().flat_map(|x| (*x as f32).to_le_bytes()));
        }
        out.extend([0, 0]);
    }
    out
}
/// A binary PLY file with double coordinates; without triangles, a point cloud.
fn ply(points: &[Point], triangles: &[[usize; 3]]) -> Vec<u8> {
    let mut out = format!(
        "ply\nformat binary_little_endian 1.0\nelement vertex {}\nproperty double x\nproperty double y\nproperty double z\n",
        points.len()
    );
    if !triangles.is_empty() {
        out += &format!("element face {}\nproperty list uchar int vertex_indices\n", triangles.len());
    }
    let mut out = (out + "end_header\n").into_bytes();
    out.extend(points.iter().flatten().flat_map(|x| x.to_le_bytes()));
    for t in triangles {
        out.push(3);
        out.extend(t.iter().flat_map(|i| (*i as i32).to_le_bytes()));
    }
    out
}

const SIZE: Point = [100.0, 60.0, 40.0];
const HIGH: f64 = 0.05;

/// The scan of a block whose top is [`HIGH`] mm too high, in a machine frame that is turned by
/// about 0.6 degrees about z and shifted from the nominal one.
fn scan(n: usize) -> (Vec<Point>, Vec<[usize; 3]>) {
    let (mut points, triangles) = block(SIZE, n);
    // An exact rotation: 200² + 1² is not a square, so use the half-angle form with t = 1/200.
    let t = 1.0 / 200.0;
    let (c, w) = ((1.0 - t * t) / (1.0 + t * t), 2.0 * t / (1.0 + t * t));
    for p in &mut points {
        if p[2] == SIZE[2] {
            p[2] += HIGH;
        }
        *p = [c * p[0] - w * p[1] + 0.8, w * p[0] + c * p[1] - 0.6, p[2] + 0.4];
    }
    (points, triangles)
}

/// The least and the largest deviation of the scan from the nominal in `file`.
fn off_from(base: &Path, file: &str, actual: &str, alignment: &str) -> (V, f64, f64) {
    let mm = ("unit", s("mm"));
    // Nothing in an OBJ file says what it is.
    let command = if file.ends_with(".obj") { "import.mesh_obj@1" } else { "import.file@1" };
    let made = commit(base, command, &[("source", s(&format!("root:src/{file}"))), mm]);
    let compared = commit(
        base,
        "compare.surface_cad@1",
        &[
            ("actual", s(actual)),
            ("nominal", s(&imported(&made))),
            ("alignment", s(alignment)),
            ("method", s("shortest")),
            ("max_distance", V::Num(0.001)),
            ("max_angle", V::Num(3.0)),
        ],
    );
    let V::Obj(fields) = &compared else { panic!() };
    (made, number(&fields["report"], "min"), number(&fields["report"], "max"))
}

/// 3-2-1 on the bottom, front and left side of the block, measured on the scan `mesh`.
fn align(base: &Path, mesh: &str) -> String {
    let made = commit(base, "align.run_rps_vector@1", &six_points(mesh));
    assert_eq!(text_at(&made, &["status"]).as_deref(), Some("converged"), "{made:?}");
    text_at(&made, &["id"]).unwrap()
}

/// An alignment on six points of the block.
fn six_points(mesh: &str) -> [(&'static str, V); 4] {
    let point = |name: &str, at: [f64; 3], vector: [f64; 3]| {
        obj(&[
            ("name", s(name)),
            ("nominal", V::Arr(at.map(V::Num).to_vec())),
            ("vector", V::Arr(vector.map(V::Num).to_vec())),
            ("locked", V::Bool(true)),
            ("source", obj(&[("Surface", obj(&[("mesh", s(mesh))]))])),
        ])
    };
    let points = V::Arr(vec![
        point("A1", [10., 10., 0.], [0., 0., -1.]),
        point("A2", [90., 10., 0.], [0., 0., -1.]),
        point("A3", [50., 50., 0.], [0., 0., -1.]),
        point("B1", [10., 0., 20.], [0., -1., 0.]),
        point("B2", [90., 0., 20.], [0., -1., 0.]),
        point("C1", [0., 30., 20.], [-1., 0., 0.]),
    ]);
    [("unit", s("mm")), ("threshold", V::Num(1e-7)), ("max_iterations", V::Num(50.)), ("points", points)]
}

/// The share of the points of a deviation field in each band.
fn bins(base: &Path, field: &str, bands: &[f64]) -> Vec<f64> {
    let bands = V::Arr(bands.iter().map(|x| V::Num(*x)).collect());
    let answer = call(base, "compare.surface_bin@1", &[("field", s(field)), ("bands", bands)]);
    assert_eq!(answer.outcome, Outcome::Computed, "{answer:?}");
    list(&answer.result.unwrap(), "summary").iter().map(|b| number(b, "count")).collect()
}

#[test]
fn an_imported_scan_aligns_to_an_imported_nominal_and_shows_its_known_offset() {
    let base = start("import-compare");
    let (points, triangles) = block(SIZE, 4);
    fs::write(base.join("in/nominal.stl"), stl(&points, &triangles)).unwrap();
    let (points, triangles) = scan(10);
    fs::write(base.join("in/scan.ply"), ply(&points, &triangles)).unwrap();
    let mm = ("unit", s("mm"));
    let nominal = imported(&commit(&base, "import.mesh_stl@1", &[("source", s("root:src/nominal.stl")), mm.clone()]));
    let actual = imported(&commit(&base, "import.file@1", &[("source", s("root:src/scan.ply")), mm]));
    let alignment = align(&base, &actual);
    let compared = commit(
        &base,
        "compare.surface_cad@1",
        &[
            ("actual", s(&actual)),
            ("nominal", s(&nominal)),
            ("alignment", s(&alignment)),
            ("method", s("shortest")),
            ("max_distance", V::Num(0.001)),
            ("max_angle", V::Num(3.0)),
        ],
    );
    let V::Obj(fields) = &compared else { panic!() };
    assert_eq!(number(&fields["report"], "valid"), points.len() as f64, "{compared:?}");
    // 11 × 11 points of the top are 0.05 mm high, and the others are where they should be, both to
    // a tenth of a micrometre.
    let field = output(&compared);
    let counts = bins(&base, &field, &[-0.0000001, 0.0000001, 0.0000499, 0.0000501]);
    assert_eq!(counts, [0., points.len() as f64 - 121., 0., 121., 0.]);
    fs::remove_dir_all(base).unwrap();
}

/// A deviation is positive outside of the nominal, whichever way round its triangles are written.
#[test]
fn a_nominal_that_is_inside_out_does_not_turn_the_sign() {
    let base = start("inside-out");
    let (points, triangles) = scan(10);
    fs::write(base.join("in/scan.ply"), ply(&points, &triangles)).unwrap();
    let source = [("source", s("root:src/scan.ply")), ("unit", s("mm"))];
    let actual = imported(&commit(&base, "import.file@1", &source));
    let alignment = align(&base, &actual);
    let (points, right) = block(SIZE, 4);
    let turned: Vec<_> = right.iter().map(|&[a, b, c]| [a, c, b]).collect();
    for (name, triangles) in [("right", &right), ("turned", &turned)] {
        fs::write(base.join(format!("in/{name}.stl")), stl(&points, triangles)).unwrap();
        fs::write(base.join(format!("in/{name}.ply")), ply(&points, triangles)).unwrap();
        let corners = points.iter().map(|[x, y, z]| format!("v {x} {y} {z}\n"));
        let sides = triangles.iter().map(|[a, b, c]| format!("f {} {} {}\n", a + 1, b + 1, c + 1));
        fs::write(base.join(format!("in/{name}.obj")), corners.chain(sides).collect::<String>()).unwrap();
        for ending in ["stl", "ply", "obj"] {
            let (made, low, high) = off_from(&base, &format!("{name}.{ending}"), &actual, &alignment);
            assert!((high - HIGH / 1000.).abs() < 1e-7 && low.abs() < 1e-7, "{name}.{ending}: {low} {high}");
            assert_eq!(format!("{made:?}").contains("mesh_turned"), name == "turned", "{made:?}");
        }
    }
    fs::remove_dir_all(base).unwrap();
}

/// What a point 0.05 mm inside the material shows, over the edge between two triangles of the nominal.
#[test]
fn a_turned_nominal_is_still_one_surface() {
    let base = start("turned-surface");
    let (points, right) = block(SIZE, 4);
    let turned: Vec<_> = right.iter().map(|&[a, b, c]| [a, c, b]).collect();
    fs::write(base.join("in/right.stl"), stl(&points, &right)).unwrap();
    fs::write(base.join("in/turned.stl"), stl(&points, &turned)).unwrap();
    fs::write(base.join("in/point.csv"), "x,y,z\n37.5,22.5,39.95\n50,30,39.95\n50,22.5,39.95\n").unwrap();
    let options = obj(&[("confirm_mapping", V::Bool(true))]);
    let source = [("source", s("root:src/point.csv")), ("unit", s("mm")), ("role", s("actual")), ("options", options)];
    let actual = imported(&commit(&base, "import.cloud_ascii@1", &source));
    for name in ["right.stl", "turned.stl"] {
        let (_, low, high) = off_from(&base, name, &actual, "none");
        assert!((low + 5e-5).abs() < 1e-8 && (high + 5e-5).abs() < 1e-8, "{name}: {low} {high}");
    }
    fs::remove_dir_all(base).unwrap();
}

/// The sides of a part may have vertices of their own, as at the seams of a texture, or every triangle its own.
#[test]
fn a_nominal_with_split_vertices_is_one_surface() {
    let base = start("seams");
    let (points, triangles) = block(SIZE, 4);
    fs::write(base.join("in/point.csv"), "x,y,z\n0.05,0.04,20\n0.05,0.04,0.045\n").unwrap();
    let options = obj(&[("confirm_mapping", V::Bool(true))]);
    let source = [("source", s("root:src/point.csv")), ("unit", s("mm")), ("role", s("actual")), ("options", options)];
    let actual = imported(&commit(&base, "import.cloud_ascii@1", &source));
    // Two triangles in every square and 16 squares on a side; `per` of them share vertices.
    for per in [32, 2, 1] {
        let (mut corners, mut sides) = (String::new(), String::new());
        for (n, t) in triangles.iter().enumerate() {
            for p in t.map(|v| points[v]) {
                corners += &format!("v {} {} {}\n", p[0], p[1], p[2]);
            }
            // Within a group the first of the equal vertices is used.
            let first = n / per * per;
            let at = |v: usize| {
                let k = triangles[first..=n].iter().flatten().position(|w| *w == v).unwrap();
                3 * first + k + 1
            };
            sides += &format!("f {} {} {}\n", at(t[0]), at(t[1]), at(t[2]));
        }
        fs::write(base.join(format!("in/seam{per}.obj")), corners + &sides).unwrap();
        let (_, low, high) = off_from(&base, &format!("seam{per}.obj"), &actual, "none");
        // Both lie inside the material, 0.04 mm from a side, over an edge of the block.
        assert!((low + 4e-5).abs() < 1e-8 && (high + 4e-5).abs() < 1e-8, "{per}: {low} {high}");
    }
    // A second body of its own that touches the first with a whole side takes no value away.
    let mut text = String::new();
    for x in [0., SIZE[0]] {
        text.extend(points.iter().map(|p| format!("v {} {} {}\n", p[0] + x, p[1], p[2])));
    }
    for first in [1, 1 + points.len()] {
        let side = |t: &[usize; 3]| format!("f {} {} {}\n", first + t[0], first + t[1], first + t[2]);
        text.extend(triangles.iter().map(side));
    }
    fs::write(base.join("in/two.obj"), text).unwrap();
    let (made, low, high) = off_from(&base, "two.obj", &actual, "none");
    assert!((low + 4e-5).abs() < 1e-8 && (high + 4e-5).abs() < 1e-8, "{low} {high}");
    assert!(!format!("{made:?}").contains("facing_not_checked"), "{made:?}");
    fs::remove_dir_all(base).unwrap();
}

/// What cannot be told is refused for a nominal, with the way on, and never for a scan.
#[test]
fn a_nominal_in_doubt_is_refused_until_the_caller_decides() {
    let base = start("doubt");
    let (points, right) = block(SIZE, 4);
    let gap: Vec<_> = right.iter().skip(1).map(|&[a, b, c]| [a, c, b]).collect();
    fs::write(base.join("in/gap.stl"), stl(&points, &gap)).unwrap();
    // One open triangle whose normal points against the order of its corners.
    let mut open = stl(&[[0., 0., 0.], [9., 0., 0.], [0., 9., 0.]], &[[0, 1, 2]]);
    open.splice(84..96, [0f32, 0., -1.].iter().flat_map(|x| x.to_le_bytes()));
    fs::write(base.join("in/open.stl"), open).unwrap();
    let import = |name: &str, more: &[(&'static str, V)]| {
        let args = [("source", s(&format!("root:src/{name}"))), ("unit", s("mm"))];
        call(&base, "import.mesh_stl@1", &[&args[..], more].concat())
    };
    for (name, says) in [("gap.stl", "1 of 1 shells seem to be inside out"), ("open.stl", "contradicts itself")] {
        for more in [vec![], vec![("role", s("nominal"))]] {
            let said = refusal(import(name, &more));
            assert!(said.contains(says) && said.contains("`flip`: false"), "{said}");
        }
        for more in [("role", s("actual")), ("flip", V::Bool(true)), ("flip", V::Bool(false))] {
            // Another file with the same mesh, since a file is imported once.
            let mut file = fs::read(base.join("in").join(name)).unwrap();
            file[..name.len()].copy_from_slice(name.as_bytes());
            file[20..20 + 40].copy_from_slice(format!("{more:?}{:40}", "").as_bytes()[..40].as_ref());
            fs::write(base.join("in/again.stl"), file).unwrap();
            let answer = import("again.stl", std::slice::from_ref(&more));
            assert_eq!(answer.outcome, Outcome::Committed, "{name} {more:?}: {answer:?}");
            let turned = format!("{answer:?}").contains("mesh_turned");
            assert_eq!(turned, more == ("flip", V::Bool(true)), "{name} {more:?}: {answer:?}");
        }
    }
    fs::remove_dir_all(base).unwrap();
}

fn refusal(answer: Envelope) -> String {
    assert_eq!(answer.outcome, Outcome::Failed, "{answer:?}");
    answer.error.unwrap().message
}

#[test]
fn a_file_without_a_unit_is_refused_until_the_unit_is_given() {
    let base = start("import-unit");
    let (points, triangles) = block(SIZE, 1);
    fs::write(base.join("in/part.stl"), stl(&points, &triangles)).unwrap();
    let source = ("source", s("root:src/part.stl"));
    for command in ["import.mesh_stl@1", "import.file@1"] {
        let refused = refusal(call(&base, command, std::slice::from_ref(&source)));
        assert!(refused.contains("unit_required") && refused.contains("Give it as `unit`"), "{refused}");
    }
    assert_eq!(journal_headers(&base.join("p")).len(), 0);
    // In inches the same numbers are another part.
    let inch = imported(&commit(&base, "import.file@1", &[source, ("unit", s("in"))]));
    let params = [("source", s(&inch)), ("options", obj(&[("unit", s("mm"))])), ("target", s("root:work/inch.obj"))];
    commit(&base, "export.mesh_obj@1", &params);
    assert!(fs::read_to_string(base.join("inch.obj")).unwrap().contains("2540"));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn every_mesh_format_goes_out_and_comes_back() {
    let base = start("import-formats");
    let (points, triangles) = block(SIZE, 3);
    fs::write(base.join("in/part.ply"), ply(&points, &triangles)).unwrap();
    let mm = ("unit", s("mm"));
    let out = || ("options", obj(&[("unit", s("mm"))]));
    let first = imported(&commit(&base, "import.mesh_ply@1", &[("source", s("root:src/part.ply")), mm.clone()]));
    for ext in ["stl", "ply", "obj"] {
        let file = format!("copy.{ext}");
        let target = ("target", s(&format!("root:work/{file}")));
        commit(&base, &format!("export.mesh_{ext}@1"), &[("source", s(&first)), out(), target]);
        fs::rename(base.join(&file), base.join("in").join(&file)).unwrap();
        let params = [("source", s(&format!("root:src/{file}"))), mm.clone()];
        let copy = imported(&commit(&base, &format!("import.mesh_{ext}@1"), &params));
        let compared =
            [("actual", s(&copy)), ("reference", s(&first)), ("method", s("shortest")), ("max_distance", V::Num(1e-7))];
        let compared = commit(&base, "compare.surface_actual@1", &compared);
        let V::Obj(fields) = &compared else { panic!() };
        assert_eq!(number(&fields["report"], "valid"), points.len() as f64, "{ext}: {compared:?}");
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_mesh_larger_than_one_blob_is_kept_whole_through_undo_and_reopening() {
    let base = start("import-large");
    let (points, triangles) = block(SIZE, 145);
    let bytes = stl(&points, &triangles);
    assert!(bytes.len() > 12_000_000);
    fs::write(base.join("in/large.stl"), bytes).unwrap();
    // An undo needs an earlier state.
    let (name, points) = (("name", s("before")), ("coordinates", s("0 0 0")));
    commit(&base, "geo.create_point_set@1", &[name, points, ("unit", s("mm"))]);
    let mesh = imported(&commit(&base, "import.mesh_stl@1", &[("source", s("root:src/large.stl")), ("unit", s("mm"))]));
    fs::remove_file(base.join("in/large.stl")).unwrap();
    // The event names the payload and does not hold it.
    assert!(fs::metadata(base.join("p/project.db")).unwrap().len() < 1 << 20);
    let noise = [("mesh", s(&mesh)), ("min_triangles", V::Num(10.))];
    let cleaned = commit(&base, "mesh.remove_noise@1", &noise);
    commit(&base, "journal.undo@1", &[("steps", V::Num(2.))]);
    assert_eq!(call(&base, "mesh.remove_noise@1", &noise).outcome, Outcome::Failed);
    commit(&base, "journal.redo@1", &[("steps", V::Num(2.))]);
    let params = [
        ("source", s(&output(&cleaned))),
        ("options", obj(&[("unit", s("mm"))])),
        ("target", s("root:work/clean.stl")),
    ];
    commit(&base, "export.mesh_stl@1", &params);
    assert_eq!(fs::metadata(base.join("clean.stl")).unwrap().len(), 84 + 50 * triangles.len() as u64);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn a_point_cloud_file_feeds_the_cloud_commands() {
    let base = start("import-cloud");
    let (points, _) = scan(20);
    fs::write(base.join("in/cloud.ply"), ply(&points, &[])).unwrap();
    let params = [("source", s("root:src/cloud.ply")), ("unit", s("mm"))];
    let cloud = imported(&commit(&base, "import.file@1", &params));
    let sample = commit(&base, "cloud.subsample_count@1", &[("cloud", s(&cloud)), ("target", V::Num(500.))]);
    let params = [
        ("source", s(&output(&sample))),
        ("options", obj(&[("unit", s("mm"))])),
        ("target", s("root:work/sample.ply")),
    ];
    commit(&base, "export.mesh_ply@1", &params);
    let text = String::from_utf8_lossy(&fs::read(base.join("sample.ply")).unwrap()).into_owned();
    assert!(text.contains("element vertex 500"), "{}", &text[..300.min(text.len())]);
    fs::remove_dir_all(base).unwrap();
}

/// The coordinates of a text table in millimetres, sorted.
fn table(path: &Path) -> Vec<Point> {
    let text = fs::read_to_string(path).unwrap();
    let mut lines = text.lines();
    let heads: Vec<&str> = lines.next().unwrap().split(',').collect();
    let at = |name: &str| heads.iter().position(|h| *h == name).unwrap();
    let [x, y, z] = ["x", "y", "z"].map(at);
    let mut points: Vec<Point> =
        lines.map(|l| l.split(',').collect::<Vec<_>>()).map(|f| [x, y, z].map(|k| f[k].parse().unwrap())).collect();
    points.sort_by(|a, b| a.partial_cmp(b).unwrap());
    points
}
fn cloud_fixture(base: &Path, path: &str) -> V {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cloud").join(path);
    let name = from.file_name().unwrap().to_str().unwrap().to_string();
    fs::copy(&from, base.join("in").join(&name)).unwrap();
    s(&format!("root:src/{name}"))
}
fn in_mm(source: &str, target: &str) -> [(&'static str, V); 3] {
    let target = s(&format!("root:work/{target}"));
    [("source", s(source)), ("options", obj(&[("unit", s("mm"))])), ("target", target)]
}

#[test]
fn a_table_a_scanner_file_and_a_las_file_become_clouds() {
    let base = start("import-clouds");
    // The names of the points come back out with them.
    let source = cloud_fixture(&base, "ascii/nominal_10.csv");
    let options = obj(&[("role", s("nominal")), ("map", s("label=id,x=x,y=y,z=z"))]);
    let nominal = commit(&base, "import.cloud_ascii@1", &[("source", source), ("unit", s("mm")), ("options", options)]);
    // They are what was designed. A comparison that takes them as measured would find a perfect part.
    let points = imported(&nominal);
    assert_eq!(text_at(&list(&nominal, "created")[0], &["role"]).as_deref(), Some("nominal"));
    let params = [
        ("actual", s(&points)),
        ("nominal", s(&points)),
        ("alignment", s(&points)),
        ("method", s("shortest")),
        ("max_distance", V::Num(0.001)),
        ("max_angle", V::Num(3.0)),
    ];
    for command in ["compare.surface_cad@1", "compare.surface_actual@1"] {
        let mut params = params.to_vec();
        params[1].0 = if command.contains("cad") { "nominal" } else { "reference" };
        let said = refusal(call(&base, command, &params));
        assert!(said.contains("nominal_as_actual") && said.contains("were imported as nominal"), "{command}: {said}");
    }
    commit(&base, "export.cloud_ascii@1", &in_mm(&points, "names.csv"));
    let written = fs::read_to_string(base.join("names.csv")).unwrap();
    let given = fs::read_to_string(base.join("in/nominal_10.csv")).unwrap();
    assert_eq!(written.lines().skip(1).map(|l| l.split(',').next().unwrap()).collect::<Vec<_>>(), {
        given.lines().skip(1).map(|l| l.split(',').next().unwrap()).collect::<Vec<_>>()
    });
    for (a, b) in
        table(&base.join("names.csv")).iter().flatten().zip(table(&base.join("in/nominal_10.csv")).iter().flatten())
    {
        assert!((a - b).abs() < 1e-12, "{a} {b}");
    }

    // Two scans in one file: each stands where its pose puts it.
    let scans = commit(&base, "import.file@1", &[("source", cloud_fixture(&base, "e57/read/two_scans.e57"))]);
    let ids: Vec<String> =
        list(&scans, "elements").iter().map(|v| if let V::Str(id) = v { id.clone() } else { panic!() }).collect();
    assert_eq!(ids.len(), 2);
    commit(&base, "export.cloud_ascii@1", &in_mm(&ids[1], "turned.csv"));
    let turned = table(&base.join("turned.csv"));
    assert_eq!(turned.len(), 30);
    // Written within 1 m of the scanner, which is at (1, 2, 3) m.
    let centre = [1000.0, 2000.0, 3000.0];
    assert!(turned.iter().all(|p| (0..3).all(|k| (p[k] - centre[k]).abs() <= 1000.0)), "{turned:?}");

    // Both scans go out into one file, where the points and the place of each scanner are kept.
    let both = V::Arr(ids.iter().map(|id| s(id)).collect());
    commit(&base, "export.cloud_e57@1", &[("source", both), ("target", s("root:work/both.e57"))]);
    fs::copy(base.join("both.e57"), base.join("in/both.e57")).unwrap();
    let again = commit(&base, "import.cloud_e57@1", &[("source", s("root:src/both.e57"))]);
    // The names are taken, so each gets a number.
    let numbered: Vec<String> = created(&scans, "geo.").iter().map(|name| format!("{name} 2")).collect();
    assert_eq!(created(&again, "geo."), numbered);
    let V::Str(second) = &list(&again, "elements")[1] else { panic!() };
    commit(&base, "export.cloud_ascii@1", &in_mm(second, "turned-again.csv"));
    for (a, b) in turned.iter().flatten().zip(table(&base.join("turned-again.csv")).iter().flatten()) {
        assert!((a - b).abs() < 1e-9, "{a} {b}");
    }

    // A LAS file names its unit; the cloud commands take what it holds.
    let las = commit(&base, "import.cloud_las@1", &[("source", cloud_fixture(&base, "las/cmd/small_mm.las"))]);
    let las = imported(&las);
    let sample = commit(&base, "cloud.subsample_count@1", &[("cloud", s(&las)), ("target", V::Num(400.))]);
    commit(&base, "export.cloud_ascii@1", &in_mm(&output(&sample), "sample.csv"));
    assert_eq!(table(&base.join("sample.csv")).len(), 400);
    let [source, _, target] = in_mm(&las, "copy.las");
    commit(&base, "export.cloud_las@1", &[source, target]);
    fs::rename(base.join("copy.las"), base.join("in/copy.las")).unwrap();
    commit(&base, "import.file@1", &[("source", s("root:src/copy.las"))]);
    // Compressed by LASzip itself. It does not say its unit.
    let laz = cloud_fixture(&base, "las/laz/format6.laz");
    let laz = imported(&commit(&base, "import.file@1", &[("source", laz), ("unit", s("m"))]));
    let sample = commit(&base, "cloud.subsample_count@1", &[("cloud", s(&laz)), ("target", V::Num(300.))]);
    commit(&base, "export.cloud_ascii@1", &in_mm(&output(&sample), "laz.csv"));
    assert_eq!(table(&base.join("laz.csv")).len(), 300);
    // An uncompressed file that some program named so.
    fs::copy(base.join("in/small_mm.las"), base.join("in/plain.laz")).unwrap();
    let plain = [("source", s("root:src/plain.laz"))];
    assert!(refusal(call(&base, "import.cloud_las@1", &plain)).contains("already imported"));
    let unnamed = [("source", cloud_fixture(&base, "las/cmd/no_crs.las"))];
    assert!(refusal(call(&base, "import.cloud_las@1", &unnamed)).contains("unit_required"));
    fs::remove_dir_all(base).unwrap();
}

/// More points than one chunk and more names than one blob holds, read again after a reopen.
#[test]
fn a_large_table_is_kept_whole() {
    let base = start("import-large-table");
    let mut text = String::from("name,x,y,z\n");
    for i in 0..150_000 {
        let row =
            format!("point number {i:06} of the large table with a long name,{},{},{}\n", i % 397, i % 211, i / 500);
        text += &row;
    }
    fs::write(base.join("in/large.csv"), &text).unwrap();
    let options = obj(&[("role", s("actual")), ("map", s("label=name,x=x,y=y,z=z"))]);
    let params = [("source", s("root:src/large.csv")), ("unit", s("mm")), ("options", options)];
    let cloud = imported(&commit(&base, "import.cloud_ascii@1", &params));
    assert!(fs::metadata(base.join("p/project.db")).unwrap().len() < 1 << 20);
    commit(&base, "export.cloud_ascii@1", &in_mm(&cloud, "large.csv"));
    let out = fs::read_to_string(base.join("large.csv")).unwrap();
    assert_eq!(out.lines().count(), 150_001);
    let last = out.lines().last().unwrap();
    // A name with spaces is quoted.
    assert!(last.starts_with("\"point number 149999 of the large table with a long name\","), "{last}");
    assert_eq!(table(&base.join("large.csv")).len(), 150_000);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn the_listings_name_the_formats_and_a_result_table_names_its_own_command() {
    let base = start("import-list");
    let ids = |command: &str| {
        let answer = call(&base, command, &[]);
        assert_eq!(answer.outcome, Outcome::Computed, "{answer:?}");
        let Some(V::Arr(formats)) = answer.result else { panic!() };
        formats.iter().map(|f| text_at(f, &["id"]).unwrap()).collect::<Vec<_>>()
    };
    let (read, written) = (ids("import.list_formats@1"), ids("export.list_formats@1"));
    // One list for the app and for `fid`: the formats in it are those that have a command, each with
    // the extensions of its files.
    for (domain, listed) in [("import", &read), ("export", &written)] {
        let commands = call(&base, "registry.list_commands@1", &[("domain", s(domain))]).result.unwrap();
        let commands = list(&commands, "commands").iter().map(|c| text_at(c, &["id"]).unwrap());
        let mut of_commands: Vec<String> = commands
            .map(|c| c.split_once('.').unwrap().1.replace('_', "-"))
            // No formats: a listing of files, and a score of an exchange that was read elsewhere.
            .filter(|f| !["file", "list-files", "list-formats", "score-fidelity"].contains(&f.as_str()))
            .collect();
        of_commands.sort();
        assert_eq!(listed, &of_commands, "{domain}");
        let answer = call(&base, &format!("{domain}.list_formats@1"), &[]).result.unwrap();
        let V::Arr(formats) = answer else { panic!() };
        assert!(formats.iter().all(|f| !list(f, "extensions").is_empty()), "{formats:?}");
    }
    assert!(read.iter().any(|f| f == "cloud-e57"), "{read:?}");
    for format in ["cloud-ascii", "cloud-las", "mesh-3mf", "mesh-obj", "mesh-ply", "mesh-stl"] {
        assert!(read.iter().any(|f| f == format), "{read:?}");
        assert!(written.iter().any(|f| f == format), "{written:?}");
    }
    fs::write(base.join("in/table.csv"), "a,b\n1,2\n").unwrap();
    let params = [("source", s("root:src/table.csv")), ("format", s("results-csv"))];
    assert!(refusal(call(&base, "import.file@1", &params)).contains("import.results_csv@1"));
    // A file that does not say what it is: the answer names the formats of its extension.
    fs::write(base.join("in/part.obj"), "a part\n").unwrap();
    fs::write(base.join("in/points.txt"), "1 2 3 A\n").unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf/cube_mm.3mf");
    fs::copy(from, base.join("in/cube.3mf")).unwrap();
    for (file, wanted) in [
        ("part.obj", "give the format: mesh-obj"),
        ("points.txt", "give the format: cloud-ascii"),
        ("table.csv", "give the format: cloud-ascii, or use import.results_csv@1"),
    ] {
        let answer = call(&base, "import.file@1", &[("source", s(&format!("root:src/{file}"))), ("unit", s("mm"))]);
        let said = refusal(answer);
        assert!(said.contains("format_unknown") && said.contains(wanted), "{file}: {said}");
    }
    // Text whose lines look like a format is read as that, and the answer says so.
    for (file, text, format) in [
        ("sheet.obj", "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n", "read as mesh-obj, because its lines begin with"),
        ("grid.csv", "x,y,z\n1,2,3\n4,5,6\n", "read as cloud-ascii, because its rows"),
    ] {
        fs::write(base.join("in").join(file), text).unwrap();
        let options =
            ("options", obj(&if file == "grid.csv" { vec![("confirm_mapping", V::Bool(true))] } else { vec![] }));
        let source = ("source", s(&format!("root:src/{file}")));
        let result = commit(&base, "import.file@1", &[source, ("unit", s("mm")), ("role", s("actual")), options]);
        let V::Obj(fields) = &result else { panic!() };
        let said = format!("{:?}", fields["metadata"]);
        assert!(said.contains(format), "{file}: {said}");
        assert_eq!(said.contains("x=0,y=1,z=2"), file == "grid.csv", "{said}");
    }
    // A name that the caller gives counts more than such a guess.
    let named = [("source", s("root:src/grid.csv")), ("format", s("cloud-ascii")), ("unit", s("mm"))];
    assert!(refusal(call(&base, "import.file@1", &named)).contains("role"));
    // A 3MF file says it by the names of its parts.
    commit(&base, "import.file@1", &[("source", s("root:src/cube.3mf"))]);
    fs::remove_dir_all(base).unwrap();
}

/// The blobs that the last entry of the journal keeps.
fn last_refs(base: &Path) -> Vec<V> {
    use fid_journal::Field;
    use fid_replay::run::{Span, SpanSource, StoreSpanSource};
    let count = journal_headers(&base.join("p")).len() as u64;
    let store = fid_store::Store::open(&base.join("p"), OpenMode::Read).unwrap();
    let entries = StoreSpanSource::from_store(&store).entries(&Span::new("main", count, count).unwrap()).unwrap();
    let Some(V::Arr(events)) = entries[0].payload.as_ref().unwrap().values.get(&Field::Events) else { panic!() };
    let V::Obj(event) = &events[0] else { panic!() };
    list(&event["body"], "blob_refs").to_vec()
}

/// The file of an import is in the project only when that was asked for, whatever its size.
#[test]
fn keep_source_stores_the_file_byte_for_byte() {
    use fid_io_reg::env::import::content_address;
    let base = start("import-keep");
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/qif/json/cmd/ok.json");
    // The document that is read from this file can have the same bytes, so one space is added.
    fs::write(base.join("in/data.json"), [&fs::read(from).unwrap()[..], b" "].concat()).unwrap();
    let make = |n| {
        let (points, triangles) = block(SIZE, n);
        stl(&points, &triangles)
    };
    fs::write(base.join("in/small.stl"), make(3)).unwrap();
    fs::write(base.join("in/large.stl"), make(121)).unwrap();
    let store = fid_store::cas::BlobStore::open_existing(&base.join("p/blobs")).unwrap();
    for (command, file, large) in [("import.mesh_stl@1", "small.stl", false), ("import.file@1", "large.stl", true)] {
        let bytes = fs::read(base.join("in").join(file)).unwrap();
        assert_eq!(bytes.len() > 8 << 20, large, "{file}");
        let address = content_address(&bytes).unwrap();
        let mut params = vec![("source", s(&format!("root:src/{file}"))), ("unit", s("mm"))];
        commit(&base, command, &params);
        assert!(!store.has_blob(&address).unwrap(), "{file}");
        // The same settings are refused, so this one is in another unit.
        params[1].1 = s("m");
        params.push(("keep_source", V::Bool(true)));
        commit(&base, command, &params);
        assert!(store.read_object(&address, bytes.len() as u64).unwrap() == bytes, "{file}");
        assert!(last_refs(&base).contains(&s(address.as_str())), "{file}: the entry does not hold the file");
    }
    // These files say their unit, so they cannot be imported twice.
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf/cube_mm.3mf");
    fs::copy(from, base.join("in/cube.3mf")).unwrap();
    for (command, file) in [("import.mesh_3mf@1", "cube.3mf"), ("import.qif_json@1", "data.json")] {
        let address = content_address(&fs::read(base.join("in").join(file)).unwrap()).unwrap();
        commit(&base, command, &[("source", s(&format!("root:src/{file}"))), ("keep_source", V::Bool(true))]);
        assert!(store.has_blob(&address).unwrap() && last_refs(&base).contains(&s(address.as_str())), "{file}");
    }
    fs::remove_dir_all(base).unwrap();
}

fn step_fixture(base: &Path, path: &str) -> V {
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad/step").join(path);
    let name = from.file_name().unwrap().to_str().unwrap().to_string();
    fs::copy(&from, base.join("in").join(&name)).unwrap();
    s(&format!("root:src/{name}"))
}
/// The deviations of `actual` from `nominal`, as a field and the number of points with one.
fn compare(base: &Path, actual: &str, nominal: &str, alignment: &str) -> (String, f64) {
    let params = [
        ("actual", s(actual)),
        ("nominal", s(nominal)),
        ("alignment", s(alignment)),
        ("method", s("shortest")),
        ("max_distance", V::Num(0.001)),
        ("max_angle", V::Num(3.0)),
    ];
    let compared = commit(base, "compare.surface_cad@1", &params);
    let V::Obj(fields) = &compared else { panic!() };
    (output(&compared), number(&fields["report"], "valid"))
}

/// The nominal is the exact body of a STEP file: the scan of the block is aligned, and its top is
/// 0.05 mm high.
#[test]
fn an_imported_scan_compares_with_the_exact_body_of_a_step_file() {
    let base = start("import-step");
    let made = commit(&base, "import.cad_step@1", &[("source", step_fixture(&base, "cmd/block.stp"))]);
    let count = |kind: &str| text_at(&made, &["entity_counts", kind]).unwrap();
    assert_eq!([count("cad.body"), count("cad.face"), count("cad.edge")], ["1", "6", "12"], "{made:?}");
    let nominal = imported(&made);
    let (points, triangles) = scan(10);
    fs::write(base.join("in/scan.ply"), ply(&points, &triangles)).unwrap();
    let mm = ("unit", s("mm"));
    let actual = imported(&commit(&base, "import.mesh_ply@1", &[("source", s("root:src/scan.ply")), mm]));
    let alignment = align(&base, &actual);
    let (field, valid) = compare(&base, &actual, &nominal, &alignment);
    assert_eq!(valid, points.len() as f64);
    let counts = bins(&base, &field, &[-0.0000001, 0.0000001, 0.0000499, 0.0000501]);
    assert_eq!(counts, [0., points.len() as f64 - 121., 0., 121., 0.]);
    // A body is not the measured side, and it is not a mesh to export.
    let wrong = [
        ("actual", s(&nominal)),
        ("nominal", s(&nominal)),
        ("alignment", s(&alignment)),
        ("method", s("shortest")),
        ("max_distance", V::Num(0.001)),
        ("max_angle", V::Num(3.0)),
    ];
    let refused = call(&base, "compare.surface_cad@1", &wrong);
    assert_eq!(refused.outcome, Outcome::Failed, "{refused:?}");
    let refused = call(&base, "export.mesh_ply@1", &in_mm(&nominal, "body.ply"));
    assert!(refusal(refused).contains("no mesh"));
    fs::remove_dir_all(base).unwrap();
}

/// A curved surface, and a part that its assembly puts somewhere else: the scan is in the
/// coordinates of the assembly.
#[test]
fn a_part_of_an_assembly_is_compared_where_the_assembly_has_it() {
    let base = start("import-placed");
    let source = step_fixture(&base, "cmd/placed.stp");
    let nominal = imported(&commit(&base, "import.file@1", &[("source", source)]));
    // The side of the pin, 0.03 mm too thick; the circles are turned against each other.
    let (around, along, radius) = (90usize, 9usize, 10.03);
    let mut points = Vec::new();
    let mut triangles = Vec::new();
    for i in 0..along {
        for j in 0..around {
            let a = std::f64::consts::TAU * (j as f64 + 0.5 * i as f64) / around as f64;
            points.push([5.0 + 2.0 + 4.0 * i as f64, 20.0 + radius * a.cos(), 30.0 + radius * a.sin()]);
            if i + 1 < along {
                let at = |i: usize, j: usize| i * around + j % around;
                triangles
                    .extend([[at(i, j), at(i, j + 1), at(i + 1, j)], [at(i, j + 1), at(i + 1, j + 1), at(i + 1, j)]]);
            }
        }
    }
    fs::write(base.join("in/pin.ply"), ply(&points, &triangles)).unwrap();
    let params = [("source", s("root:src/pin.ply")), ("unit", s("mm"))];
    let actual = imported(&commit(&base, "import.mesh_ply@1", &params));
    // The scan is where the assembly is: an alignment on a perfect block does not move it.
    let (still, triangles) = block(SIZE, 1);
    fs::write(base.join("in/still.stl"), stl(&still, &triangles)).unwrap();
    let params = [("source", s("root:src/still.stl")), ("unit", s("mm"))];
    let alignment = align(&base, &imported(&commit(&base, "import.mesh_stl@1", &params)));
    let (field, valid) = compare(&base, &actual, &nominal, &alignment);
    assert_eq!(valid, points.len() as f64);
    let counts = bins(&base, &field, &[0.0000299999, 0.0000300001]);
    assert_eq!(counts, [0., points.len() as f64, 0.]);
    fs::remove_dir_all(base).unwrap();
}

/// The files and what they need: a unit, a schema that is read, a body.
#[test]
fn a_step_file_is_imported_whole_or_not_at_all() {
    let base = start("import-step-files");
    let events = |base: &Path| journal_headers(&base.join("p")).len();
    let before = events(&base);
    let cube = step_fixture(&base, "brep/cube_ap242.stp");
    let mut trial = session(&base);
    let id = CommandId::parse("import.cad_step@1").unwrap();
    let job = trial.submit_dry_run(id, obj(&[("source", cube.clone())]), Duration::from_secs(60)).unwrap();
    trial.pump(&mut ());
    let tried = trial.take(job).unwrap().envelope;
    assert_eq!(tried.outcome, Outcome::DryRun, "{tried:?}");
    drop(trial);
    let refused = |path: &str| refusal(call(&base, "import.cad_step@1", &[("source", step_fixture(&base, path))]));
    assert!(refused("hdr/ap209.stp").contains("step_schema_unsupported"));
    assert!(refused("hdr/no_unit.stp").contains("unit_required"));
    assert!(refused("asm/cycle.stp").contains("step_no_body"));
    assert_eq!(events(&base), before);

    let made = commit(&base, "import.cad_step@1", &[("source", cube)]);
    assert_eq!(events(&base), before + 1);
    let said = |key: &str| text_at(&made, &["metadata", key, "text"]).unwrap();
    assert_eq!([said("sandbox"), said("isolation")], ["none", "in_process"], "{made:?}");
    // A plate that holds one bolt twice.
    let made = commit(&base, "import.cad_step@1", &[("source", step_fixture(&base, "asm/two_bolts.stp"))]);
    let count = |kind: &str| text_at(&made, &["entity_counts", kind]).unwrap();
    assert_eq!([count("cad.instance"), count("cad.part"), count("cad.body")], ["3", "2", "2"], "{made:?}");
    assert_eq!(list(&made, "elements").len(), 3);
    // A face that cannot be read is named with its number.
    let made = commit(&base, "import.cad_step@1", &[("source", step_fixture(&base, "brep/skipped_surface.stp"))]);
    assert!(list(&made, "dropped").iter().any(|d| text_at(d, &["kind"]).as_deref() == Some("cad.face")), "{made:?}");
    fs::remove_dir_all(base).unwrap();
}

/// A file that is cut off or has other bytes in it leaves the project as it was.
#[test]
fn a_broken_step_file_changes_nothing() {
    let base = start("import-step-broken");
    let events = |base: &Path| journal_headers(&base.join("p")).len();
    let before = events(&base);
    let whole = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/cad/step/brep/occt/plate_fillet.stp");
    let whole = fs::read(whole).unwrap();
    let mut wrong = whole.clone();
    for (i, b) in wrong.iter_mut().enumerate().skip(4000) {
        if i % 97 == 0 {
            *b = b')';
        }
    }
    for (name, bytes) in [("cut.stp", &whole[..whole.len() / 2]), ("wrong.stp", &wrong[..])] {
        fs::write(base.join("in").join(name), bytes).unwrap();
        let answer = call(&base, "import.cad_step@1", &[("source", s(&format!("root:src/{name}")))]);
        assert_eq!(answer.outcome, Outcome::Failed, "{name}: {answer:?}");
        let why = refusal(answer);
        assert!(why.contains("malformed") || why.contains("truncated"), "{name}: {why}");
    }
    assert_eq!(events(&base), before);
    fs::remove_dir_all(base).unwrap();
}

/// The top of this block cannot be read. A comparison would find the nearest side instead and call
/// the point valid, so every command that needs the shape refuses the body.
#[test]
fn a_body_without_one_of_its_faces_is_not_a_nominal() {
    let base = start("import-incomplete");
    let source = step_fixture(&base, "brep/skipped_surface.stp");
    let made = commit(&base, "import.cad_step@1", &[("source", source)]);
    let warned = |code: &str| list(&made, "warnings").iter().any(|w| text_at(w, &["code"]).as_deref() == Some(code));
    assert!(warned("body_incomplete"), "{made:?}");
    let nominal = imported(&made);
    let (points, triangles) = scan(4);
    fs::write(base.join("in/scan.ply"), ply(&points, &triangles)).unwrap();
    let params = [("source", s("root:src/scan.ply")), ("unit", s("mm"))];
    let actual = imported(&commit(&base, "import.mesh_ply@1", &params));
    let alignment = align(&base, &actual);
    let before = journal_headers(&base.join("p")).len();
    let params = [
        ("actual", s(&actual)),
        ("nominal", s(&nominal)),
        ("alignment", s(&alignment)),
        ("method", s("shortest")),
        ("max_distance", V::Num(0.001)),
        ("max_angle", V::Num(3.0)),
    ];
    let refused = refusal(call(&base, "compare.surface_cad@1", &params));
    assert!(refused.contains("cad_body_incomplete") && refused.contains("1 face"), "{refused}");
    assert_eq!(journal_headers(&base.join("p")).len(), before);
    fs::remove_dir_all(base).unwrap();
}

/// No closest point can be found on one face of this body, whose surface has a crease inside. The import
/// names the face and offers no comparison, and one that is tried is refused.
#[test]
fn a_face_that_cannot_be_compared_with_is_named_and_never_compared_with() {
    let base = start("import-undecided");
    let made = commit(&base, "import.cad_step@1", &[("source", step_fixture(&base, "brep/occt/revolve.stp"))]);
    let named = |w: &&V| text_at(w, &["code"]).as_deref() == Some("face_not_comparable");
    assert_eq!(list(&made, "warnings").iter().filter(named).count(), 1, "{made:?}");
    let V::Obj(body) = &list(&made, "created")[0] else { panic!("{made:?}") };
    assert_eq!(body.get("comparable"), Some(&V::Bool(false)));
    let nominal = imported(&made);
    // Two small squares on opposite sides of the body.
    let mut points: Vec<Point> = Vec::new();
    let mut triangles: Vec<[usize; 3]> = Vec::new();
    for x in [25.0, -25.0] {
        let a = points.len();
        points.extend([[x, -1.0, -1.0], [x, 1.0, -1.0], [x, 1.0, 1.0], [x, -1.0, 1.0]]);
        triangles.extend([[a, a + 1, a + 2], [a, a + 2, a + 3]]);
    }
    fs::write(base.join("in/sides.ply"), ply(&points, &triangles)).unwrap();
    let mm = ("unit", s("mm"));
    let actual = imported(&commit(&base, "import.mesh_ply@1", &[("source", s("root:src/sides.ply")), mm.clone()]));
    let (still, triangles) = block(SIZE, 1);
    fs::write(base.join("in/still.stl"), stl(&still, &triangles)).unwrap();
    let still = commit(&base, "import.mesh_stl@1", &[("source", s("root:src/still.stl")), mm]);
    let alignment = align(&base, &imported(&still));
    let params = [
        ("actual", s(&actual)),
        ("nominal", s(&nominal)),
        ("alignment", s(&alignment)),
        ("method", s("shortest")),
        ("max_distance", V::Num(0.05)),
        ("max_angle", V::Num(90.0)),
    ];
    let answer = call(&base, "compare.surface_cad@1", &params);
    assert_eq!(answer.outcome, Outcome::Failed, "{answer:?}");
    fs::remove_dir_all(base).unwrap();
}

/// A file that came in with a wrong unit comes in again with the right one, beside the first, and the
/// answer says so. With the settings of either it is refused, and the refusal says how to go on.
#[test]
fn a_second_import_of_a_file_says_how_to_go_on() {
    let base = start("import-again");
    let (points, triangles) = block(SIZE, 1);
    fs::write(base.join("in/part.stl"), stl(&points, &triangles)).unwrap();
    // The first entry of a journal cannot be undone.
    commit(&base, "project.create_group@1", &[("name", s("parts"))]);
    let with = |unit: &str| [("source", s("root:src/part.stl")), ("unit", s(unit))];
    let wrong = imported(&commit(&base, "import.mesh_stl@1", &with("in")));
    let again = commit(&base, "import.mesh_stl@1", &with("mm"));
    let right = imported(&again);
    assert_ne!(wrong, right);
    assert_eq!(created(&again, "geo."), ["part 2"]);
    let warnings = format!("{:?}", list(&again, "warnings"));
    for part in ["imported_again", "in the project already", &wrong, "part", "second one", "undo"] {
        assert!(warnings.contains(part), "{part}: {warnings}");
    }
    for (unit, name) in [("in", "\"part\""), ("mm", "\"part 2\"")] {
        let refused = refusal(call(&base, "import.mesh_stl@1", &with(unit)));
        for part in ["id_collision", "already", name, "With another unit", "stage"] {
            assert!(refused.contains(part), "{part}: {refused}");
        }
    }
    // Both can be undone and done again.
    let mut undone = session(&base);
    for _ in 0..2 {
        let answer = send(&mut undone, "journal.undo@1", obj(&[]));
        assert_eq!(answer.outcome, Outcome::Committed, "{answer:?}");
    }
    drop(undone);
    let alone = commit(&base, "import.mesh_stl@1", &with("mm"));
    assert!(list(&alone, "warnings").is_empty(), "{alone:?}");
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io/mesh/tmf/cube_mm.3mf");
    fs::copy(package, base.join("in/cube.3mf")).unwrap();
    let source = [("source", s("root:src/cube.3mf"))];
    let cube = imported(&commit(&base, "import.mesh_3mf@1", &source));
    let refused = refusal(call(&base, "import.mesh_3mf@1", &source));
    for part in ["id_collision", "already", &cube, "stage"] {
        assert!(refused.contains(part), "{part}: {refused}");
    }
    fs::remove_dir_all(base).unwrap();
}

/// An alignment stays on the scan it was made on, whatever stage is active later.
#[test]
fn an_alignment_keeps_its_scan_when_another_stage_is_active() {
    let base = start("import-stages");
    let made =
        |command: &str, field: &str, params: &[(&str, V)]| text_at(&commit(&base, command, params), &[field]).unwrap();
    let part = made("project.create_part@1", "part", &[("label", s("Bracket"))]);
    let revision = made("project.create_revision@1", "revision", &[("part", s(&part)), ("label", s("A"))]);
    let plan = made("project.create_plan@1", "plan", &[("revision", s(&revision))]);
    let run = made("project.create_run@1", "run", &[("plan", s(&plan)), ("revision", s(&revision))]);
    let stage = |label: &str| made("project.add_stage@1", "stage", &[("run", s(&run)), ("label", s(label))]);
    let (first, second) = (stage("a"), stage("b"));
    let activate = |id: &str| commit(&base, "project.set_active_stage@1", &[("stage", s(id))]);
    let mm = ("unit", s("mm"));
    let step = step_fixture(&base, "cmd/block.stp");
    let (points, triangles) = scan(4);
    fs::write(base.join("in/scan.ply"), ply(&points, &triangles)).unwrap();
    let other: Vec<Point> = points.iter().map(|p| [p[0] + 2.0, p[1], p[2]]).collect();
    fs::write(base.join("in/other.ply"), ply(&other, &triangles)).unwrap();
    let import = |file: &str| {
        let source = ("source", s(&format!("root:src/{file}")));
        imported(&commit(&base, "import.mesh_ply@1", &[source, mm.clone()]))
    };

    activate(&first);
    let nominal = imported(&commit(&base, "import.cad_step@1", &[("source", step)]));
    let actual = import("scan.ply");
    let alignment = align(&base, &actual);
    activate(&second);
    // The same file in another stage is another element.
    let again = import("scan.ply");
    assert_ne!(again, actual);
    align(&base, &import("other.ply"));
    // The scan of the first stage is not in this one, although an alignment has used it before.
    let refused = refusal(call(&base, "align.run_rps_vector@1", &six_points(&actual)));
    assert!(refused.contains("active stage"), "{refused}");
    let params = [
        ("actual", s(&actual)),
        ("nominal", s(&nominal)),
        ("alignment", s(&alignment)),
        ("method", s("shortest")),
        ("max_distance", V::Num(0.001)),
        ("max_angle", V::Num(3.0)),
    ];
    assert!(refusal(call(&base, "compare.surface_cad@1", &params)).contains("active stage"));
    activate(&first);
    let (field, valid) = compare(&base, &actual, &nominal, &alignment);
    assert_eq!(valid, points.len() as f64);
    let counts = bins(&base, &field, &[-0.0000001, 0.0000001, 0.0000499, 0.0000501]);
    assert_eq!(counts, [0., points.len() as f64 - 25., 0., 25., 0.]);
    fs::remove_dir_all(base).unwrap();
}

/// A file that is in the way stays as it is, unless the caller says `overwrite`.
#[test]
fn an_export_replaces_a_file_only_when_asked() {
    let base = start("export-over");
    let (points, triangles) = block(SIZE, 1);
    fs::write(base.join("in/part.stl"), stl(&points, &triangles)).unwrap();
    let id = imported(&commit(&base, "import.mesh_stl@1", &[("source", s("root:src/part.stl")), ("unit", s("mm"))]));
    let there = base.join("mine.obj");
    fs::write(&there, "my own notes\n").unwrap();
    let refused = refusal(call(&base, "export.mesh_obj@1", &in_mm(&id, "mine.obj")));
    assert!(refused.contains("already exists") && refused.contains("another name"), "{refused}");
    assert!(refused.contains("overwrite"), "{refused}");
    assert_eq!(fs::read_to_string(&there).unwrap(), "my own notes\n");
    let over = [in_mm(&id, "mine.obj").to_vec(), vec![("overwrite", V::Bool(true))]].concat();
    commit(&base, "export.mesh_obj@1", &over);
    assert!(fs::read_to_string(&there).unwrap().contains("\nv "));
    commit(&base, "export.mesh_obj@1", &in_mm(&id, "new.obj"));
    let left = fs::read_dir(&base).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap());
    assert!(!left.into_iter().any(|n| n.contains("tmp") || n.contains("part")), "a temporary file is left");
    fs::remove_dir_all(base).unwrap();
}

/// STL, PLY, OBJ and a table of points hold no unit, and other programs take their numbers as millimetres:
/// so they are written, and the answer says so, for a person too.
#[test]
fn an_export_without_a_unit_is_in_millimetres_and_says_so() {
    let base = start("export-unit");
    let (points, triangles) = block(SIZE, 1);
    fs::write(base.join("in/part.stl"), stl(&points, &triangles)).unwrap();
    let id = imported(&commit(&base, "import.mesh_stl@1", &[("source", s("root:src/part.stl")), ("unit", s("mm"))]));
    let said = "written in millimetres; the format does not say its unit";
    for format in ["stl", "obj", "ply"] {
        let target = |name: &str| s(&format!("root:work/{name}.{format}"));
        let command = format!("export.mesh_{format}@1");
        let written = commit(&base, &command, &[("source", s(&id)), ("target", target("plain"))]);
        assert_eq!(list(&written, "notes"), [s(said)], "{format}");
        assert!(!format!("{written:?}").contains("unit_assumed"), "{format}: {written:?}");
        let unit = ("options", obj(&[("unit", s("mm"))]));
        commit(&base, &command, &[("source", s(&id)), ("target", target("chosen")), unit]);
        let read = |name: &str| fs::read(base.join(format!("{name}.{format}"))).unwrap();
        assert!(read("plain") == read("chosen"), "{format}");
        let unit = ("options", obj(&[("unit", s("in"))]));
        let inches = commit(&base, &command, &[("source", s(&id)), ("target", target("inches")), unit]);
        assert_eq!(list(&inches, "notes"), [s(&said.replace("millimetres", "inches"))], "{format}");
        assert!(read("plain") != read("inches"), "{format}");
    }
    fs::remove_dir_all(base).unwrap();
}

/// An element is called what the file calls it, or else after the file. Its ID does not depend on that.
/// An import says how large each element is, for a person in the unit of the file.
#[test]
fn an_import_says_how_large_an_element_is() {
    let base = start("import-sizes");
    let (points, triangles) = block(SIZE, 1);
    fs::write(base.join("in/part.stl"), stl(&points, &triangles)).unwrap();
    fs::write(base.join("in/part.ply"), ply(&points, &triangles)).unwrap();
    fs::write(base.join("in/part.obj"), "v 1 0 0\nv 3 0 0\nv 1 4 0\nf 1 2 3\n").unwrap();
    let block_step = step_fixture(&base, "cmd/block.stp");
    let size = |command: &str, params: &[(&str, V)]| -> String {
        let made = commit(&base, command, params);
        let item = &list(&made, "created")[0];
        let of = ["points", "triangles", "faces"].into_iter().find(|k| text_at(item, &[k]).is_some()).unwrap();
        let get = |key: &str| text_at(item, &[key]).unwrap();
        // In nanometres.
        let extent = list(item, "extent").iter().map(|v| match v {
            V::Num(x) => (x * 1e9).round(),
            V::Str(x) => (x.parse::<f64>().unwrap() * 1e9).round(),
            _ => panic!("{v:?}"),
        });
        format!("{} {of}, {}, {}, {:?}", get(of), get("extent_text"), get("role"), extent.collect::<Vec<f64>>())
    };
    let file = |name: &str, unit: &str| [("source", s(&format!("root:src/{name}"))), ("unit", s(unit))];
    let n = triangles.len();
    let stl = size("import.mesh_stl@1", &file("part.stl", "mm"));
    assert_eq!(stl, format!("{n} triangles, 100 x 60 x 40 mm, not_stated, [100000000.0, 60000000.0, 40000000.0]"));
    let ply = size("import.mesh_ply@1", &file("part.ply", "in"));
    assert_eq!(ply, format!("{n} triangles, 100 x 60 x 40 in, not_stated, [2540000000.0, 1524000000.0, 1016000000.0]"));
    let obj_file = size("import.mesh_obj@1", &file("part.obj", "cm"));
    assert_eq!(obj_file, "1 triangles, 2 x 4 x 0 cm, not_stated, [20000000.0, 40000000.0, 0.0]");
    let step = size("import.cad_step@1", &[("source", block_step)]);
    assert_eq!(step, "6 faces, 100 x 60 x 40 mm, nominal, [100000000.0, 60000000.0, 40000000.0]");
    fs::write(base.join("in/points.csv"), "x,y,z\n1,2,3\n5,2,1\n2,2,8\n").unwrap();
    let options = obj(&[("role", s("actual")), ("map", s("x=x,y=y,z=z"))]);
    let [source, unit] = file("points.csv", "mm");
    let cloud = size("import.cloud_ascii@1", &[source, unit, ("options", options)]);
    assert_eq!(cloud, "3 points, 4 x 0 x 7 mm, actual, [4000000.0, 0.0, 7000000.0]");
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn imported_elements_have_readable_names() {
    let base = start("import-names");
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/io");
    let (points, triangles) = block(SIZE, 1);
    fs::write(base.join("in/housing.stl"), stl(&points, &triangles)).unwrap();
    fs::write(base.join("in/housing.ply"), ply(&points, &triangles)).unwrap();
    fs::write(base.join("in/plain.obj"), "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n").unwrap();
    fs::write(base.join("in/named.obj"), "o Cover\nv 0 0 0\nv 1 0 0\nv 0 2 0\nf 1 2 3\n").unwrap();
    let solid = "solid Left rib\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 3 0\nendloop\nendfacet\nendsolid\n";
    fs::write(base.join("in/rib.stl"), solid).unwrap();
    for (from, to) in [
        ("mesh/tmf/names.3mf", "parts.3mf"),
        ("mesh/tmf/names_taken.3mf", "taken.3mf"),
        ("mesh/tmf/two_items_transformed.3mf", "pair.3mf"),
        ("cloud/las/cmd/small_mm.las", "hall.las"),
        ("cloud/e57/read/two_scans.e57", "two.e57"),
    ] {
        fs::copy(fixtures.join(from), base.join("in").join(to)).unwrap();
    }
    // A CAD file whose product and solid have no name, and one where they have.
    let cube = fs::read_to_string(fixtures.join("cad/step/brep/hand/cube_ap242.stp")).unwrap();
    let nameless = cube.replace("'cube 20'", "''").replace("'cube'", "''");
    assert_ne!(nameless, cube);
    fs::write(base.join("in/lid.STEP"), nameless).unwrap();
    fs::write(base.join("in/cube.stp"), cube).unwrap();
    let mm = ("unit", s("mm"));
    let names = |command: &str, file: &str, unit: bool| -> Vec<String> {
        let mut params = vec![("source", s(&format!("root:src/{file}")))];
        params.extend(unit.then(|| mm.clone()));
        let made = commit(&base, command, &params);
        let listed = call(&base, "project.list_elements@1", &[]).result.unwrap();
        let name = |id: &V| {
            let V::Str(id) = id else { panic!("{id:?}") };
            let row = list(&listed, "elements").iter().find(|e| text_at(e, &["id"]).as_ref() == Some(id)).unwrap();
            text_at(row, &["name"]).or_else(|| text_at(row, &["name", "text"])).unwrap()
        };
        let names: Vec<String> = list(&made, "elements").iter().map(name).collect();
        assert_eq!(created(&made, "geo."), names);
        names
    };
    assert_eq!(names("import.mesh_stl@1", "housing.stl", true), ["housing"]);
    assert_eq!(names("import.mesh_stl@1", "rib.stl", true), ["Left rib"]);
    assert_eq!(names("import.mesh_ply@1", "housing.ply", true), ["housing 2"]);
    assert_eq!(names("import.mesh_obj@1", "plain.obj", true), ["plain"]);
    assert_eq!(names("import.mesh_obj@1", "named.obj", true), ["Cover"]);
    assert_eq!(names("import.mesh_3mf@1", "parts.3mf", false), ["parts", "Bolt M8 1", "Bolt M8 2", "Bracket"]);
    // A number is not given when another object is called that already.
    assert_eq!(names("import.mesh_3mf@1", "taken.3mf", false), ["Bolt 2", "Bolt 3", "Bolt 1"]);
    assert_eq!(names("import.mesh_3mf@1", "pair.3mf", false), ["pair 1", "pair 2"]);
    assert_eq!(names("import.cloud_las@1", "hall.las", false), ["hall"]);
    let scans = names("import.cloud_e57@1", "two.e57", false);
    assert!(scans.len() == 2 && scans[0] != scans[1] && scans.iter().all(|n| !n.is_empty()), "{scans:?}");
    assert_eq!(names("import.cad_step@1", "lid.STEP", false), ["lid"]);
    assert_eq!(names("import.cad_step@1", "cube.stp", false), ["cube 20"]);
    // Another scan under a name that is taken gets a number.
    let (points, triangles) = block([100.0, 60.0, 41.0], 1);
    fs::create_dir(base.join("in/again")).unwrap();
    fs::write(base.join("in/again/housing.stl"), stl(&points, &triangles)).unwrap();
    assert_eq!(names("import.mesh_stl@1", "again/housing.stl", true), ["housing 3"]);
    // Every element says which file it came from, in the list and alone, and never from which folder.
    let listed = call(&base, "project.list_elements@1", &[]).result.unwrap();
    let from = |name: &str| {
        let row = list(&listed, "elements").iter().find(|e| text_at(e, &["name", "text"]).as_deref() == Some(name));
        let file = text_at(row.unwrap(), &["source_file", "text"]).unwrap();
        let id = text_at(row.unwrap(), &["id"]).unwrap();
        let alone = call(&base, "project.describe_element@1", &[("id", s(&id))]).result.unwrap();
        assert_eq!(text_at(&alone, &["source_file", "text"]).as_ref(), Some(&file));
        file
    };
    for (name, file) in
        [("housing", "housing.stl"), ("housing 3", "housing.stl"), ("Cover", "named.obj"), ("lid", "lid.STEP")]
    {
        assert_eq!(from(name), file, "{name}");
    }
    // The caller can say how the element is called, for each kind of import.
    fs::copy(fixtures.join("mesh/tmf/cube_mm.3mf"), base.join("in/cube.3mf")).unwrap();
    let new = |command: &str, field: &str, params: &[(&str, V)]| -> String {
        text_at(&commit(&base, command, params), &[field]).unwrap()
    };
    let part = new("project.create_part@1", "part", &[("label", s("Bracket"))]);
    let revision = new("project.create_revision@1", "revision", &[("part", s(&part)), ("label", s("A"))]);
    let plan = new("project.create_plan@1", "plan", &[("revision", s(&revision))]);
    let run = new("project.create_run@1", "run", &[("plan", s(&plan)), ("revision", s(&revision))]);
    for (command, file, more) in [
        ("import.mesh_ply@1", "housing.ply", true),
        ("import.cad_step@1", "cube.stp", false),
        ("import.mesh_3mf@1", "cube.3mf", false),
        ("import.file@1", "hall.las", false),
    ] {
        let stage = new("project.add_stage@1", "stage", &[("run", s(&run)), ("label", s(file))]);
        let mut params = vec![("source", s(&format!("root:src/{file}"))), ("name", s("Neu")), ("stage", s(&stage))];
        params.extend(more.then(|| mm.clone()));
        let made = created(&commit(&base, command, &params), "geo.");
        assert!(made.len() == 1 && made[0].starts_with("Neu"), "{command}: {made:?}");
    }
    fs::remove_dir_all(base).unwrap();
}

/// A unit in a comment is not enough to go by, and one that is not the caller's is shown. A file that the
/// project wrote itself is known, and another unit for it is refused.
#[test]
fn a_unit_that_the_file_says_in_words_is_not_passed_over() {
    let base = start("import-unit-text");
    let head = "ply\nformat ascii 1.0\ncomment units mm\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\n";
    let body = "element face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n1 0 0\n0 1 0\n3 0 1 2\n";
    fs::write(base.join("in/a.ply"), format!("{head}{body}")).unwrap();
    let flat = "v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
    fs::write(base.join("in/b.obj"), format!("# made by hand\n# units: inches\n{flat}")).unwrap();
    let facet =
        "facet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 3 0\nendloop\nendfacet\nendsolid\n";
    fs::write(base.join("in/c.stl"), format!("solid part units=mm\n{facet}")).unwrap();
    fs::write(base.join("in/d.csv"), "# coordinates in cm\nx,y,z\n0,0,0\n1,0,0\n").unwrap();
    for (command, file, right, wrong, words) in [
        ("import.mesh_ply@1", "a.ply", "mm", "in", "units mm"),
        ("import.mesh_obj@1", "b.obj", "in", "mm", "units: inches"),
        ("import.mesh_stl@1", "c.stl", "mm", "m", "units=mm"),
        ("import.cloud_ascii@1", "d.csv", "cm", "mm", "coordinates in cm"),
    ] {
        let with = |unit: &str| {
            let mut params =
                vec![("source", s(&format!("root:src/{file}"))), ("unit", s(unit)), ("dry_run", V::Bool(true))];
            if file == "d.csv" {
                params.push(("options", obj(&[("role", s("actual")), ("map", s("x=x,y=y,z=z"))])));
            }
            format!("{:?}", call(&base, command, &params).result.unwrap())
        };
        assert!(!with(right).contains("unit_text_differs"), "{file}");
        let said = with(wrong);
        assert!(said.contains("unit_text_differs") && said.contains(words), "{file}: {said}");
        if file != "d.csv" {
            let said = refusal(call(&base, command, &[("source", s(&format!("root:src/{file}")))]));
            assert!(said.contains(words) && said.contains(&format!("`{right}`")), "{file}: {said}");
        }
    }
    let mesh = imported(&commit(&base, "import.mesh_ply@1", &[("source", s("root:src/a.ply")), ("unit", s("mm"))]));
    let to = [("source", s(&mesh)), ("target", s("root:work/out.stl")), ("options", obj(&[("unit", s("mm"))]))];
    commit(&base, "export.mesh_stl@1", &to);
    fs::rename(base.join("out.stl"), base.join("in/out.stl")).unwrap();
    let back = |unit: &str| [("source", s("root:src/out.stl")), ("unit", s(unit))];
    let said = refusal(call(&base, "import.mesh_stl@1", &back("in")));
    assert!(said.contains("unit_conflict") && said.contains("in mm and not in in"), "{said}");
    commit(&base, "import.mesh_stl@1", &back("mm"));
    fs::remove_dir_all(base).unwrap();
}

/// What is most likely a mistake is said, and a refusal says what to do.
#[test]
fn a_doubtful_file_or_unit_is_answered_in_words() {
    let base = start("import-doubt");
    fs::write(base.join("in/none.stl"), [vec![b' '; 80], vec![0; 4]].concat()).unwrap();
    fs::write(base.join("in/far.obj"), "v 0 0 0\nv 1e30 0 0\nv 0 1e30 0\nf 1 2 3\n").unwrap();
    fs::write(base.join("in/table.csv"), "x,y,z\n0,0,0\n1,0,0\n").unwrap();
    fs::copy("../../fixtures/io/mesh/tmf/cube_mm.3mf", base.join("in/cube.3mf")).unwrap();
    fs::copy("../../fixtures/io/mesh/tmf/zip64.3mf", base.join("in/zip64.3mf")).unwrap();
    let of = |file: &str, unit: &str| [("source", s(&format!("root:src/{file}"))), ("unit", s(unit))];
    let said = format!("{:?}", commit(&base, "import.mesh_stl@1", &of("none.stl", "mm")));
    assert!(said.contains("element_empty") && said.contains("has nothing in it"), "{said}");
    let said = format!("{:?}", commit(&base, "import.mesh_obj@1", &of("far.obj", "mm")));
    assert!(said.contains("size_unlikely") && said.contains("1.0e27 m long"), "{said}");
    let said = refusal(call(&base, "import.mesh_obj@1", &of("far.obj", "inch")));
    assert!(said.contains("\"in\"") && said.contains("\"mm\""), "{said}");
    let said = refusal(call(&base, "import.mesh_3mf@1", &of("cube.3mf", "in")));
    assert!(said.contains("unit_conflict: leave the unit out: the file says that it is in `mm`"), "{said}");
    let said = refusal(call(&base, "import.cloud_ascii@1", &of("table.csv", "mm")));
    assert!(said.contains("role"), "{said}");
    let mut table = of("table.csv", "mm").to_vec();
    table.push(("role", s("actual")));
    let said = refusal(call(&base, "import.cloud_ascii@1", &table));
    assert!(said.contains("nothing was imported yet") && said.contains("confirm_mapping"), "{said}");
    commit(&base, "import.mesh_3mf@1", &[("source", s("root:src/zip64.3mf"))]);
    fs::remove_dir_all(base).unwrap();
}

/// A dry run is the same request whether the surface asks for it or the parameters do. It answers with the
/// report, and leaves the project, the store and the folder of an export as they are.
#[test]
fn a_dry_run_answers_with_the_report_and_changes_nothing() {
    let base = start("dry-answer");
    let (points, triangles) = block([30.0, 20.0, 10.0], 4);
    fs::write(base.join("in/a.stl"), stl(&points, &triangles)).unwrap();
    let kept = ("keep_source", V::Bool(true));
    let import = |more: &[(&'static str, V)]| {
        let mut params = vec![("source", s("root:src/a.stl")), ("unit", s("mm"))];
        params.extend_from_slice(more);
        params
    };
    let mesh = imported(&commit(&base, "import.mesh_stl@1", &import(&[("name", s("first"))])));
    let out = |more: &[(&'static str, V)]| {
        let mut params = vec![("source", s(&mesh)), ("target", s("root:work/out.stl"))];
        params.extend_from_slice(more);
        params
    };
    let files = || {
        let mut all = Vec::new();
        let mut open = vec![base.clone()];
        while let Some(dir) = open.pop() {
            for e in fs::read_dir(dir).unwrap().map(|e| e.unwrap()) {
                match e.file_type().unwrap().is_dir() {
                    true => open.push(e.path()),
                    // The lock says who has the project open.
                    false if !e.file_name().to_string_lossy().contains("lock") => {
                        all.push((e.path(), fs::read(e.path()).unwrap()))
                    }
                    false => {}
                }
            }
        }
        all.sort();
        all
    };
    // The index of a project is touched when it is opened, whatever is then asked. All else stays.
    let (before, entries) = (files(), journal_headers(&base.join("p")).len());
    let changed = || {
        let now = files();
        assert_eq!(now.len(), before.len());
        now.into_iter().filter(|f| !before.contains(f)).map(|(path, _)| path).collect::<Vec<_>>()
    };
    assert_eq!(call(&base, "project.list_elements@1", &[]).outcome, Outcome::Computed);
    let by_opening = changed();
    let role = ("role", s("nominal"));
    for (command, plain) in [
        ("import.mesh_stl@1", import(&[role.clone(), kept.clone()])),
        ("import.file@1", import(&[role, kept])),
        ("export.mesh_stl@1", out(&[])),
    ] {
        let mut asked = plain.clone();
        asked.push(("dry_run", V::Bool(true)));
        let by_params = call(&base, command, &asked);
        let id = CommandId::parse(command).unwrap();
        let mut trial = session(&base);
        let job = trial.submit_dry_run(id, obj(&plain), Duration::from_secs(60)).unwrap();
        trial.pump(&mut ());
        let by_surface = trial.take(job).unwrap().envelope;
        for answer in [by_params, by_surface] {
            assert_eq!(answer.outcome, Outcome::DryRun, "{command}: {answer:?}");
            assert!(answer.journal_entry_hash.is_none());
            let V::Obj(result) = answer.result.unwrap() else { panic!() };
            assert!(number(&result["answer"], "warnings_total") >= 0.0, "{command}");
        }
        assert_eq!(changed(), by_opening, "{command}");
        assert_eq!(journal_headers(&base.join("p")).len(), entries, "{command}");
    }
    fs::remove_dir_all(base).unwrap();
}

/// Files that were cut off, changed or written with a decimal comma: the refusal names what is wrong and what
/// to do, with the code once, also when only the ending says what the file is.
#[test]
fn a_damaged_file_says_what_to_do() {
    let base = start("damaged");
    let (points, triangles) = block([30.0, 20.0, 10.0], 1);
    let good = stl(&points, &triangles);
    let mut counted = good.clone();
    counted[80] += 1;
    let text =
        "solid a\nfacet normal 0 0 1\nouter loop\nvertex 0,5 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\n\
                endsolid\n";
    for (file, bytes, holds) in [
        ("cut.stl", good[..good.len() - 20].to_vec(), "cut off when it was saved or copied"),
        ("empty.stl", vec![], "the file is empty"),
        ("counted.stl", counted, "cut off when it was saved or copied"),
        ("longer.stl", [&good[..], b"xy"].concat(), "as long as the number of triangles in it says"),
        ("comma.stl", text.into(), "decimal point"),
        ("comma.obj", b"v 0,5 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n".to_vec(), "decimal point"),
        ("far.obj", b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 9\n".to_vec(), "names a point that is not in the file"),
        ("cut.3mf", b"PK\x03\x04 and then nothing".to_vec(), "the end of the file is missing"),
    ] {
        fs::write(base.join("in").join(file), bytes).unwrap();
        let params = [("source", s(&format!("root:src/{file}"))), ("unit", s("mm"))];
        let own = format!("import.mesh_{}@1", file.rsplit('.').next().unwrap());
        for command in ["import.file@1", &own] {
            let said = refusal(call(&base, command, &params));
            assert!(said.contains(holds) && said.contains("xport"), "{command} {file}: {said}");
            assert_eq!(said.matches("malformed").count() + said.matches("truncated_file").count(), 1, "{file}: {said}");
        }
    }
    fs::remove_dir_all(base).unwrap();
}
