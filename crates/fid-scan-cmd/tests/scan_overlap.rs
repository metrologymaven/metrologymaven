//! SCAN.POLY.MULTI.OVLP AC-3: overlap detection gives identical results for chunked and
//! in-memory inputs. It lives here, not in `fid-scan-poly`, because that kernel crate may not
//! depend on GEO.OOC (layer model); this crate has the chunked view ([`ChunkedScan`]).
//!
//! The scans are the SCAN.POLY.MULTI.OVLP fixtures (`fixtures/scan/poly/*.ovlp.txt`, written
//! by the independent reference `fixtures/scan/poly/make_ovlp_fixtures.py`). Each non-empty
//! scan is chunked with `to_chunks` at several chunk sizes. `to_chunks` refuses an empty cloud,
//! so an empty scan stays in memory. Results are compared with the in-memory views' result as
//! whole values, for all-chunked and for mixed inputs, with a cache that holds every chunk and
//! with one that holds few, and with the reference's expected per-point sets and statuses.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use fid_geo_ooc::{
    encode_chunk, load_cost, to_chunks, ChunkCache, ChunkManifest, ChunkStore, ChunkedIndex, LayoutParams, MemStore,
    Provenance, QueryConfig, DEFAULT_CACHE_BUDGET,
};
use fid_geo_types::{AttributeSet, FrameRef, PointBuffer, PointCloud};
use fid_scan_cmd::ChunkedScan;
use fid_scan_poly::{detect_overlap, MemoryScan, OverlapMap, PointStatus, PolyError, ScanView};

const FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/scan/poly/");

/// One fixture point: position, normal, valid flag, expected status, expected set.
type Row = ([f64; 3], [f64; 3], bool, String, String);

struct Case {
    d: f64,
    /// Per scan: (position, normal, valid, expected status, expected set).
    scans: Vec<Vec<Row>>,
}

fn load(case: &str) -> Case {
    let text = std::fs::read_to_string(format!("{FIX}{case}.ovlp.txt")).unwrap();
    let mut lines = text.lines().filter(|l| !l.starts_with('#'));
    let mut next = || lines.next().unwrap().to_string();
    assert_eq!(next(), format!("case {case}"));
    let d: f64 = next().strip_prefix("d ").unwrap().parse().unwrap();
    let s: usize = next().strip_prefix("scans ").unwrap().parse().unwrap();
    let mut scans = Vec::new();
    for i in 0..s {
        let n: usize = next().strip_prefix(&format!("scan {i} points ")).unwrap().parse().unwrap();
        let mut pts = Vec::new();
        for _ in 0..n {
            let l = next();
            let t: Vec<&str> = l.split_whitespace().collect();
            let v = |k: usize| -> f64 { t[k].parse().unwrap() };
            pts.push(([v(0), v(1), v(2)], [v(3), v(4), v(5)], t[6] == "1", t[7].to_string(), t[8].to_string()));
        }
        scans.push(pts);
    }
    Case { d, scans }
}

fn frame() -> FrameRef {
    FrameRef::from_bytes([7u8; 16])
}

fn cloud(pts: &[Row]) -> (PointCloud, Vec<bool>) {
    let col = |k: usize| pts.iter().map(|p| p.0[k]).collect::<Vec<f64>>();
    let ncol = |k: usize| pts.iter().map(|p| p.1[k]).collect::<Vec<f64>>();
    let attrs = AttributeSet { normal: Some([ncol(0), ncol(1), ncol(2)]), ..AttributeSet::default() };
    let c = PointCloud::new(frame(), PointBuffer::new(col(0), col(1), col(2)), attrs).unwrap();
    (c, pts.iter().map(|p| p.2).collect())
}

fn view<'a>(
    m: &'a ChunkManifest,
    store: &'a MemStore,
    cache: &'a ChunkCache,
    valid: &'a [bool],
    provenance: Provenance,
) -> Result<ChunkedScan<'a, MemStore>, PolyError> {
    ChunkedScan::new(m, store, cache, valid, QueryConfig::default(), provenance)
}

fn in_memory(clouds: &[(PointCloud, Vec<bool>)], d: f64) -> OverlapMap {
    let views: Vec<MemoryScan<'_>> = clouds.iter().map(|(c, v)| MemoryScan::new(c, v).unwrap()).collect();
    let dyns: Vec<&dyn ScanView> = views.iter().map(|v| v as &dyn ScanView).collect();
    detect_overlap(&dyns, d).unwrap()
}

fn expected_matches(case: &str, c: &Case, m: &OverlapMap) {
    for (i, scan) in c.scans.iter().enumerate() {
        for (k, p) in scan.iter().enumerate() {
            let set = m.scans[i].sets.scans_of(k).unwrap();
            let got = if set.is_empty() {
                "-".to_string()
            } else {
                set.iter().map(|j| j.to_string()).collect::<Vec<_>>().join(",")
            };
            assert_eq!(got, p.4, "{case} scan {i} point {k}");
            let status = match m.scans[i].status[k] {
                PointStatus::Overlapping => "overlapping",
                PointStatus::NothingWithinD => "nothing_within_d",
                PointStatus::NormalsIncompatible => "normals_incompatible",
            };
            assert_eq!(status, p.3, "{case} scan {i} point {k}");
        }
    }
}

#[test]
fn ac3_chunked_and_in_memory_results_are_identical() {
    for case in ["two_sheets_overlap", "thin_wall_two_scans", "normals_mix", "many_scans", "sixty_four_scans"] {
        let c = load(case);
        let clouds: Vec<(PointCloud, Vec<bool>)> = c.scans.iter().map(Vec::as_slice).map(cloud).collect();
        let reference = in_memory(&clouds, c.d);
        expected_matches(case, &c, &reference);

        for max in [8u64, 64, 1 << 20] {
            let stores: Vec<MemStore> = clouds.iter().map(|_| MemStore::new()).collect();
            let manifests: Vec<Option<ChunkManifest>> = clouds
                .iter()
                .zip(&stores)
                .map(|((cl, _), st)| {
                    (!cl.is_empty()).then(|| to_chunks(cl, st, &LayoutParams { max_chunk_points: max }).unwrap())
                })
                .collect();
            if max == 8 && case == "two_sheets_overlap" {
                assert!(manifests.iter().flatten().all(|m| m.chunks.len() > 16), "{case}: the scans are split");
            }
            // With the smallest chunks, a cache of a few chunks: points are read again and again.
            let largest = manifests.iter().flatten().flat_map(|m| m.chunks.iter().map(|c| load_cost(m.channels, c)));
            let few = 4 * largest.map(Option::unwrap).max().unwrap();
            let cache = ChunkCache::new(if max == 8 { few } else { DEFAULT_CACHE_BUDGET });
            let chunked: Vec<Option<ChunkedScan<'_, MemStore>>> = manifests
                .iter()
                .zip(&stores)
                .zip(&clouds)
                .map(|((m, st), (_, v))| m.as_ref().map(|m| view(m, st, &cache, v, Provenance::TrustedWriter).unwrap()))
                .collect();
            let memory: Vec<MemoryScan<'_>> = clouds.iter().map(|(cl, v)| MemoryScan::new(cl, v).unwrap()).collect();

            // Every non-empty scan chunked.
            let all: Vec<&dyn ScanView> = chunked
                .iter()
                .zip(&memory)
                .map(|(ch, me)| match ch {
                    Some(ch) => ch as &dyn ScanView,
                    None => me as &dyn ScanView,
                })
                .collect();
            assert_eq!(detect_overlap(&all, c.d).unwrap(), reference, "{case}, chunks of at most {max}");

            // Mixed: every other scan chunked.
            let mixed: Vec<&dyn ScanView> = chunked
                .iter()
                .zip(&memory)
                .enumerate()
                .map(|(i, (ch, me))| match ch {
                    Some(ch) if i % 2 == 1 => ch as &dyn ScanView,
                    _ => me as &dyn ScanView,
                })
                .collect();
            assert_eq!(detect_overlap(&mixed, c.d).unwrap(), reference, "{case} mixed, chunks of at most {max}");
        }
    }
}

#[test]
fn unverified_chunked_scan_fails_closed_with_its_code() {
    let c = load("normals_mix");
    let clouds: Vec<(PointCloud, Vec<bool>)> = c.scans.iter().take(2).map(Vec::as_slice).map(cloud).collect();
    let store = MemStore::new();
    let m = to_chunks(&clouds[1].0, &store, &LayoutParams { max_chunk_points: 8 }).unwrap();
    let cache = ChunkCache::new(DEFAULT_CACHE_BUDGET);
    let un = view(&m, &store, &cache, &clouds[1].1, Provenance::Untrusted).unwrap();
    let mem = MemoryScan::new(&clouds[0].0, &clouds[0].1).unwrap();
    let e = detect_overlap(&[&mem, &un], c.d).unwrap_err();
    let index = ChunkedIndex::new(&m, &store, &cache, QueryConfig::default(), Provenance::Untrusted).unwrap();
    let direct = index.radius([0.0; 3], c.d).unwrap_err();
    assert_eq!(e, PolyError::View { code: direct.code() });
    assert_eq!(e.code(), "scan.poly.view");
}

/// The refusals of the in-memory view, and those of a damaged store or manifest.
#[test]
fn bad_inputs_are_refused_with_their_codes() {
    let c = load("normals_mix");
    let (points, valid) = cloud(&c.scans[0]);
    let store = MemStore::new();
    let layout = LayoutParams { max_chunk_points: 8 };
    let m = to_chunks(&points, &store, &layout).unwrap();
    let cache = ChunkCache::new(DEFAULT_CACHE_BUDGET);
    let trusted = Provenance::TrustedWriter;
    let short = view(&m, &store, &cache, &valid[1..], trusted).unwrap_err();
    assert_eq!(short, MemoryScan::new(&points, &valid[1..]).unwrap_err());

    let bare = PointCloud::new(frame(), points.buffer().clone(), AttributeSet::default()).unwrap();
    let bare_m = to_chunks(&bare, &store, &layout).unwrap();
    let all = vec![true; valid.len()];
    assert_eq!(view(&bare_m, &store, &cache, &all, trusted).unwrap_err(), MemoryScan::new(&bare, &all).unwrap_err());
    assert!(view(&bare_m, &store, &cache, &vec![false; valid.len()], trusted).is_ok());

    // A store without the chunks.
    let other = ChunkCache::new(DEFAULT_CACHE_BUDGET);
    let gone = view(&m, &MemStore::new(), &other, &valid, trusted).map(|_| ()).unwrap_err();
    assert_eq!(gone.code(), "scan.poly.view");

    let ok = view(&m, &store, &cache, &valid, trusted).unwrap();
    assert_eq!(ok.point(m.n_points).unwrap_err(), PolyError::Inconsistent);
}

/// A view of an untrusted manifest answers nothing until it is verified, then it gives the results
/// of the in-memory views.
#[test]
fn a_verified_view_gives_the_in_memory_results() {
    let c = load("normals_mix");
    let clouds: Vec<(PointCloud, Vec<bool>)> = c.scans.iter().map(Vec::as_slice).map(cloud).collect();
    let (store, cache) = (MemStore::new(), ChunkCache::new(DEFAULT_CACHE_BUDGET));
    let m = to_chunks(&clouds[1].0, &store, &LayoutParams { max_chunk_points: 8 }).unwrap();
    let mut un = view(&m, &store, &cache, &clouds[1].1, Provenance::Untrusted).unwrap();
    assert!(!un.verified());
    // Reading a point is refused too, not only a query.
    let refused = PolyError::View { code: "unverified_manifest" };
    assert_eq!(un.point(0).unwrap_err(), refused);
    assert_eq!(un.radius([0.0; 3], c.d).unwrap_err(), refused);

    un.verify().unwrap();
    assert!(un.verified());
    let memory: Vec<MemoryScan<'_>> = clouds.iter().map(|(cl, v)| MemoryScan::new(cl, v).unwrap()).collect();
    let mixed: Vec<&dyn ScanView> =
        memory.iter().enumerate().map(|(i, s)| if i == 1 { &un as &dyn ScanView } else { s }).collect();
    assert_eq!(detect_overlap(&mixed, c.d).unwrap(), in_memory(&clouds, c.d));
}

/// What `verify` finds that building the view does not: a chunk that changed in the store since,
/// and a manifest whose chunk holds a point outside of its cell. Both views stay unverified.
#[test]
fn verify_refuses_a_tampered_store_and_a_forged_partition() {
    let c = load("two_sheets_overlap");
    let (points, valid) = cloud(&c.scans[0]);
    let store = MemStore::new();
    let mut m = to_chunks(&points, &store, &LayoutParams { max_chunk_points: 8 }).unwrap();
    let refused = PolyError::View { code: "unverified_manifest" };

    // The cache holds only the last few chunks, so the first one is read again.
    let largest = m.chunks.iter().map(|e| load_cost(m.channels, e).unwrap()).max().unwrap();
    let few = ChunkCache::new(4 * largest);
    assert!(m.chunks.len() > 16);
    let mut un = view(&m, &store, &few, &valid, Provenance::Untrusted).unwrap();
    let first = m.chunks[0];
    let good = store.get_blob(&first.blob, first.bytes).unwrap();
    store.replace(first.blob, vec![0; good.len()]);
    assert_eq!(un.verify().unwrap_err(), PolyError::View { code: "chunk_integrity" });
    assert!(!un.verified());
    assert_eq!(un.point(0).unwrap_err(), refused);
    assert_eq!(un.radius([0.0; 3], c.d).unwrap_err(), refused);
    // With the right bytes back, the same view can be verified.
    store.replace(first.blob, good);
    un.verify().unwrap();
    assert!(un.verified());

    // The points of the first chunk moved to the far corner, under a digest that fits them.
    let cache = ChunkCache::new(DEFAULT_CACHE_BUDGET);
    let mut chunk = cache.get(&store, &m, 0).unwrap().chunk().clone();
    chunk.points = PointBuffer::from_points(&vec![m.aabb.max(); chunk.index.len()]);
    let bytes = encode_chunk(&chunk).unwrap();
    m.chunks[0].blob = store.put_blob(&bytes).unwrap();
    m.chunks[0].bytes = bytes.len() as u64;
    m.seal();
    let mut forged = view(&m, &store, &cache, &valid, Provenance::Untrusted).unwrap();
    assert_eq!(forged.verify().unwrap_err(), PolyError::View { code: "corrupt_chunk" });
    assert!(!forged.verified());
    assert_eq!(forged.point(0).unwrap_err(), refused);
}
