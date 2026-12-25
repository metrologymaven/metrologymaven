#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod common;
use common::*;
use fid_geo_ooc::{lod::*, *};
use fid_geo_types::{Aabb, AttributeSet, PointBuffer, PointCloud};

fn fixture(n: u64) -> PointCloud {
    let e = json("cloud_5e6/expected.json");
    let g = ScanGen::from_fixture(&e);
    let (pts, intensity): (Vec<_>, Vec<_>) = (0..n)
        .map(|i| {
            let (p, _, v) = g.point(i);
            (p, v)
        })
        .unzip();
    PointCloud::new(
        frame(get(&e, "frame")),
        PointBuffer::from_points(&pts),
        AttributeSet {
            intensity: Some(intensity),
            colour: Some((0..n).map(|i| [i as u8, 1, 2]).collect()),
            ..Default::default()
        },
    )
    .unwrap()
}
#[test]
fn spatial_sample_is_independent_of_chunks_and_exact() {
    let cloud = fixture(if std::env::var("FID_OOC_FULL").is_ok_and(|v| v == "1") { 5000000 } else { 25000 });
    let params = LodParams { seed: 43, node_budget: 16 };
    let sample = |max_chunk_points| {
        let store = MemStore::new();
        let m = to_chunks(&cloud, &store, &LayoutParams { max_chunk_points }).unwrap();
        let lod =
            build_lod(&m, &store, &ChunkCache::new(DEFAULT_CACHE_BUDGET), params, Provenance::TrustedWriter, None)
                .unwrap();
        let points = lod.lod_query(&m.aabb, 100000);
        assert_eq!(points, lod.lod_query(&m.aabb, 100000));
        assert_eq!(lod.lod_query(&m.aabb, 1).original_index, &points.original_index[..1]);
        let p = points.xyz[0];
        assert_eq!(lod.lod_query(&Aabb::new(p, p).unwrap(), 1).xyz, [p]);
        points
    };
    let points = sample(4096);
    assert_eq!(points, sample(65536));
    assert!(points.xyz.len() <= 100000);
    for (i, &id) in points.original_index.iter().enumerate() {
        assert_eq!(points.xyz[i].map(f64::to_bits), cloud.point(id).unwrap().map(f64::to_bits));
        assert_eq!(points.colour.as_ref().unwrap()[i], [id as u8, 1, 2]);
        assert_eq!(
            points.intensity.as_ref().unwrap()[i].to_bits(),
            cloud.attributes().intensity.as_ref().unwrap()[id as usize].to_bits()
        );
    }
}
#[cfg(feature = "store")]
#[test]
fn cache_eviction_does_not_change_document() {
    let cloud = fixture(500);
    let store = MemStore::new();
    let m = to_chunks(&cloud, &store, &LayoutParams::default()).unwrap();
    let original = (m.compute_digest(), store.len());
    let dir = temp_path("lod");
    let params = LodParams::default();
    let key = cache_key(&m, params).unwrap();
    let mut disk = fid_store::Cache::open(&dir, Default::default());
    let run = |disk: &mut fid_store::Cache, src: &dyn ChunkStore| {
        cached_lod(&m, src, &ChunkCache::new(DEFAULT_CACHE_BUDGET), disk, params, Provenance::TrustedWriter, None)
            .unwrap()
            .lod_query(&m.aabb, 300)
    };
    let first = run(&mut disk, &store);
    assert_eq!(first, run(&mut disk, &MemStore::new()));
    disk.remove(&key);
    assert_eq!(original, (m.compute_digest(), store.len()));
    assert_eq!(first, run(&mut disk, &store));
    drop(disk);
    std::fs::remove_dir_all(dir).unwrap();
}
