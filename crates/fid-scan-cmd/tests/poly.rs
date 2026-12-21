#![allow(clippy::unwrap_used)]
use fid_geo_ooc::{to_chunks, ChunkCache, LayoutParams, MemStore};
use fid_geo_types::{digest_mesh, AttributeSet, FrameRef, PointBuffer, PointCloud};
use fid_scan_cmd::{Cloud, Element, Project};
use fid_scan_poly::{
    ooc::{reconstruct, Budget},
    PrepParams, ReconParams,
};
use fid_uuid::Uuid;

fn plate() -> PointCloud {
    let p = (0..576).map(|i| [(i % 24) as f64 * 0.001, (i / 24) as f64 * 0.001, 0.]).collect::<Vec<_>>();
    let normal = Some([vec![0.; 576], vec![0.; 576], vec![1.; 576]]);
    PointCloud::new(
        FrameRef::from_bytes([1; 16]),
        PointBuffer::from_points(&p),
        AttributeSet { normal, ..Default::default() },
    )
    .unwrap()
}
#[test]
fn tiled_reconstruction_and_fidelity() {
    let c = plate();
    let valid = vec![true; 576];
    let mut params = ReconParams { prep: PrepParams::new(0.0005), g: 0.0015 };
    params.prep.smoothing = true;
    let memory = reconstruct(&c, &valid, &params, Budget::default()).unwrap();
    let impossible = reconstruct(&c, &valid, &params, Budget { tile_cells: 8, bytes: 1 }).unwrap_err();
    assert_eq!(impossible.code(), "scan.poly.budget_exceeded");
    let forced = 4 << 20;
    assert!(forced < fid_scan_poly::ooc::memory_estimate(c.len()));
    for tile_cells in [8, 32] {
        params.prep.threads = 2;
        let other = reconstruct(&c, &valid, &params, Budget { tile_cells, bytes: forced }).unwrap();
        assert_eq!(digest_mesh(&other.mesh), digest_mesh(&memory.mesh));
        assert_eq!(other.report, memory.report);
    }
    let id = Uuid::MAX;
    let store = MemStore::new();
    let m = to_chunks(&c, &store, &LayoutParams { max_chunk_points: 128 }).unwrap();
    let mut p = Project::default();
    p.elements.insert(id, Element::Cloud(Box::new(Cloud::new(c))));
    let mut chunked = p.clone();
    let mut replay = p.clone();
    p.invoke_cli(
        "mesh",
        "polygonize-cloud",
        &["--cloud", &id.to_string(), "--resolution", "0.5 mm", "--max-gap", "1.5 mm", "--smoothing"],
    )
    .unwrap();
    let raw = format!(r#"{{"cloud":"{id}","resolution":0.0005,"max_gap":0.0015,"smoothing":true}}"#);
    chunked.invoke_chunked("mesh_polygonize_cloud", raw.as_bytes(), &m, &store, &ChunkCache::new(8 << 20)).unwrap();
    assert_eq!(p.journal, chunked.journal);
    replay.replay(&p.journal[0]).unwrap();
    let i = Uuid::NIL;
    let bare = PointCloud::from_points(FrameRef::from_bytes([1; 16]), &[[1., 0., 1.]]).unwrap();
    p.elements.insert(i, Element::Cloud(Box::new(Cloud::new(bare))));
    assert_eq!(
        p.invoke_cli(
            "mesh",
            "polygonize-cloud",
            &["--cloud", &i.to_string(), "--resolution", "1 mm", "--max-gap", "2 mm"]
        )
        .unwrap_err()
        .code,
        "scan.poly.normals_insufficient"
    );
    assert_eq!(p.journal.len(), 1);
}

fn fibonacci_sphere(n: usize) -> PointCloud {
    let (cc, ss) = (-0.7373688780783197, 0.6754902942615238);
    let mut pts = Vec::with_capacity(n);
    let mut normals = [Vec::new(), Vec::new(), Vec::new()];
    let (mut c, mut s) = (1., 0.);
    for i in 0..n {
        let z = 1. - (2. * i as f64 + 1.) / n as f64;
        let r = (1. - z * z).sqrt();
        let q = [r * c, r * s, z];
        let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2]).sqrt();
        let unit = q.map(|x| x / len);
        for (column, x) in normals.iter_mut().zip(unit) {
            column.push(x);
        }
        pts.push(unit.map(|x| x * 0.05));
        (c, s) = (c * cc - s * ss, s * cc + c * ss);
    }
    PointCloud::new(
        FrameRef::from_bytes([1; 16]),
        PointBuffer::from_points(&pts),
        AttributeSet { normal: Some(normals), ..Default::default() },
    )
    .unwrap()
}

fn check_sphere(n: usize, h: f64, g: f64) {
    let cloud = fibonacci_sphere(n);
    let store = MemStore::new();
    let manifest = to_chunks(&cloud, &store, &LayoutParams { max_chunk_points: 128 }).unwrap();
    let cache = ChunkCache::new(32 << 20);
    let mut p = ReconParams { prep: PrepParams::new(h), g };
    let original = reconstruct(&cloud, &vec![true; n], &p, Budget { bytes: u64::MAX, ..Default::default() }).unwrap();
    drop(cloud);
    assert_eq!(
        fid_scan_cmd::reconstruct_chunks(&manifest, &store, &cache, &p, Budget { bytes: 32, tile_cells: 8 })
            .unwrap_err()
            .code,
        "scan.poly.budget_exceeded"
    );
    for edge in [8, 32] {
        p.prep.threads = if edge == 8 { 1 } else { 2 };
        let mesh = fid_scan_cmd::reconstruct_chunks(
            &manifest,
            &store,
            &cache,
            &p,
            Budget { bytes: n as u64 * 10000, tile_cells: edge },
        )
        .unwrap();
        assert_eq!(digest_mesh(&original.mesh), digest_mesh(&mesh.mesh));
        assert_eq!(original.report, mesh.report);
    }
}

#[test]
fn streamed_sphere_without_original_cloud() {
    check_sphere(1256, 0.002, 0.015);
}
#[test]
#[ignore = "full sphere_points scale, run explicitly for OOC parity"]
fn full_sphere_points() {
    check_sphere(125664, 0.00025, 0.0015);
}

#[test]
fn forced_external_command_is_d0_and_replays_identically() {
    let defs = fid_scan_cmd::command_defs().unwrap();
    let def = defs.iter().find(|d| d.id == "mesh.polygonize_cloud").unwrap();
    assert_eq!(def.determinism.as_str(), "D0");
    let id = Uuid::from_u128(101);
    let c = plate();
    let store = MemStore::new();
    let m = to_chunks(&c, &store, &LayoutParams { max_chunk_points: 71 }).unwrap();
    let mut dense = Project::default();
    dense.elements.insert(id, Element::Cloud(Box::new(Cloud::new(c))));
    let mut chunked = dense.clone();
    let mut replay = dense.clone();
    let params = |limit: u64| {
        format!(
            r#"{{"cloud":"{id}","resolution":0.0005,"max_gap":0.0015,"smoothing":true,"memory_budget_bytes":{limit}}}"#
        )
    };
    let raw = params(4 << 20);
    let refusal = dense.invoke_mcp("mesh_polygonize_cloud", params(50000).as_bytes()).unwrap_err();
    assert_eq!(refusal.code, "scan.poly.budget_exceeded");
    assert!(dense.journal.is_empty());
    assert_eq!(dense.elements.len(), 1);
    let report = dense.invoke_mcp("mesh_polygonize_cloud", raw.as_bytes()).unwrap();
    let second =
        chunked.invoke_chunked("mesh_polygonize_cloud", raw.as_bytes(), &m, &store, &ChunkCache::new(8 << 20)).unwrap();
    assert_eq!(report, second);
    assert_eq!(dense.journal, chunked.journal);
    replay.replay(&chunked.journal[0]).unwrap();
    assert_eq!(replay.journal, dense.journal);
}
