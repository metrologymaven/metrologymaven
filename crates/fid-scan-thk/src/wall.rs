//! The measured surface both wall-thickness methods read.
//!
//! # A mesh
//!
//! The points are the vertices. Vertices with identical coordinates count as one, so a triangle soup
//! works. The outward normal of a vertex is the sum of the unit normals of its measured triangles,
//! weighted with their angles there. A vertex without a measured triangle, or without a normal, is
//! `EXCLUDED`. Synthesized triangles (hole fills) are never measured data: they give no normal and
//! no value, but a ray that meets one first stops there (REQ-SCAN.THK.RAY-005).
//!
//! # An oriented cloud
//!
//! The points and their normals. A point without a normal is `EXCLUDED`. Points whose normal is
//! less than a right angle from that of the start point belong to the side it lies on and are never
//! its opposite surface.

use crate::field::{Outcome, ThicknessFieldBuilder};
use crate::ThkError;
use fid_geo_dist::batch::{map_indexed, BatchConfig, MapError};
use fid_geo_index::{PointTree, PrimitiveBvh};
use fid_geo_types::{Mesh, PointBuffer, PointCloud};
use std::sync::atomic::AtomicBool;

pub(crate) type V3 = [f64; 3];

/// Asked between blocks of points; `true` ends the run with `scan.thk.cancelled`.
pub type Cancel<'a> = &'a dyn Fn() -> bool;
/// Points between two questions.
const CHUNK: usize = 1 << 14;

pub(crate) fn sub(a: &V3, b: &V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
pub(crate) fn dot(a: &V3, b: &V3) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}
pub(crate) fn cross(a: &V3, b: &V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub(crate) fn along(a: &V3, k: f64, b: &V3) -> V3 {
    [a[0] + k * b[0], a[1] + k * b[1], a[2] + k * b[2]]
}
pub(crate) fn unit(v: &V3) -> Option<V3> {
    let len = fid_num::red::norm2(v).ok()?;
    (len > 0.0).then(|| v.map(|x| x / len))
}
/// The angle between two unit vectors in radians.
pub(crate) fn angle(a: &V3, b: &V3) -> Option<f64> {
    fid_num::f::acos(fid_num::f::total_clamp(dot(a, b), -1.0, 1.0).ok()?).ok()
}

/// Parameters of the wall methods; lengths in metres, the angle in radians.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WallParams {
    pub max_thickness: f64,
    /// Largest angle between the ray and the outward normal of the surface it hits.
    pub max_angle: f64,
    /// Hits no further than this from the start point are ignored.
    pub epsilon: f64,
    /// Radius of the ray corridor through a cloud.
    pub corridor: Option<f64>,
    /// The ball has converged when its radius changes by less than this.
    pub tolerance: f64,
}

impl WallParams {
    pub const DEFAULT_MAX_ANGLE: f64 = 0.35;
    pub const DEFAULT_EPSILON: f64 = 1e-6;
    pub const DEFAULT_TOLERANCE: f64 = 1e-9;

    pub fn new(max_thickness: f64) -> WallParams {
        WallParams {
            max_thickness,
            max_angle: Self::DEFAULT_MAX_ANGLE,
            epsilon: Self::DEFAULT_EPSILON,
            corridor: None,
            tolerance: Self::DEFAULT_TOLERANCE,
        }
    }

    pub(crate) fn check(&self) -> Result<(), ThkError> {
        let positive = |v: f64| v.is_finite() && v > 0.0;
        if !positive(self.max_thickness) {
            return Err(ThkError::BadParameter("max_thickness"));
        }
        if !(0.0..=core::f64::consts::PI).contains(&self.max_angle) {
            return Err(ThkError::BadParameter("max_angle"));
        }
        if !(self.epsilon >= 0.0 && self.epsilon < self.max_thickness) {
            return Err(ThkError::BadParameter("epsilon"));
        }
        if !positive(self.tolerance) {
            return Err(ThkError::BadParameter("tolerance"));
        }
        if self.corridor.is_some_and(|r| !positive(r)) {
            return Err(ThkError::BadParameter("corridor"));
        }
        Ok(())
    }
}

/// A mesh with its triangle tree and vertex normals.
pub(crate) struct MeshSurface<'a> {
    pub(crate) mesh: &'a Mesh,
    pub(crate) bvh: PrimitiveBvh,
    /// Per vertex: the lowest vertex with the same coordinates.
    same: Vec<u64>,
    pub(crate) synthesized: Vec<bool>,
}

impl MeshSurface<'_> {
    pub(crate) fn corners(&self, t: u64) -> Option<([V3; 3], [u64; 3])> {
        let ids = self.mesh.triangle(t)?;
        Some(([self.mesh.vertex(ids[0])?, self.mesh.vertex(ids[1])?, self.mesh.vertex(ids[2])?], ids))
    }
    /// Whether one of the triangle's corners `ids` lies at the start vertex.
    pub(crate) fn touches(&self, ids: &[u64; 3], start: usize) -> bool {
        let at = self.same.get(start);
        ids.iter().any(|&v| self.same.get(v as usize) == at)
    }
}

/// A cloud with its point tree.
pub(crate) struct CloudSurface {
    pub(crate) points: PointBuffer,
    pub(crate) tree: PointTree,
}

pub(crate) enum Kind<'a> {
    Mesh(MeshSurface<'a>),
    Cloud(CloudSurface),
}

/// The surface, one outward normal per point (`None` is `EXCLUDED`).
pub struct SurfaceView<'a> {
    pub(crate) kind: Kind<'a>,
    normals: Vec<Option<V3>>,
}

impl<'a> SurfaceView<'a> {
    /// `synthesized(t)` tells whether triangle `t` was made by a hole fill.
    pub fn mesh(mesh: &'a Mesh, synthesized: &dyn Fn(u64) -> bool) -> Result<SurfaceView<'a>, ThkError> {
        let n = mesh.vertex_count();
        let bits = |i: u64| mesh.vertex(i).map(|p| p.map(|x| (x + 0.0).to_bits()));
        let mut order: Vec<u64> = (0..n).collect();
        order.sort_unstable_by(|&a, &b| bits(a).cmp(&bits(b)).then(a.cmp(&b)));
        let mut same: Vec<u64> = (0..n).collect();
        let mut first = None;
        for &i in &order {
            match first {
                Some(f) if bits(f) == bits(i) => {
                    if let Some(s) = same.get_mut(i as usize) {
                        *s = f;
                    }
                }
                _ => first = Some(i),
            }
        }
        let synthesized: Vec<bool> = (0..mesh.triangle_count()).map(synthesized).collect();
        let mut sums = vec![[0.0; 3]; n as usize];
        for (t, made) in mesh.triangles().zip(&synthesized) {
            if *made {
                continue;
            }
            let corner = |k: usize| mesh.vertex(t[k]).ok_or(ThkError::Surface("vertex index"));
            let p = [corner(0)?, corner(1)?, corner(2)?];
            let Some(normal) = unit(&cross(&sub(&p[1], &p[0]), &sub(&p[2], &p[0]))) else { continue };
            for k in 0..3 {
                let (a, b) = (unit(&sub(&p[(k + 1) % 3], &p[k])), unit(&sub(&p[(k + 2) % 3], &p[k])));
                let weight = a.zip(b).and_then(|(a, b)| angle(&a, &b)).unwrap_or(0.0);
                let at = same.get(t[k] as usize).copied().unwrap_or(0) as usize;
                if let Some(s) = sums.get_mut(at) {
                    *s = along(s, weight, &normal);
                }
            }
        }
        let normals = same.iter().map(|&s| sums.get(s as usize).and_then(unit)).collect();
        let ids: Vec<u64> = (0..mesh.triangle_count()).collect();
        let bvh = PrimitiveBvh::build(mesh, &ids, 1).map_err(|e| ThkError::Surface(e.code()))?;
        Ok(SurfaceView { kind: Kind::Mesh(MeshSurface { mesh, bvh, same, synthesized }), normals })
    }

    /// `normal(i)` is the outward unit normal of point `i`, if it has one. Fails
    /// `scan.thk.no_normals` when no point has one.
    pub fn cloud(cloud: &PointCloud, normal: &dyn Fn(u64) -> Option<V3>) -> Result<SurfaceView<'a>, ThkError> {
        let normals: Vec<Option<V3>> = (0..cloud.len()).map(|i| normal(i).and_then(|n| unit(&n))).collect();
        if normals.iter().all(Option::is_none) {
            return Err(ThkError::NoNormals);
        }
        let points = cloud.buffer().clone();
        let tree = PointTree::build(&points, 1).map_err(|e| ThkError::Surface(e.code()))?;
        Ok(SurfaceView { kind: Kind::Cloud(CloudSurface { points, tree }), normals })
    }

    /// The number of points a field of this surface has.
    pub fn len(&self) -> usize {
        self.normals.len()
    }
    pub fn is_empty(&self) -> bool {
        self.normals.is_empty()
    }
    /// The outward unit normal the methods use at point `i`.
    pub fn normal(&self, i: usize) -> Option<V3> {
        self.normals.get(i).copied().flatten()
    }
    pub(crate) fn point(&self, i: usize) -> Option<V3> {
        match &self.kind {
            Kind::Mesh(m) => m.mesh.vertex(i as u64),
            Kind::Cloud(c) => c.points.point(i as u64),
        }
    }

    /// Runs `measure(index, point, outward normal)` for every selected point.
    pub(crate) fn each(
        &self,
        selection: Option<&[bool]>,
        config: &BatchConfig,
        cancel: Cancel<'_>,
        out: &mut ThicknessFieldBuilder,
        measure: impl Fn(usize, &V3, &V3) -> Result<Outcome, ThkError> + Sync,
    ) -> Result<(), ThkError> {
        if selection.is_some_and(|s| s.len() != self.len()) {
            return Err(ThkError::BadRegion);
        }
        let mut start = 0;
        while start < self.len() {
            if cancel() {
                return Err(ThkError::Cancelled);
            }
            let count = (self.len() - start).min(CHUNK);
            self.chunk(start, count, selection, config, out, &measure)?;
            start += count;
        }
        Ok(())
    }

    fn chunk(
        &self,
        start: usize,
        count: usize,
        selection: Option<&[bool]>,
        config: &BatchConfig,
        out: &mut ThicknessFieldBuilder,
        measure: &(impl Fn(usize, &V3, &V3) -> Result<Outcome, ThkError> + Sync),
    ) -> Result<(), ThkError> {
        let results = map_indexed(count, Outcome::Excluded, config, &AtomicBool::new(false), |k| {
            let i = start + k;
            if selection.is_some_and(|s| s.get(i) != Some(&true)) {
                return Ok(Outcome::Excluded);
            }
            match (self.point(i), self.normal(i)) {
                (Some(p), Some(n)) => measure(i, &p, &n),
                _ => Ok(Outcome::Excluded),
            }
        })
        .map_err(|e| match e {
            MapError::Item { error, .. } => error,
            MapError::Cancelled => ThkError::Cancelled,
            MapError::InvalidThreads { .. } => ThkError::BadParameter("threads"),
            MapError::InvalidBlockSize { .. } => ThkError::BadParameter("block"),
            _ => ThkError::Surface("worker"),
        })?;
        for (i, r) in results.into_iter().enumerate() {
            out.outcome(start + i, r)?;
        }
        Ok(())
    }
}
