#![allow(clippy::unwrap_used, clippy::panic, clippy::expect_used)]
use fid_geo_ooc::{
    lod::{build_lod, DisplaySource, LodParams},
    ChannelSet, ChunkCache, ChunkWriter, CloudHeader, MemStore, PointAttrs, Provenance, WriterConfig,
};
use fid_geo_types::{Aabb, FrameRef};
use fid_render::{
    frame::{graph::*, tier::PointRasterPath},
    lod::{
        cache::{Budget, Cache},
        trav::*,
    },
};
use fid_render_oracle::fixtures::ortho;
use std::time::{Duration, Instant};
fn graph() -> Option<FrameGraph> {
    match FrameGraph::create(&WgpuSource::new(), &[Backend::Software], None) {
        Ok(g) => Some(g),
        Err(GraphError::NoAdapter { .. }) if !cfg!(windows) => {
            fid_render_oracle::gate::unchecked("a test of streaming").unwrap();
            None
        }
        Err(e) => panic!("{e:?}"),
    }
}
fn generated(g: &FrameGraph, n: u64, budget: Budget) -> (Cache, Vec<Id>) {
    let store = MemStore::new();
    let dir = std::env::temp_dir().join(format!("fid-ooc-{}-{n}", std::process::id()));

    let header = CloudHeader {
        frame: FrameRef::from_bytes([7; 16]),
        bounds: Aabb::new([0.; 3], [1.; 3]).unwrap(),
        channels: ChannelSet::EMPTY,
        scan_origins: vec![],
        grid: None,
    };
    let config = WriterConfig { max_chunk_points: if n > 100_000 { 131072 } else { 1024 }, ..Default::default() };
    let mut writer = ChunkWriter::new(&store, &dir, header, config).unwrap();
    let mut state = 37_u32;
    for _ in 0..n {
        let p = std::array::from_fn(|_| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            f64::from(state) / f64::from(u32::MAX)
        });
        writer.push(p, &PointAttrs::default()).unwrap();
    }
    let (manifest, _) = writer.finish().unwrap();
    assert!(!dir.exists());
    let lod = build_lod(
        &manifest,
        &store,
        &ChunkCache::new(64 << 20),
        LodParams { seed: 37, node_budget: 16 },
        Provenance::TrustedWriter,
        None,
    )
    .unwrap();
    let ids = manifest.chunks.iter().map(|e| e.cell.raw()).collect();
    store.replace(manifest.chunks[0].blob, vec![0; manifest.chunks[0].bytes as usize]);
    let source = DisplaySource::new(&manifest, lod, store).unwrap();
    let region = [manifest.aabb.min(), manifest.aabb.max()];
    (
        Cache::new(g.device(), region, manifest.n_points, source.layout(), move |id| source.load(id), budget).unwrap(),
        ids,
    )
}
fn exercise(n: u64, budget: Budget, seconds: u64) {
    let Some(mut g) = graph() else {
        return;
    };
    let (mut cache, ids) = generated(&g, n, budget);
    let mut view = ortho(128, 128);
    let base = traverse(&cache.tree, &view, n).unwrap();
    assert_eq!(base.draw, [0]);
    cache.register(&mut g, &view, &base, PointRasterPath::Sprites, |_| 17).unwrap();
    let target = FrameTargets::new_srgb(&g, 128, 128).unwrap();
    g.render(&target, wgpu::Color::BLACK).unwrap();
    assert_eq!(g.render_info().points.total, n);
    assert!(g.read_id(&target, Rect { x: 0, y: 0, width: 128, height: 128 }).unwrap().iter().any(|x| x[0] == 17));
    g.reset_passes();
    let start = Instant::now();
    let mut diagnostic = vec![];
    let mut evictions = 0;
    let mut uploaded = 0;
    let mut pinned = 0;
    for frame in 0.. {
        if seconds > 0 && start.elapsed() >= Duration::from_secs(seconds) {
            break;
        }
        let phase = (frame as f64 * 0.03).sin();
        view.camera.eye_m[0] = phase;
        view.camera.target_m[0] = phase;
        // Keep the software fly-through's display cut small while
        // prefetching full-resolution leaves under the 8 MiB upload cap.
        let cut = traverse(&cache.tree, &view, if seconds > 0 { 128 } else { n }).unwrap();
        if seconds > 0 {
            cache.register(&mut g, &view, &cut, PointRasterPath::Sprites, |_| 17).unwrap();
            g.render(&target, wgpu::Color::BLACK).unwrap();
            assert_eq!(g.render_info().points.displayed, cut.stats.displayed);
            assert_eq!(g.render_info().points.total, n);
            g.reset_passes();
        }
        let mut requested = cut.request.clone();
        if frame == 0 {
            requested.insert(0, ids[0]);
        }
        requested.extend(ids.iter().copied().cycle().skip(frame % ids.len()).take(12));
        let mut draw = cut.draw;
        if cache.get(pinned).is_some() {
            draw.push(pinned);
        }
        let changes = cache.update(g.device(), &draw, &requested).unwrap();
        assert!(changes.uploaded <= budget.per_frame && cache.bytes() <= budget.bytes);
        assert!(changes.evicted.iter().all(|id| !draw.contains(id)));
        evictions += changes.evicted.len();
        diagnostic.extend(changes.unavailable);
        uploaded += changes.uploaded;
        pinned = ids.iter().copied().find(|&id| cache.get(id).is_some()).unwrap_or(0);
        if seconds == 0 && evictions > 0 && !diagnostic.is_empty() {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(seconds + 30));
        std::thread::sleep(Duration::from_millis(if seconds > 0 { 16 } else { 2 }));
    }
    assert_eq!(diagnostic, [ids[0]]);
    assert!(cache.get(ids[0]).is_none() && evictions > 0 && uploaded > budget.bytes);
    let cut = traverse(&cache.tree, &view, n).unwrap();
    let mut parent = ids[0] >> 3;
    while parent > 0 && !cut.draw.contains(&parent) {
        parent >>= 3;
    }
    assert!(cut.draw.contains(&parent));
    let fallback = traverse(&cache.tree, &view, 128).unwrap();
    cache.register(&mut g, &view, &fallback, PointRasterPath::Sprites, |_| 17).unwrap();
    g.render(&target, wgpu::Color::BLACK).unwrap();
    assert_eq!(g.render_info().points.total, n);
    assert_eq!(g.render_info().points.displayed, fallback.stats.displayed);
}
#[test]
fn bounded_software_cache_survives_corruption() {
    exercise(32768, Budget::new(128 << 10, 0.7, 16 << 10).unwrap(), 0)
}
#[test]
#[ignore = "nightly 50 million GEO points and one minute of actual streaming"]
fn cloud_ooc_50m() {
    exercise(50_000_000, Budget::new(256 << 20, 0.70, 8 << 20).unwrap(), 60)
}
