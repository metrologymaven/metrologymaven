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
use std::fs;
use std::path::{Path, PathBuf};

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

/// 3-2-1 on the bottom, front and left side of the block, measured on the scan `mesh`.
fn align(base: &Path, mesh: &str) -> String {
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
    let params = [("unit", s("mm")), ("threshold", V::Num(1e-7)), ("max_iterations", V::Num(50.)), ("points", points)];
    let made = commit(base, "align.run_rps_vector@1", &params);
    assert_eq!(text_at(&made, &["status"]).as_deref(), Some("converged"), "{made:?}");
    text_at(&made, &["id"]).unwrap()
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
        assert!(refusal(call(&base, command, std::slice::from_ref(&source))).contains("unit_required"));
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
    for format in ["mesh-3mf", "mesh-obj", "mesh-ply", "mesh-stl"] {
        assert!(read.iter().any(|f| f == format), "{read:?}");
        assert!(written.iter().any(|f| f == format), "{written:?}");
    }
    fs::write(base.join("in/table.csv"), "a,b\n1,2\n").unwrap();
    let params = [("source", s("root:src/table.csv")), ("format", s("results-csv"))];
    assert!(refusal(call(&base, "import.file@1", &params)).contains("import.results_csv@1"));
    fs::remove_dir_all(base).unwrap();
}
