//! A scan of more than 300,000 triangles through the built program: it is imported, compared, copied with
//! its project and exported. What is damaged in the store is said, and closes nothing else.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;
mod computer;

use computer::*;
use fid_canon::CValue as V;
use fid_geo_types::{FrameRef, Mesh};
use fid_io_mesh::builder::{BuiltMesh, MeshImportCounts, SourcePrecision};
use fid_io_mesh::tmf;
use fid_io_reg::{Budget, Principal};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const PROJECT: Option<&str> = Some("root:work/large");

/// A square plate of 100 mm with n x n points.
fn plate(n: u64, z: impl Fn(u64) -> f64) -> Vec<u8> {
    let step = 0.1 / (n - 1) as f64;
    let points: Vec<_> = (0..n * n).map(|i| [(i % n) as f64 * step, (i / n) as f64 * step, z(i)]).collect();
    let cell = |k: u64| {
        let a = k / (n - 1) * n + k % (n - 1);
        [[a, a + 1, a + n + 1], [a, a + n + 1, a + n]]
    };
    let triangles: Vec<_> = (0..(n - 1) * (n - 1)).flat_map(cell).collect();
    let mesh = Mesh::from_points(FrameRef::from_bytes([1; 16]), &points, &triangles).unwrap();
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

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()) {
        if entry.is_dir() {
            files(&entry, out);
        } else {
            out.push(entry);
        }
    }
}

#[test]
fn a_large_scan_comes_in_and_goes_out_again() {
    let pc = Computer::new("large-mesh");
    let (work, scans) = (pc.base.join("work"), pc.base.join("in"));
    pc.approve(&[("work", "export", &work), ("scans", "import", &scans)]);
    std::fs::write(scans.join("nominal.3mf"), plate(2, |_| 0.)).unwrap();
    std::fs::write(scans.join("scan.3mf"), plate(420, |i| (i * 7 % 13) as f64 * 1e-6)).unwrap();
    pc.done(None, &["project", "create-project", "--target", "root:work/large", "--label", "Large"]);
    let elements = |project| {
        let list = pc.done(project, &["project", "list-elements"]).1;
        items(&list, "elements").iter().map(|e| text(e, "id")).collect::<Vec<_>>()
    };
    let import = |name: &str| {
        let known = elements(PROJECT);
        pc.done(PROJECT, &["import", "mesh-3mf", "--source", &format!("root:scans/{name}.3mf")]);
        elements(PROJECT).into_iter().find(|id| !known.contains(id)).unwrap()
    };
    let (nominal, scan) = (import("nominal"), import("scan"));
    let compare = |project| {
        let what = ["compare", "surface-cad", "--actual", &scan, "--nominal", &nominal, "--alignment", "none"];
        let how = ["--method", "normal", "--max-distance", "1mm", "--max-angle", "45deg", "--dry-run"];
        pc.fid(project, &[&what[..], &how].concat())
    };
    assert_eq!(compare(PROJECT).0, 0);
    let list = format!("[\"{scan}\"]");
    pc.done(PROJECT, &["export", "mesh-3mf", "--meshes", &list, "--target", "root:work/again.3mf"]);
    let written = std::fs::read(work.join("again.3mf")).unwrap();
    let mut budget = Budget::new(Principal::Script, &Default::default()).unwrap();
    let counts = tmf::read(&written, None, false, &mut budget).unwrap().items[0].geometry.counts;
    assert_eq!((counts.vertices, counts.faces), (420 * 420, 2 * 419 * 419));

    // The mesh goes with a copy of the project.
    let copy = Some("root:work/copy");
    pc.done(PROJECT, &["project", "save-project-as", "--target", "root:work/copy"]);
    assert_eq!(compare(copy).0, 0);
    let sound = |project| pc.fid(project, &["journal", "verify-chain"]).1.result.unwrap();
    let ok = |v: &V| matches!(v, V::Obj(o) if o.get("ok") == Some(&V::Bool(true)));
    assert!(ok(&sound(copy)));
    let mut stored = Vec::new();
    files(&work.join("copy/blobs/sha256"), &mut stored);
    let largest = stored.iter().max_by_key(|f| f.metadata().unwrap().len()).unwrap();
    assert!(largest.metadata().unwrap().len() > 1 << 20);
    mode(largest, 0o644);
    std::fs::write(largest, b"damaged").unwrap();
    assert_eq!(elements(copy).len(), 2);
    assert!(!ok(&sound(copy)));
    let (code, answer) = compare(copy);
    assert_ne!(code, 0);
    assert!(answer.error.unwrap().message.starts_with("imported geometry: "));
}
