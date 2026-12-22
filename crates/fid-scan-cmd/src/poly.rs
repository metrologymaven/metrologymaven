//! Polygonization input gate, nearest-point fidelity and quality attachment.
use super::*;
use fid_geo_index::PointIndex;
use fid_geo_types::Aabb;
use fid_scan_cloud::process::Queries;
use fid_scan_mesh::{mesh_quality, DEFAULT_DEGENERATE_AREA};
use fid_scan_poly::{
    ooc::{self, Budget, TileSource, Visitor},
    PolyError, PrepParams, ReconParams,
};

mod scratch;
use scratch::Scratch;

pub const SPEC: Spec = Spec {
    id: "mesh.polygonize_cloud",
    title: "Polygonize a cloud and check vertex fidelity",
    fields: &[
        ("cloud", "id"),
        ("resolution", "number"),
        ("max_gap", "number"),
        ("smoothing?", "boolean"),
        ("sharp_edges?", "boolean"),
        ("max_invalid_normal_fraction?", "number"),
        ("max_deviation?", "number"),
        ("memory_budget_bytes?", "integer"),
    ],
};
impl From<PolyError> for Error {
    fn from(e: PolyError) -> Self {
        Self::with(e.code(), e.to_string())
    }
}
impl<S: fid_geo_ooc::ChunkStore> TileSource for cloud::Index<'_, S> {
    fn frame(&self) -> fid_geo_types::FrameRef {
        self.0.manifest().frame
    }
    fn origin(&self) -> std::result::Result<[f64; 3], PolyError> {
        Ok(self.0.manifest().aabb.min())
    }
    fn visit(&self, bounds: Option<&Aabb>, emit: &mut Visitor<'_>) -> std::result::Result<(), PolyError> {
        if !self.0.verified() {
            return Err(PolyError::Inconsistent);
        }
        let manifest = self.0.manifest();
        for slot in 0..manifest.chunks.len() {
            if let Some(b) = bounds {
                let (lo, hi) = self.0.chunk_bounds(slot).ok_or(PolyError::Inconsistent)?;
                if (0..3).any(|k| lo[k] > b.max()[k] || hi[k] < b.min()[k]) {
                    continue;
                }
            }
            // A single verified chunk is pinned while visiting rows. Positions
            // and dense normals come from its payload, not the original cloud.
            let chunk = self.2.get(self.1, manifest, slot).map_err(|e| PolyError::View { code: e.code() })?;
            for (i, &source) in chunk.index.iter().enumerate() {
                let point = chunk.points.point(i as u64).ok_or(PolyError::Inconsistent)?;
                if bounds.is_some_and(|b| !b.contains(point)) {
                    continue;
                }
                let normal = if let Some(channel) = self.3 {
                    *channel.vectors.get(source as usize).ok_or(PolyError::Inconsistent)?
                } else {
                    chunk.attrs.normal_at(i as u64)
                };
                emit(source, point, normal)?;
            }
        }
        Ok(())
    }
}

struct Partial<'a>(&'a PointCloud, &'a Normals);
impl TileSource for Partial<'_> {
    fn frame(&self) -> fid_geo_types::FrameRef {
        self.0.frame()
    }
    fn origin(&self) -> std::result::Result<[f64; 3], PolyError> {
        Ok(self.0.aabb().map_err(|_| PolyError::Inconsistent)?.min())
    }
    fn visit(&self, bounds: Option<&Aabb>, emit: &mut Visitor<'_>) -> std::result::Result<(), PolyError> {
        for (id, n) in self.1.vectors.iter().enumerate() {
            let p = self.0.point(id as u64).ok_or(PolyError::Inconsistent)?;
            if bounds.is_none_or(|b| b.contains(p)) {
                emit(id as u64, p, *n)?;
            }
        }
        Ok(())
    }
}

/// Reconstruct directly from a chunk manifest. No source cloud or original
/// point buffer is needed. The caller separately bounds the decoded cache.
pub fn reconstruct_chunks<S: fid_geo_ooc::ChunkStore>(
    manifest: &fid_geo_ooc::ChunkManifest,
    store: &S,
    cache: &fid_geo_ooc::ChunkCache,
    params: &ReconParams,
    budget: Budget,
) -> Result<fid_scan_poly::Stitched> {
    use fid_geo_ooc::{ChunkedIndex, Provenance};
    let mut index = ChunkedIndex::new(manifest, store, cache, Default::default(), Provenance::Untrusted)
        .map_err(|e| Error::new(e.code()))?;
    index.verify().map_err(|e| Error::new(e.code()))?;
    Ok(ooc::tiled_source_with::<Scratch>(&cloud::Index(index, store, cache, None), params, budget)?)
}

pub(super) fn run(p: &Project, a: &Args, q: Option<(&dyn TileSource, &dyn Queries)>) -> Result<Pending> {
    let handle = a.id("cloud")?;
    let (mesh, rows) = reconstruct(p.cloud(handle)?, a, q)?;
    Ok(Pending { inputs: vec![handle], outputs: vec![Element::Mesh(Box::new(mesh))], report: rows })
}

/// The checked mesh of one cloud, and its report. Also the last step of `mesh.polygonize_scans`.
pub(super) fn reconstruct(
    cloud: &Cloud,
    a: &Args,
    q: Option<(&dyn TileSource, &dyn Queries)>,
) -> Result<(fid_geo_types::Mesh, CValue)> {
    let c = &cloud.data;
    let max_invalid = a.num("max_invalid_normal_fraction").unwrap_or(0.05);
    let h = a.num("resolution")?;
    let g = a.num("max_gap")?;
    let limit = a.num("max_deviation").unwrap_or(h / 2.);
    if !(0.0..=1.).contains(&max_invalid) || limit < 0. || c.is_empty() {
        return Err(Error::new("scan.poly.invalid_parameter"));
    }
    let budget = Budget { bytes: a.int("memory_budget_bytes").unwrap_or(Budget::default().bytes), ..Budget::default() };
    let invalid = cloud
        .sparse
        .as_ref()
        .map_or_else(|| if c.attributes().normal.is_some() { 0 } else { c.len() }, |n| n.invalid_count);
    let fraction = invalid as f64 / c.len() as f64;
    if fraction > max_invalid || fraction == 1. {
        return Err(Error::with("scan.poly.normals_insufficient", fraction.to_string()));
    }
    let mut prep = PrepParams::new(h);
    prep.smoothing = a.flag("smoothing");
    prep.sharp_edges = !a.has("sharp_edges") || a.flag("sharp_edges");
    let params = ReconParams { prep, g };
    let out = if let Some((tiles, _)) = q {
        ooc::tiled_source_with::<Scratch>(tiles, &params, budget)?
    } else if let Some(channel) = &cloud.sparse {
        ooc::tiled_source_with::<Scratch>(&Partial(c, channel), &params, budget)?
    } else {
        ooc::dense_with::<Scratch>(c, &params, budget)?
    };
    let index;
    let queries = if let Some((_, query)) = q {
        Some(query)
    } else if ooc::memory_estimate(c.len()) <= budget.bytes {
        index = PointIndex::build(c.buffer(), 1).map_err(|e| Error::new(e.code()))?;
        Some(&index as &dyn Queries)
    } else {
        None
    };
    let mut max: f64 = 0.;
    for i in 0..out.mesh.vertex_count() {
        let point = out.mesh.vertex(i).ok_or_else(bad)?;
        let squared = if let Some(queries) = queries {
            queries.knn(point, 1)?.first().ok_or_else(bad)?.dist2
        } else {
            // No full-cloud index can fit here. The representative is itself
            // a measured point unless PREP moved it. Only moved vertices
            // need a nearest-point scan.
            let source = out.report.vertex_sources[i as usize];
            if c.point(source) == Some(point) {
                continue;
            }
            let mut nearest = f64::INFINITY;
            for row in 0..c.len() {
                let p = c.point(row).ok_or_else(bad)?;
                let [x, y, z] = [0, 1, 2].map(|k| p[k] - point[k]);
                let d = (x * x + y * y) + z * z;
                if d.total_cmp(&nearest).is_lt() {
                    nearest = d;
                }
            }
            nearest
        };
        let d = fid_num::f::sqrt(squared).map_err(|_| bad())?;
        if d.total_cmp(&max).is_gt() {
            max = d;
        }
    }
    if max > limit {
        return Err(Error::with("scan.poly.fidelity_exceeded", max.to_string()));
    }
    let quality = mesh_quality(&out.mesh, DEFAULT_DEGENERATE_AREA).map_err(|e| Error::new(e.code()))?;
    let summary = fid_canon::parse_with_limits(&quality.canonical_json().map_err(|e| Error::new(e.code()))?, 65536, 8)
        .map_err(|_| bad())?;
    let report = obj([
        ("input_digest", text(cloud.digest().as_str())),
        ("resolution", CValue::Num(h)),
        ("max_gap", CValue::Num(g)),
        ("smoothing", CValue::Bool(prep.smoothing)),
        ("sharp_edges", CValue::Bool(prep.sharp_edges)),
        ("largest_deviation", CValue::Num(max)),
        ("mesh_quality", summary),
    ]);
    Ok((out.mesh, report))
}
