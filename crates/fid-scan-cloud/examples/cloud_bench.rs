//! One workload per process so the allocator high water mark includes the
//! generated input and index. Pass 100000000 for the reference-size run.
use cap::Cap;
use fid_geo_index::PointIndex;
use fid_geo_types::{FrameRef, PointBuffer, PointCloud};
use fid_scan_cloud::process::{
    normals::estimate,
    remove_outliers,
    subsample::{subsample, Method},
    Filter, Neighbourhood,
};
use std::{alloc::System, time::Instant};
#[global_allocator]
static ALLOC: Cap<System> = Cap::new(System, usize::MAX);
fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let mode = args.next().ok_or("choose statistical, radius, grid or normals")?;
    let n: usize = args.next().unwrap_or_else(|| "20000".into()).parse().map_err(|_| "bad count")?;
    if !(17..=100_000_000).contains(&n) {
        return Err("count out of bounds".into());
    }
    let mut xyz = [Vec::new(), Vec::new(), Vec::new()];
    for i in 0..n {
        let key = fid_num::rng::block(11, 0, i as u64);
        for k in 0..3 {
            xyz[k].push(key[k] as f64 / 4294967296.);
        }
    }
    let [x, y, z] = xyz;
    let c = PointCloud::new(FrameRef::from_bytes([1; 16]), PointBuffer::new(x, y, z), Default::default())
        .map_err(|e| e.to_string())?;
    let start = Instant::now();
    let q = PointIndex::build(c.buffer(), 1).map_err(|e| e.to_string())?;
    let (out, seconds, limit) = match mode.as_str() {
        "statistical" => (
            remove_outliers(&c, &q, Filter::Statistical { k: 16, multiplier: 2. }, None).map(|v| v.output_points),
            120.,
            8,
        ),
        "radius" => (
            remove_outliers(&c, &q, Filter::Radius { radius: 0.002, min_count: 4 }, None).map(|v| v.output_points),
            120.,
            8,
        ),
        "grid" => (subsample(&c, &q, Method::Grid { spacing: 0.002 }, None).map(|v| v.output_points), 60., 8),
        "normals" => (estimate(&c, &q, Neighbourhood::K(20), 1e-6, None).map(|v| v.valid_count), 180., 12),
        _ => return Err("bad mode".into()),
    };
    let count = out.map_err(|e| e.code())?;
    let elapsed = start.elapsed().as_secs_f64();
    let bytes = ALLOC.max_allocated() as u64;
    let met = elapsed <= seconds && bytes <= (limit as u64) << 30;
    println!("{mode},input={n},output={count},seconds={elapsed},peak_allocated_bytes={bytes},within_budget={met}");
    Ok(())
}
