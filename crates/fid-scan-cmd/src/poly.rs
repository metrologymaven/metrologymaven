//! Polygonization input gate, nearest-point fidelity and quality attachment.
use super::*;
use fid_geo_dist::{Feature, MeshProjection, MeshQuery, MeshTarget};
use fid_geo_index::{PointIndex, PrimitiveBvh};
use fid_geo_types::Aabb;
use fid_scan_cloud::process::Queries;
use fid_scan_mesh::{mesh_quality, ShapeChange, DEFAULT_DEGENERATE_AREA};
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
    let cloud = p.cloud(handle)?;
    let (mesh, mut rows) = reconstruct(cloud, a, q)?;
    if let CValue::Obj(rows) = &mut rows {
        rows.extend(lost(p, &[cloud], &mesh)?);
    }
    Ok(Pending { inputs: vec![handle], outputs: vec![Element::Mesh(Box::new(mesh))], report: rows })
}

const VERTEX_DISTANCE: &str = "largest_deviation";
const POINT_DISTANCE: &str = "largest_point_distance";
const BESIDE: &str = "points_beside_mesh";

/// The shape that `mesh` lost, as members of a report: the largest distance in metres of a point of
/// `clouds` from it, and the number of points beside it. Those are nearest to its rim, where it has no
/// surface that could be wrong.
pub(super) fn lost(p: &Project, clouds: &[&Cloud], mesh: &fid_geo_types::Mesh) -> Result<[(String, CValue); 2]> {
    let mut edges: Vec<[u64; 2]> = mesh
        .triangles()
        .flat_map(|[a, b, c]| [[a, b], [b, c], [c, a]])
        .map(|[a, b]| if a < b { [a, b] } else { [b, a] })
        .collect();
    edges.sort_unstable();
    let rim: Vec<[u64; 2]> = edges.chunk_by(|a, b| a == b).filter(|e| e.len() == 1).map(|e| e[0]).collect();
    let corners: BTreeSet<u64> = rim.iter().flatten().copied().collect();
    let on_rim = |tri: u64, feature: Feature| -> Option<bool> {
        let t = mesh.triangle(tri)?;
        let at = |i: u8| t.get(usize::from(i % 3)).copied();
        Some(match feature {
            Feature::Interior => false,
            Feature::Vertex(i) => corners.contains(&at(i)?),
            Feature::Edge(i) => {
                let (a, b) = (at(i)?, at(i + 1)?);
                rim.binary_search(&if a < b { [a, b] } else { [b, a] }).is_ok()
            }
        })
    };
    let ids: Vec<u64> = (0..mesh.triangle_count()).collect();
    let bvh = PrimitiveBvh::build(mesh, &ids, 1).map_err(|e| Error::new(e.code()))?;
    let target = MeshTarget::new(mesh, &bvh).map_err(|e| Error::new(e.code()))?;
    let query = MeshQuery { max_distance: None, subset: None };
    let mut most = 0.;
    let mut beside = 0u64;
    for c in clouds {
        for i in 0..c.data.len() {
            if i.is_multiple_of(4096) && p.cancel.is_cancelled() {
                return Err(PolyError::Cancelled.into());
            }
            let q = c.data.point(i).ok_or_else(bad)?;
            if let MeshProjection::Hit(h) = target.closest(q, &query).map_err(|e| Error::new(e.code()))? {
                if h.dist > 0. && on_rim(h.tri, h.feature).ok_or_else(bad)? {
                    beside += 1;
                } else if h.dist > most {
                    most = h.dist;
                }
            }
        }
    }
    Ok([(POINT_DISTANCE.into(), CValue::Num(most)), (BESIDE.into(), CValue::Num(beside as f64))])
}

/// What meshing did to the shape, from its report; `None` for the report of another command.
pub(super) fn change(report: &CValue) -> Option<ShapeChange> {
    let CValue::Obj(o) = report else { return None };
    let number = |k: &str| if let Some(CValue::Num(v)) = o.get(k) { Some(*v) } else { None };
    let (vertices, points) = (number(VERTEX_DISTANCE)?, number(POINT_DISTANCE)?);
    Some(ShapeChange {
        max_displacement: if points > vertices { points } else { vertices },
        removed_points: number(BESIDE)? as u64,
        ..Default::default()
    })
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
        (VERTEX_DISTANCE, CValue::Num(max)),
        ("mesh_quality", summary),
    ]);
    Ok((out.mesh, report))
}
