//! Polygonization input gate, nearest-point fidelity and quality attachment.
use super::*;
use fid_geo_dist::{Feature, MeshTarget};
use fid_geo_index::{PointIndex, PrimitiveBvh};
use fid_geo_types::Aabb;
use fid_scan_cloud::process::Queries;
use fid_scan_mesh::facing::nearest_facing;
use fid_scan_mesh::{mesh_quality, ShapeChange, Shift, DEFAULT_DEGENERATE_AREA};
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

/// Tiles that fail once the command is to stop.
struct Asking<'a>(&'a dyn TileSource, &'a Cancel);
impl TileSource for Asking<'_> {
    fn frame(&self) -> fid_geo_types::FrameRef {
        self.0.frame()
    }
    fn origin(&self) -> std::result::Result<[f64; 3], PolyError> {
        self.0.origin()
    }
    fn visit(&self, bounds: Option<&Aabb>, emit: &mut Visitor<'_>) -> std::result::Result<(), PolyError> {
        let mut seen = 0u64;
        let poll = || if self.1.is_cancelled() { Err(PolyError::Cancelled) } else { Ok(()) };
        poll()?;
        self.0.visit(bounds, &mut |id, point, normal| {
            seen += 1;
            if seen.is_multiple_of(4096) {
                poll()?;
            }
            emit(id, point, normal)
        })
    }
}

/// The points of a cloud with a normal each.
struct Whole<'a>(&'a PointCloud);
impl TileSource for Whole<'_> {
    fn frame(&self) -> fid_geo_types::FrameRef {
        self.0.frame()
    }
    fn origin(&self) -> std::result::Result<[f64; 3], PolyError> {
        Ok(self.0.aabb().map_err(|_| PolyError::Inconsistent)?.min())
    }
    fn visit(&self, bounds: Option<&Aabb>, emit: &mut Visitor<'_>) -> std::result::Result<(), PolyError> {
        for id in 0..self.0.len() {
            let p = self.0.point(id).ok_or(PolyError::Inconsistent)?;
            if bounds.is_none_or(|b| b.contains(p)) {
                emit(id, p, self.0.attributes().normal_at(id))?;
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
    let made = reconstruct(p, cloud, a, q)?;
    finish(p, vec![handle], &[cloud], made)
}

/// The mesh of `clouds` with what it lost of them.
pub(super) fn finish(p: &Project, inputs: Vec<Uuid>, clouds: &[&Cloud], made: Reconstructed) -> Result<Pending> {
    let Reconstructed { mesh, mut report, off } = made;
    let (shift, rows) = lost(p, clouds, &mesh, &off)?;
    if let CValue::Obj(report) = &mut report {
        report.extend(rows);
    }
    let change = change(&report).ok_or_else(bad)?;
    let effect = Some(Effect { change, removed_distance: 0., shifts: [shift].into() });
    Ok(Pending { inputs, outputs: vec![Element::Mesh(Box::new(mesh))], report, effect })
}

/// A checked mesh and its report.
pub(super) struct Reconstructed {
    pub mesh: fid_geo_types::Mesh,
    pub report: CValue,
    /// How far each vertex is from the nearest point of the cloud, in metres.
    off: Vec<f64>,
}

const VERTEX_DISTANCE: &str = "largest_deviation";
const POINT_DISTANCE: &str = "largest_point_distance";
const FAR: &str = "points_far_from_mesh";

fn difference(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}
fn length(v: [f64; 3]) -> Result<f64> {
    fid_num::f::sqrt(dot(v, v)).map_err(|_| bad())
}

/// How far the surface of `mesh` is from the points of `clouds` it was made from, by triangle, and the
/// members of a report that say it. `off` is the distance of every vertex from the nearest point.
///
/// A point gives its distance to the nearest triangle, for places within one of its longest edges, and
/// as much again as the point is off, up to another edge. Beside the rim there is no surface that could
/// be wrong, so a point there gives only its height above the triangle, unless it is further beside than
/// the longest edge of the mesh: then it belongs to no triangle and is counted. The nearest triangle is one
/// that faces as the point does; a point without any near it is counted too.
fn lost(
    p: &Project,
    clouds: &[&Cloud],
    mesh: &fid_geo_types::Mesh,
    off: &[f64],
) -> Result<(Shift, [(String, CValue); 2])> {
    let n = mesh.triangle_count();
    let mut shift = Shift::new(fid_geo_types::digest_mesh(mesh).into(), n)?;
    let mut longest = Vec::with_capacity(n as usize);
    let mut widest = 0.;
    let mut edges: Vec<[u64; 2]> = Vec::with_capacity(3 * n as usize);
    for (t, corners) in mesh.triangles().enumerate() {
        let [a, b, c] = corners;
        let mut most = 0.;
        for [a, b] in [[a, b], [b, c], [c, a]] {
            let (p, q) = (mesh.vertex(a).ok_or_else(bad)?, mesh.vertex(b).ok_or_else(bad)?);
            let len = length(difference(p, q))?;
            most = if len > most { len } else { most };
            edges.push(if a < b { [a, b] } else { [b, a] });
        }
        widest = if most > widest { most } else { widest };
        longest.push(most);
        for v in corners {
            let d = off.get(v as usize).copied().unwrap_or(0.);
            shift.raise(t as u64, d, most + d);
        }
    }
    edges.sort_unstable();
    let rim: Vec<[u64; 2]> = edges.chunk_by(|a, b| a == b).filter(|e| e.len() == 1).map(|e| e[0]).collect();
    drop(edges);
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
    let ids: Vec<u64> = (0..n).collect();
    let bvh = PrimitiveBvh::build(mesh, &ids, 1).map_err(|e| Error::new(e.code()))?;
    let target = MeshTarget::new(mesh, &bvh).map_err(|e| Error::new(e.code()))?;
    let mut most = 0.;
    let mut far = 0u64;
    for c in clouds {
        for i in 0..c.data.len() {
            if i.is_multiple_of(4096) && p.cancel.is_cancelled() {
                return Err(PolyError::Cancelled.into());
            }
            let q = c.data.point(i).ok_or_else(bad)?;
            // In a thin wall the other side may be nearer than the surface that the point is of.
            let Some(h) = nearest_facing(&target, &bvh, q, c.normal_at(i), 4. * widest)? else {
                far += 1;
                continue;
            };
            far += u64::from(!h.facing);
            let edge = longest.get(h.tri as usize).copied().ok_or_else(bad)?;
            let (mut height, mut beside) = (h.dist, 0.);
            if h.dist > 0. && on_rim(h.tri, h.feature).ok_or_else(bad)? {
                let t = mesh.triangle(h.tri).ok_or_else(bad)?;
                let [a, b, c] = t.map(|v| mesh.vertex(v).unwrap_or_default());
                let (u, v) = (difference(b, a), difference(c, a));
                let normal = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                let size = length(normal)?;
                if size > 0. {
                    height = dot(difference(q, h.foot), normal).abs() / size;
                    let rest = h.dist * h.dist - height * height;
                    beside = if rest > 0. { fid_num::f::sqrt(rest).map_err(|_| bad())? } else { 0. };
                }
                if beside > widest {
                    far += 1;
                    continue;
                }
            }
            most = if height > most { height } else { most };
            shift.raise(h.tri, height, beside + edge + if height < edge { height } else { edge });
        }
    }
    Ok((shift, [(POINT_DISTANCE.into(), CValue::Num(most)), (FAR.into(), CValue::Num(far as f64))]))
}

/// What meshing did to the shape, from its report.
fn change(report: &CValue) -> Option<ShapeChange> {
    let CValue::Obj(o) = report else { return None };
    let number = |k: &str| if let Some(CValue::Num(v)) = o.get(k) { Some(*v) } else { None };
    let (vertices, points) = (number(VERTEX_DISTANCE)?, number(POINT_DISTANCE)?);
    Some(ShapeChange {
        max_displacement: if points > vertices { points } else { vertices },
        removed_points: number(FAR)? as u64,
        ..Default::default()
    })
}

/// The checked mesh of one cloud, and its report. Also the last step of `mesh.polygonize_scans`.
pub(super) fn reconstruct(
    project: &Project,
    cloud: &Cloud,
    a: &Args,
    q: Option<(&dyn TileSource, &dyn Queries)>,
) -> Result<Reconstructed> {
    let c = &cloud.data;
    let max_invalid = a.num_or_default("mesh.polygonize_cloud", "max_invalid_normal_fraction")?;
    let h = a.num("resolution")?;
    let g = a.num("max_gap")?;
    let limit = a.num("max_deviation").unwrap_or(h / 2.);
    if !(0.0..=1.).contains(&max_invalid) || limit < 0. || c.is_empty() {
        return Err(Error::with(
            "scan.poly.invalid_parameter",
            "--max-invalid-normal-fraction is from 0 to 1, --max-deviation at least 0, and the cloud needs points"
                .into(),
        ));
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
    let cancel = &project.cancel;
    let out = if let Some((tiles, _)) = q {
        ooc::tiled_source_with::<Scratch>(&Asking(tiles, cancel), &params, budget)?
    } else if let Some(channel) = &cloud.sparse {
        ooc::tiled_source_with::<Scratch>(&Asking(&Partial(c, channel), cancel), &params, budget)?
    } else if ooc::memory_estimate(c.len()) <= budget.bytes {
        // Small enough to be quick.
        ooc::dense_with::<Scratch>(c, &params, budget)?
    } else {
        ooc::tiled_source_with::<Scratch>(&Asking(&Whole(c), cancel), &params, budget)?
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
    let mut off = vec![0.; out.mesh.vertex_count() as usize];
    for i in 0..out.mesh.vertex_count() {
        if i.is_multiple_of(64) && cancel.is_cancelled() {
            return Err(PolyError::Cancelled.into());
        }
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
        off[i as usize] = d;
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
    Ok(Reconstructed { mesh: out.mesh, report, off })
}
