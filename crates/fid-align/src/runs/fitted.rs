//! Whether a scan lies on its reference (REQ-ALN.BFIT.ICP.CMD-007). That a fit has settled does not say it: a fit from a
//! start on the wrong side ends just as quietly, with walls of the scan on other walls.
//!
//! Two things are looked at, on points spread over the whole scan, none left out:
//!
//! - **Turned:** the surface of the scan at the point, from its neighbours, and the reference at the foot look in
//!   different directions. A bump, a warp or wear turn a surface by a few degrees; a wrong position puts it on another
//!   face.
//! - **Far:** the distance is large against the size of the scan.

use crate::workspace::{text, EditError, R};
use fid_align_solve::{correspond, CorrOptions, CorrReason, Reference};
use fid_geo_frame::{Rigid, Transform};
use fid_geo_index::PointIndex;
use fid_geo_types::{FrameRef, PointSet};
use fid_num::la::{sym_eig, Mat};
use std::sync::atomic::AtomicBool;

fn refused(code: &str, message: &str) -> EditError {
    EditError::with(code, text(message))
}

/// Points that are looked at.
const LOOKED_AT: u64 = 2_000;
const NEIGHBOURS: usize = 13;
/// The neighbours lie in a plane when they are this much flatter than wide.
const FLAT: f64 = 0.1;

/// The cosine of 30 degrees. `[unverified]`, as all limits here: chosen on 1,289 fits of seven made-up parts, not on
/// scans of real ones.
const ELSEWHERE: f64 = 0.866_025_403_784_438_6;
/// A distance above this part of the size of the scan is far.
const FAR: f64 = 2e-3;
/// More than this part of the points on a face that looks elsewhere, or far away, is a poor fit.
const TURNED_POOR: f64 = 0.02;
const FAR_POOR: f64 = 0.2;
/// Fewer points with a direction of their own do not tell.
const FEWEST: usize = 50;

/// What was found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fitted {
    /// Points looked at that have a place on the reference.
    pub points: usize,
    /// Those whose neighbours show a direction.
    pub directed: usize,
    /// Of those with a direction of their own, the part whose foot looks elsewhere.
    pub turned: f64,
    /// The part that is far away.
    pub far: f64,
    pub rms_m: f64,
    /// The diagonal of the box around the points.
    pub size_m: f64,
    /// The scatter of the points against their neighbours, the median.
    pub noise_m: f64,
}

/// Looks at the points `of` of `cloud`, all without it, where `pose` puts them on the faces `patches` of `target`.
pub fn look(
    (cloud, of): (&PointSet, Option<&[u64]>),
    (target, frame, patches): (Reference<'_, '_, '_>, FrameRef, Option<&[u64]>),
    pose: &Rigid,
    stop: &AtomicBool,
) -> R<Fitted> {
    let failed = |e: String| refused("not_judged", &e);
    let n = of.map_or(cloud.len(), |of| of.len() as u64);
    let step = (n / LOOKED_AT).max(1) as usize;
    let index = PointIndex::build(cloud.buffer(), 1).map_err(|e| failed(e.to_string()))?;
    let (mut points, mut normals, mut noise) = (Vec::new(), Vec::new(), Vec::new());
    for i in (0..n).step_by(step) {
        let i = of.map_or(Some(i), |of| of.get(i as usize).copied());
        let Some(p) = i.and_then(|i| cloud.point(i)) else { continue };
        let near = index.knn(p, NEIGHBOURS).map_err(|e| failed(e.to_string()))?;
        let near: Vec<_> = near.iter().filter_map(|x| cloud.point(x.index)).collect();
        let plane = plane_of(&near);
        if let Some((_, scatter)) = plane {
            noise.push(scatter);
        }
        points.push(Transform::Rigid(*pose).apply_point(&p).map_err(|e| failed(e.to_string()))?);
        normals.push(plane.map(|(d, _)| turn(pose, d)));
    }
    let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for p in &points {
        low = [low[0].min(p[0]), low[1].min(p[1]), low[2].min(p[2])];
        high = [high[0].max(p[0]), high[1].max(p[1]), high[2].max(p[2])];
    }
    let size_m = length([high[0] - low[0], high[1] - low[1], high[2] - low[2]]);
    let set = PointSet::from_points(frame, &points).map_err(|e| failed(e.to_string()))?;
    let options = CorrOptions { max_distance: None, patches, threads: 1 };
    let found = correspond(&set, target, &options, stop).map_err(|e| refused(e.code(), &e.to_string()))?;
    let c = found.correspondences();
    let (mut seen, mut far, mut with, mut turned, mut sum) = (0usize, 0usize, 0usize, 0usize, 0.0);
    for (i, reason) in c.reason.iter().enumerate() {
        let (true, Some(d)) = (matches!(reason, CorrReason::Hit | CorrReason::NormalUndefined(_)), c.dist.get(i))
        else {
            continue;
        };
        seen += 1;
        sum += d * d;
        far += usize::from(d.abs() > FAR * size_m);
        if let (Some(Some(own)), CorrReason::Hit, Some(foot)) = (normals.get(i), reason, c.normal.get(i)) {
            with += 1;
            turned += usize::from((own[0] * foot[0] + own[1] * foot[1] + own[2] * foot[2]).abs() < ELSEWHERE);
        }
    }
    let part = |a: usize, of: usize| if of == 0 { 0.0 } else { a as f64 / of as f64 };
    noise.sort_by(f64::total_cmp);
    Ok(Fitted {
        points: seen,
        directed: with,
        turned: part(turned, with),
        far: part(far, seen),
        rms_m: fid_num::f::sqrt(sum / seen.max(1) as f64).unwrap_or(0.0),
        size_m,
        noise_m: noise.get(noise.len() / 2).copied().unwrap_or(0.0),
    })
}

impl Fitted {
    /// Whether the scan lies badly on its reference; `None` when too few points show a direction to tell, and none are
    /// far either.
    pub fn poor(&self) -> Option<bool> {
        let far = self.far > FAR_POOR;
        if self.directed < FEWEST {
            return far.then_some(true);
        }
        Some(far || self.turned > TURNED_POOR)
    }
}

fn length(v: [f64; 3]) -> f64 {
    fid_num::f::sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).unwrap_or(0.0)
}
fn turn(pose: &Rigid, d: [f64; 3]) -> [f64; 3] {
    pose.r().map(|r| r[0] * d[0] + r[1] * d[1] + r[2] * d[2])
}
/// The direction across the points and how far they scatter in it, when they lie in a plane.
fn plane_of(points: &[[f64; 3]]) -> Option<([f64; 3], f64)> {
    let n = points.len() as f64;
    let sum = points.iter().fold([0.0; 3], |c, p| [c[0] + p[0], c[1] + p[1], c[2] + p[2]]);
    let mut m = [0.0; 6];
    for p in points {
        let [x, y, z] = [p[0] - sum[0] / n, p[1] - sum[1] / n, p[2] - sum[2] / n];
        m = [m[0] + x * x, m[1] + x * y, m[2] + x * z, m[3] + y * y, m[4] + y * z, m[5] + z * z];
    }
    let [a, b, c, d, e, g] = m;
    let eig = sym_eig(&Mat::new(3, 3, vec![a, b, c, b, d, e, c, e, g]).ok()?, 1e-15).ok()?;
    let [thin, wide, _] = eig.values() else { return None };
    let (thin, wide) = (fid_num::f::sqrt(thin.max(0.0)).ok()?, fid_num::f::sqrt(wide.max(0.0)).ok()?);
    if points.len() < 6 || thin > FLAT * wide {
        return None;
    }
    let v = eig.vectors();
    Some(([v.get(0, 0).ok()?, v.get(1, 0).ok()?, v.get(2, 0).ok()?], thin / fid_num::f::sqrt(n - 3.0).ok()?))
}
