#![allow(clippy::unwrap_used)]
use fid_geo_ooc::{to_chunks, ChunkCache, LayoutParams, MemStore};
use fid_geo_types::{FrameRef, PointCloud};
use fid_scan_cmd::{Cloud, Element, Project};
use fid_uuid::Uuid;

#[test]
fn same_result_on_cli_chunk_index_and_replay() {
    assert!(fid_scan_cmd::command_defs().unwrap().len() >= 8);
    let pts = (0..400).map(|i| [(i % 20) as f64 * 0.001, (i / 20) as f64 * 0.001, 0.]).collect::<Vec<_>>();
    let c = PointCloud::from_points(FrameRef::from_bytes([1; 16]), &pts).unwrap();
    let store = MemStore::new();
    let m = to_chunks(&c, &store, &LayoutParams { max_chunk_points: 64 }).unwrap();
    let mut p = Project::default();
    let id = Uuid::MAX;
    p.elements.insert(id, Element::Cloud(Box::new(Cloud::new(c))));
    let mut other = p.clone();
    let mut replay = p.clone();
    let args = format!(r#"{{"cloud":"{id}","method":"statistical","k":16,"multiplier":2}}"#);
    p.invoke_cli(
        "cloud",
        "remove-outliers",
        &["--cloud", &id.to_string(), "--method", "statistical", "--k", "16", "--multiplier", "2", "--json"],
    )
    .unwrap();
    other.invoke_chunked("cloud_remove_outliers", args.as_bytes(), &m, &store, &ChunkCache::new(16 << 20)).unwrap();
    assert_eq!(p.journal, other.journal);
    p.invoke_cli("cloud", "subsample-random", &["--cloud", &id.to_string(), "--seed", "42", "--target", "50"]).unwrap();
    p.invoke_cli("cloud", "estimate-normals", &["--cloud", &id.to_string(), "--k", "16"]).unwrap();
    let normals = p.journal[2].outputs[0].0;
    p.invoke_cli("cloud", "orient-normals", &["--cloud", &normals.to_string(), "--propagate", "--axis", "z"]).unwrap();
    for entry in &p.journal {
        replay.replay(entry).unwrap();
    }
    assert_eq!(p.journal, replay.journal);
    assert!(p.invoke_cli("cloud", "subsample-grid", &["--cloud", &id.to_string(), "--spacing", "0"]).is_err());
    assert_eq!(p.journal.len(), 4);
}
