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
use std::{collections::BTreeSet, sync::atomic::AtomicBool};

fn refused(code: &str, message: &str) -> EditError {
    EditError::with(code, text(message))
}

/// Points that are looked at.
const LOOKED_AT: u64 = 2_000;
/// The golden ratio as a 64-bit fraction: its multiples are spread evenly and repeat no rhythm.
const SCATTER: u64 = 0x9E37_79B9_7F4A_7C15;
/// The nearest points that show how the scan looks. On a scan in lines the next ones all lie on one line and show
/// nothing, so more are asked until the next line is among them.
const NEIGHBOURS: [usize; 3] = [13, 40, 120];
/// They lie on one line when they are this much narrower than long.
const NARROW: f64 = 0.3;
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

/// Points that seem to look elsewhere whose neighbours are asked, too.
const ASKED: usize = 100;
/// A direction that less than this part of the points holds is tried beside the place, too.
const LITTLE: f64 = 0.05;

/// Points that are tried in the turns of the part, and how much larger their distances (RMS) may be there: by a factor,
/// and by this part of the size of the scan, for scans without noise.
const TRIED: usize = 300;
const AS_WELL: f64 = 1.1;
const SAME: f64 = 1e-6;
/// The place has to be better than one beside it by this in the mean squared distance.
const CLEARLY: f64 = 1.1;

/// A direction in which few points hold the scan, and how the place compares with one beside it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Loose {
    pub direction: [f64; 3],
    /// The part of the points that hold it.
    pub share: f64,
    /// The mean squared distance beside the place, by [`FAR`] of the size of the scan, over that in the place.
    pub gain: f64,
}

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
    /// The direction that is held worst of those that few points hold.
    pub loose: Option<Loose>,
    /// How many of a half and two quarter turns about each main axis of the reference let the scan lie on it as well: `None`
    /// where that was not tried, on a CAD body or on some faces only.
    pub turns: Option<[usize; 3]>,
    /// After one of them the distances (RMS) are less than half as large: this is the wrong place.
    pub better_turned: bool,
}

/// Looks at the points `of` of `cloud`, all without it, where `pose` puts them on
/// `target`. With `patches` only those count that lie on these faces.
pub fn look(
    (cloud, of): (&PointSet, Option<&[u64]>),
    (target, frame, patches): (Reference<'_, '_, '_>, FrameRef, Option<&[u64]>),
    pose: &Rigid,
    stop: &AtomicBool,
) -> R<Fitted> {
    let failed = |e: String| refused("not_judged", &e);
    let n = of.map_or(cloud.len(), |of| of.len() as u64);
    let step = n.div_ceil(LOOKED_AT).max(1);
    let index = PointIndex::build(cloud.buffer(), 1).map_err(|e| failed(e.to_string()))?;
    let (mut points, mut normals, mut noise) = (Vec::new(), Vec::new(), Vec::new());
    let mut beside: Vec<Vec<[f64; 3]>> = Vec::new();
    for (k, from) in (0..n).step_by(step as usize).enumerate() {
        // One of every `step` points, and not always the same one: a scan can go round the faces in that rhythm.
        let i = from + ((k as u64).wrapping_mul(SCATTER) >> 32) % step;
        if i >= n {
            continue;
        }
        let i = of.map_or(Some(i), |of| of.get(i as usize).copied());
        let Some(p) = i.and_then(|i| cloud.point(i)) else { continue };
        let (mut near, mut plane) = (Vec::new(), None);
        for k in NEIGHBOURS {
            let found = index.knn(p, k).map_err(|e| failed(e.to_string()))?;
            near = found.iter().filter_map(|x| cloud.point(x.index)).collect();
            match shape_of(&near) {
                Shape::Line => {}
                Shape::Plane(d, scatter) => {
                    plane = Some((d, scatter));
                    break;
                }
                Shape::Neither => break,
            }
        }
        if let Some((_, scatter)) = plane {
            noise.push(scatter);
        }
        points.push(Transform::Rigid(*pose).apply_point(&p).map_err(|e| failed(e.to_string()))?);
        normals.push(plane.map(|(d, _)| turn(pose, d)));
        beside.push(near);
    }
    let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for p in &points {
        low = [low[0].min(p[0]), low[1].min(p[1]), low[2].min(p[2])];
        high = [high[0].max(p[0]), high[1].max(p[1]), high[2].max(p[2])];
    }
    let size_m = length([high[0] - low[0], high[1] - low[1], high[2] - low[2]]);
    let options = CorrOptions { max_distance: None, patches: None, threads: 1 };
    let feet = |points: &[[f64; 3]]| {
        let set = PointSet::from_points(frame, points).map_err(|e| failed(e.to_string()))?;
        correspond(&set, target, &options, stop).map_err(|e| refused(e.code(), &e.to_string()))
    };
    let found = feet(&points)?;
    let c = found.correspondences();
    let (mut seen, mut far, mut with, mut sum) = (0usize, 0usize, 0usize, 0.0);
    let mut elsewhere = Vec::new();
    // How much of the points looks along each direction.
    let mut held = [0.0; 6];
    // Where the fit was to some faces only, the points that belong to others say nothing about it.
    let patches: Option<BTreeSet<u64>> = patches.map(|p| p.iter().copied().collect());
    let mut on = Vec::new();
    for (i, reason) in c.reason.iter().enumerate() {
        let (true, Some(d)) = (matches!(reason, CorrReason::Hit | CorrReason::NormalUndefined(_)), c.dist.get(i))
        else {
            continue;
        };
        if patches.as_ref().is_some_and(|p| c.entity.get(i).is_none_or(|e| !p.contains(e))) {
            continue;
        }
        on.extend(points.get(i).copied());
        seen += 1;
        sum += d * d;
        far += usize::from(d.abs() > FAR * size_m);
        let (CorrReason::Hit, Some(foot)) = (reason, c.normal.get(i)) else { continue };
        let [x, y, z] = *foot;
        for (h, v) in held.iter_mut().zip([x * x, x * y, x * z, y * y, y * z, z * z]) {
            *h += v;
        }
        if let Some(Some(own)) = normals.get(i) {
            with += 1;
            if across(own, foot) {
                elsewhere.push((i, *own));
            }
        }
    }
    // A point of a narrow face, next to a broad one, seems to look where the broad one does. The points around it tell:
    // they lie on the broad face where the scan is in its place, and on the wrong one with it where it is not.
    let each = (elsewhere.len() / ASKED).max(1);
    let (mut asked, mut turned) = (0usize, 0usize);
    for (i, own) in elsewhere.iter().step_by(each) {
        let near = beside.get(*i).into_iter().flatten();
        let near = near.map(|p| Transform::Rigid(*pose).apply_point(p).map_err(|e| failed(e.to_string())));
        let around = feet(&near.collect::<R<Vec<_>>>()?)?;
        let a = around.correspondences();
        let hits: Vec<_> = a.reason.iter().zip(&a.normal).filter(|(r, _)| **r == CorrReason::Hit).collect();
        asked += 1;
        turned += usize::from(2 * hits.iter().filter(|(_, n)| across(own, n)).count() > hits.len());
    }
    let mean = |c: &fid_align_solve::Correspondences| {
        let (mut n, mut sum) = (0usize, 0.0);
        for (reason, d) in c.reason.iter().zip(&c.dist) {
            if matches!(reason, CorrReason::Hit | CorrReason::NormalUndefined(_)) {
                n += 1;
                sum += d * d;
            }
        }
        sum / n.max(1) as f64
    };
    // Where the part fits after a turn as well, its shape does not tell which place is the right one.
    let (mut turns, mut better_turned) = (None, false);
    if let (None, Some((middle, axes))) = (&patches, main_axes(target)) {
        let few: Vec<_> = on.iter().step_by((on.len() / TRIED).max(1)).copied().collect();
        let here = fid_num::f::sqrt(mean(feet(&few)?.correspondences())).unwrap_or(0.0);
        let mut found = [0; 3];
        for (axis, found) in axes.into_iter().zip(&mut found) {
            for [cos, sin] in [[-1.0, 0.0], [0.0, 1.0], [0.0, -1.0]] {
                let there: Vec<_> = few.iter().map(|p| about(*p, middle, axis, [cos, sin])).collect();
                let there = fid_num::f::sqrt(mean(feet(&there)?.correspondences())).unwrap_or(f64::INFINITY);
                better_turned |= there < 0.5 * here - SAME * size_m;
                *found += usize::from(there <= AS_WELL * here + SAME * size_m);
            }
        }
        turns = Some(found);
    }
    let turned = part(turned, asked) * part(elsewhere.len(), with);
    let mut loose: Option<Loose> = None;
    for (share, d) in ways(held, seen).into_iter().filter(|(share, _)| *share < LITTLE) {
        for by in [FAR * size_m, -FAR * size_m] {
            let moved: Vec<_> = on.iter().map(|p| [p[0] + by * d[0], p[1] + by * d[1], p[2] + by * d[2]]).collect();
            let there = mean(feet(&moved)?.correspondences());
            let gain = if sum > 0.0 { there / (sum / seen.max(1) as f64) } else { f64::INFINITY };
            if loose.as_ref().is_none_or(|l| gain < l.gain) {
                loose = Some(Loose { direction: d, share, gain });
            }
        }
    }
    noise.sort_by(f64::total_cmp);
    Ok(Fitted {
        points: seen,
        directed: with,
        turned,
        far: part(far, seen),
        rms_m: fid_num::f::sqrt(sum / seen.max(1) as f64).unwrap_or(0.0),
        size_m,
        loose,
        turns,
        better_turned,
        noise_m: noise.get(noise.len() / 2).copied().unwrap_or(0.0),
    })
}

impl Fitted {
    /// The direction in which another place fits about as well.
    pub fn slides(&self) -> Option<&Loose> {
        self.loose.as_ref().filter(|l| l.gain < CLEARLY)
    }
    /// How far beside the place that other one was tried.
    pub fn beside_m(&self) -> f64 {
        FAR * self.size_m
    }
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
/// How points lie to each other.
enum Shape {
    Line,
    /// The direction across them and how far they scatter in it.
    Plane([f64; 3], f64),
    Neither,
}
fn shape_of(points: &[[f64; 3]]) -> Shape {
    match spread(points) {
        Some(([_, wide, long], ..)) if wide < NARROW * long => Shape::Line,
        Some(([thin, wide, _], d, scatter)) if points.len() >= 6 && thin <= FLAT * wide => Shape::Plane(d, scatter),
        _ => Shape::Neither,
    }
}
/// How far points spread along their three directions, the least first, and that one with the scatter in it.
fn spread(points: &[[f64; 3]]) -> Option<([f64; 3], [f64; 3], f64)> {
    let n = points.len() as f64;
    let sum = points.iter().fold([0.0; 3], |c, p| [c[0] + p[0], c[1] + p[1], c[2] + p[2]]);
    let mut m = [0.0; 6];
    for p in points {
        let [x, y, z] = [p[0] - sum[0] / n, p[1] - sum[1] / n, p[2] - sum[2] / n];
        m = [m[0] + x * x, m[1] + x * y, m[2] + x * z, m[3] + y * y, m[4] + y * z, m[5] + z * z];
    }
    let [a, b, c, d, e, g] = m;
    let eig = sym_eig(&Mat::new(3, 3, vec![a, b, c, b, d, e, c, e, g]).ok()?, 1e-15).ok()?;
    let [thin, wide, long] = eig.values() else { return None };
    let root = |x: f64| fid_num::f::sqrt(x.max(0.0)).ok();
    let spread = [root(*thin)?, root(*wide)?, root(*long)?];
    let [thin, ..] = spread;
    let v = eig.vectors();
    let across = [v.get(0, 0).ok()?, v.get(1, 0).ok()?, v.get(2, 0).ok()?];
    Some((spread, across, thin / root((n - 3.0).max(1.0))?))
}

fn part(a: usize, of: usize) -> f64 {
    if of == 0 {
        0.0
    } else {
        a as f64 / of as f64
    }
}
fn across(a: &[f64; 3], b: &[f64; 3]) -> bool {
    (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]).abs() < ELSEWHERE
}
/// The three directions of the faces hit, each with the share of the points that hold it.
fn ways([a, b, c, d, e, g]: [f64; 6], n: usize) -> Vec<(f64, [f64; 3])> {
    let m = Mat::new(3, 3, vec![a, b, c, b, d, e, c, e, g]).ok();
    let Some(eig) = m.and_then(|m| sym_eig(&m, 1e-15).ok()) else { return Vec::new() };
    let v = eig.vectors();
    let way = |k: usize| Some([v.get(0, k).ok()?, v.get(1, k).ok()?, v.get(2, k).ok()?]);
    eig.values().iter().enumerate().filter_map(|(k, x)| Some((x / n.max(1) as f64, way(k)?))).collect()
}

/// The centre of the surface of a mesh and its three main directions; `None` for another reference.
fn main_axes(target: Reference<'_, '_, '_>) -> Option<([f64; 3], [[f64; 3]; 3])> {
    let Reference::Mesh(t) = target else { return None };
    let mesh = t.target().mesh();
    let corners = |t: [u64; 3]| {
        let [a, b, c] = t.map(|v| mesh.vertices().point(v));
        Some([a?, b?, c?])
    };
    let each = || mesh.triangles().filter_map(corners).map(|[a, b, c]| (weight(a, b, c), [a, b, c]));
    let mut total = 0.0;
    let mut middle = [0.0; 3];
    for (w, t) in each() {
        total += w;
        for p in t {
            middle = [middle[0] + w * p[0], middle[1] + w * p[1], middle[2] + w * p[2]];
        }
    }
    if total <= 0.0 {
        return None;
    }
    let middle = middle.map(|x| x / (3.0 * total));
    // The second moment of a triangle is that of its corners and of its centre.
    let mut m = [0.0; 6];
    for (w, t) in each() {
        let [a, b, c] = t.map(|p| [p[0] - middle[0], p[1] - middle[1], p[2] - middle[2]]);
        let sum = [a[0] + b[0] + c[0], a[1] + b[1] + c[1], a[2] + b[2] + c[2]];
        for [x, y, z] in [a, b, c, sum] {
            for (h, v) in m.iter_mut().zip([x * x, x * y, x * z, y * y, y * z, z * z]) {
                *h += w * v / 12.0;
            }
        }
    }
    let axes: Vec<_> = ways(m, 1).into_iter().map(|(_, d)| d).collect();
    Some((middle, axes.try_into().ok()?))
}
/// Twice the area of a triangle.
fn weight(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> f64 {
    let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
    length([u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]])
}
/// `p` turned about the axis `d` through `middle` by the angle with this cosine and sine.
fn about(p: [f64; 3], middle: [f64; 3], d: [f64; 3], [cos, sin]: [f64; 2]) -> [f64; 3] {
    let q = [p[0] - middle[0], p[1] - middle[1], p[2] - middle[2]];
    let along = (q[0] * d[0] + q[1] * d[1] + q[2] * d[2]) * (1.0 - cos);
    let side = [d[1] * q[2] - d[2] * q[1], d[2] * q[0] - d[0] * q[2], d[0] * q[1] - d[1] * q[0]];
    let at = |k: usize| middle[k] + cos * q[k] + sin * side[k] + along * d[k];
    [at(0), at(1), at(2)]
}
