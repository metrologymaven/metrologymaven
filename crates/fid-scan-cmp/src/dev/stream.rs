//! Block-wise CPU comparison. Point sources are full-resolution and must
//! enumerate every original index exactly once in ascending order.
use super::*;
use fid_geo_frame::Transform;
use fid_geo_index::PointTree;
use fid_geo_types::{PointBuffer, PointCloud, PointSource};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
#[derive(Debug)]
pub struct OrientedCloud {
    pub(super) frame: FrameRef,
    points: PointBuffer,
    normals: Vec<V3>,
    index: Arc<PointTree>,
    /// How far each point is from its fourth neighbour, squared, as bits; [`UNKNOWN`] until somebody asks. Whoever
    /// works it out gets the same, so the order does not matter.
    spacing: Vec<AtomicU64>,
}
/// No square of a distance: a NaN.
const UNKNOWN: u64 = u64::MAX;
fn unknown(n: usize) -> Vec<AtomicU64> {
    (0..n).map(|_| AtomicU64::new(UNKNOWN)).collect()
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudError {
    Invalid,
    Missing,
    Index,
}
impl CloudError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Missing => "scan.cmp.reference_normals_missing",
            Self::Invalid | Self::Index => "scan.cmp.invalid_parameter",
        }
    }
}
impl OrientedCloud {
    pub fn new(cloud: &PointCloud, valid: Option<&[bool]>, min_fraction: f64) -> Result<Self, CloudError> {
        if !(0.0..=1.).contains(&min_fraction) || valid.is_some_and(|v| v.len() as u64 != cloud.len()) {
            return Err(CloudError::Invalid);
        }
        let mut pts = Vec::new();
        let mut normals = Vec::new();
        for i in 0..cloud.len() {
            if valid.is_some_and(|v| !v[i as usize]) {
                continue;
            }
            if let Some(n) = cloud.attributes().normal_at(i) {
                pts.push(cloud.point(i).ok_or(CloudError::Invalid)?);
                normals.push(n);
            }
        }
        if pts.is_empty() || (pts.len() as f64) / (cloud.len() as f64) < min_fraction {
            return Err(CloudError::Missing);
        }
        let points = PointBuffer::from_points(&pts);
        let index = Arc::new(PointTree::build(&points, 1).map_err(|_| CloudError::Index)?);
        Ok(Self { frame: cloud.frame(), spacing: unknown(normals.len()), points, normals, index })
    }
    /// As [`OrientedCloud::new`] for a cloud whose every point has a normal, with the index of its points
    /// that somebody built before. The answers are the same.
    pub fn with_index(cloud: &PointCloud, index: Arc<PointTree>) -> Result<Self, CloudError> {
        if cloud.is_empty() || index.len() != cloud.len() {
            return Err(CloudError::Index);
        }
        let normals: Option<Vec<V3>> = (0..cloud.len()).map(|i| cloud.attributes().normal_at(i)).collect();
        let normals = normals.ok_or(CloudError::Missing)?;
        let spacing = unknown(normals.len());
        Ok(Self { frame: cloud.frame(), points: cloud.buffer().clone(), normals, index, spacing })
    }
    /// How far point `i` is from its fourth neighbour, squared.
    fn spacing2(&self, i: u64) -> Result<f64, PointError> {
        let known = self.spacing.get(i as usize).ok_or(PointError::Inconsistent)?;
        let bits = known.load(Ordering::Relaxed);
        if bits != UNKNOWN {
            return Ok(f64::from_bits(bits));
        }
        let q = self.points.point(i).ok_or(PointError::Inconsistent)?;
        let near = self.index.knn(&self.points, q, 5).map_err(|_| PointError::Inconsistent)?;
        let far = near.last().map_or(0.0, |r| r.dist2);
        known.store(far.to_bits(), Ordering::Relaxed);
        Ok(far)
    }
    pub(super) fn compare(&self, p: &V3, normal: Option<&V3>, params: &DevParams) -> Result<AtFoot, PointError> {
        let hits = self.index.knn(&self.points, *p, 1).map_err(|_| PointError::Inconsistent)?;
        let hit = hits.first().ok_or(PointError::Inconsistent)?;
        let distance = fid_num::f::sqrt(hit.dist2).map_err(|_| PointError::NonFinite)?;
        if distance > params.max_distance {
            return Ok((DevResult::NoMatch(NoMatchReason::BeyondDistance), None));
        }
        let q = self.points.point(hit.index).ok_or(PointError::Inconsistent)?;
        let n = *self.normals.get(hit.index as usize).ok_or(PointError::Inconsistent)?;
        let mut side = Side::Normal(n);
        if params.method == Method::Normal {
            // The tangent plane of the nearest point says nothing further beside it than its neighbours are.
            let height = dot(&sub(p, &q), &n);
            if hit.dist2 - height * height > self.spacing2(hit.index)? {
                side = Side::Border(n);
            }
        }
        let foot = Foot { point: q, distance, side };
        at_foot(p, normal, &foot, params, || {
            Ok(if dot(&sub(p, &q), &n) < 0. { SignStatus::Inside } else { SignStatus::Outside })
        })
    }
}
pub struct Alignment {
    pub from: FrameRef,
    pub to: FrameRef,
    pub transform: Transform,
}
pub struct Actual<'a> {
    pub source: &'a mut dyn PointSource,
    pub normal: &'a dyn Fn(u64) -> Option<V3>,
    pub included: &'a dyn Fn(u64) -> bool,
    pub alignment: Alignment,
}
pub fn surface(
    actual: Actual<'_>,
    nominal: NominalRef<'_, '_>,
    prov: FieldProvenance,
    config: &BatchConfig,
    cancel: &AtomicBool,
) -> Result<DeviationField, DevError> {
    let err = DevError::InvalidParameter { name: "point_source" };
    require_same_frame_ref(actual.source.frame(), actual.alignment.from).map_err(DevError::FrameMismatch)?;
    require_same_frame_ref(nominal.frame(), actual.alignment.to).map_err(DevError::FrameMismatch)?;
    let params = DevParams::of(&prov);
    params.check()?;
    if prov.nominal_kind != nominal.kind() || prov.algorithm_id.to_string() != params.method.algorithm() {
        return Err(DevError::InvalidParameter { name: "provenance" });
    }
    let mut builder =
        FieldBuilder::new(usize::try_from(actual.source.len()).map_err(|_| DevError::WorkerFailed)?, prov)
            .map_err(DevError::Field)?;
    if let Some(rule) = nominal.sign_rule() {
        builder.actual(rule).map_err(DevError::Field)?;
    }
    let compared = (0..actual.source.len()).filter(|&i| (actual.included)(i)).count();
    let mut next = 0;
    while let Some(block) = actual.source.next_block() {
        if cancel.load(core::sync::atomic::Ordering::Relaxed) {
            return Err(DevError::Cancelled);
        }
        let b = block.map_err(|_| DevError::WorkerFailed)?;
        let n = b.original_index.len();
        if n == 0 || n != b.x.len() || n != b.y.len() || n != b.z.len() {
            return Err(err);
        }
        let mut selected = Vec::new();
        let mut positions = Vec::new();
        for (k, &i) in b.original_index.iter().enumerate() {
            if next != i || i >= actual.source.len() {
                return Err(err);
            }
            next += 1;
            if !(actual.included)(i) {
                builder.set(i as usize, DevResult::Excluded).map_err(DevError::Field)?;
                continue;
            }
            let p = actual
                .alignment
                .transform
                .apply_point(&[b.x[k], b.y[k], b.z[k]])
                .map_err(|_| DevError::NonFinite { index: i })?;
            if !in_range(&p) {
                return Err(DevError::QueryOutOfRange { index: i });
            }
            let normal = (actual.normal)(i)
                .map(|n| actual.alignment.transform.apply_dir(&n).map_err(|_| DevError::InvalidNormal))
                .transpose()?;
            if normal.is_some_and(|n| !is_unit_normal(n)) {
                return Err(DevError::InvalidNormal);
            }
            selected.push(i as usize);
            positions.push((p, normal));
        }
        let place = |i: usize| selected.get(i).copied().unwrap_or(usize::MAX);
        evaluate_into(&mut builder, positions.len(), compared, config, cancel, place, |i| {
            let (point, n) = positions.get(i).ok_or(PointError::Inconsistent)?;
            evaluate(point, n.as_ref(), &nominal, &params)
        })?;
    }
    builder.finish().map_err(DevError::Field)
}
