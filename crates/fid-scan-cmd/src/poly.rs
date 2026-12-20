//! Polygonization input gate, nearest-point fidelity and quality attachment.
use super::*;
use fid_geo_index::PointIndex;
use fid_geo_types::Aabb;
use fid_scan_cloud::process::Queries;
use fid_scan_mesh::{mesh_quality, DEFAULT_DEGENERATE_AREA};
use fid_scan_poly::{
    ooc::{self, Budget, TileIndex},
    PolyError, PrepParams, ReconParams,
};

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
    ],
};
impl From<PolyError> for Error {
    fn from(e: PolyError) -> Self {
        Self::with(e.code(), e.to_string())
    }
}
impl<S: fid_geo_ooc::ChunkStore> TileIndex for cloud::Index<'_, S> {
    fn query(&self, b: &Aabb) -> std::result::Result<Vec<u64>, PolyError> {
        self.0.in_box(b).map_err(|e| PolyError::View { code: e.code() })
    }
}
pub(super) fn run(p: &Project, a: &Args, q: Option<(&dyn TileIndex, &dyn Queries)>) -> Result<Pending> {
    let handle = a.id("cloud")?;
    let cloud = p.cloud(handle)?;
    let c = &cloud.data;
    let max_invalid = a.num("max_invalid_normal_fraction").unwrap_or(0.05);
    let h = a.num("resolution")?;
    let g = a.num("max_gap")?;
    let limit = a.num("max_deviation").unwrap_or(h / 2.);
    if !(0.0..=1.).contains(&max_invalid) || limit < 0. || c.is_empty() {
        return Err(Error::new("scan.poly.invalid_parameter"));
    }
    let valid: Vec<_> = (0..c.len())
        .map(|i| cloud.sparse.as_ref().map_or_else(|| c.attributes().normal.is_some(), |n| n.valid.get(i)))
        .collect();
    let fraction = valid.iter().filter(|v| !**v).count() as f64 / c.len() as f64;
    if fraction > max_invalid || fraction == 1. {
        return Err(Error::with("scan.poly.normals_insufficient", fraction.to_string()));
    }
    // Dense scratch layout is used only behind the mask. Invalid entries never
    // participate in PREP, and no fabricated normal is stored on an element.
    let dense;
    let c = if let Some(n) = &cloud.sparse {
        let mut attrs = c.attributes().clone();
        attrs.normal = Some(std::array::from_fn(|k| n.vectors.iter().map(|v| v.unwrap_or([0., 0., 1.])[k]).collect()));
        dense = PointCloud::new(c.frame(), c.buffer().clone(), attrs).map_err(|_| bad())?;
        &dense
    } else {
        c
    };
    let mut prep = PrepParams::new(h);
    prep.smoothing = a.flag("smoothing");
    prep.sharp_edges = !a.has("sharp_edges") || a.flag("sharp_edges");
    let params = ReconParams { prep, g };
    let out = if let Some((tiles, _)) = q {
        ooc::tiled(c, &valid, &params, 32, tiles)?
    } else {
        ooc::reconstruct(c, &valid, &params, Budget::default())?
    };
    let index;
    let queries = if let Some((_, query)) = q {
        query
    } else {
        index = PointIndex::build(c.buffer(), 1).map_err(|e| Error::new(e.code()))?;
        &index
    };
    let mut max: f64 = 0.;
    for i in 0..out.mesh.vertex_count() {
        let hits = queries.knn(out.mesh.vertex(i).ok_or_else(bad)?, 1)?;
        let d = fid_num::f::sqrt(hits.first().ok_or_else(bad)?.dist2).map_err(|_| bad())?;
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
    Ok(Pending { inputs: vec![handle], outputs: vec![Element::Mesh(Box::new(out.mesh))], report })
}
