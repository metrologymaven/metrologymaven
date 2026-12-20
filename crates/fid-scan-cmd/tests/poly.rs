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
    for tile_cells in [8, 32] {
        params.prep.threads = 2;
        let other = reconstruct(&c, &valid, &params, Budget { tile_cells, bytes: 1 }).unwrap();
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
