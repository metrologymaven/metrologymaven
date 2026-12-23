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
use fid_geo_dist::SignUndefined;
use fid_geo_frame::{Rigid, Transform};
use fid_geo_index::PointIndex;
use fid_geo_types::{FrameRef, PointSet};
use fid_num::la::{sym_eig, Mat};
use std::{collections::BTreeSet, sync::atomic::AtomicBool};

pub(super) fn refused(code: &str, message: &str) -> EditError {
    EditError::with(code, text(message))
}

/// Metres that no part reaches.
const NOWHERE: f64 = 1e9;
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
/// And above so many times the scatter of the scan: on a small part the noise alone reaches further.
const FAR_NOISE: f64 = 6.0;
/// Points that are this far off, as a part of the size and in times of the scatter, are no small error of the part.
const OFF: f64 = 5e-3;
const OFF_NOISE: f64 = 12.0;
/// So many of the points looked at make a group.
const GROUP: usize = 4;
/// More than this part of the points on a face that looks elsewhere, or far away, is a poor fit.
const TURNED_POOR: f64 = 0.02;
const FAR_POOR: f64 = 0.2;
/// Fewer points with a direction of their own do not tell.
const FEWEST: usize = 50;

/// Points that seem to look elsewhere whose neighbours are asked, too.
const ASKED: usize = 100;
/// A direction that less than this part of the points holds is tried beside the place, too.
const LITTLE: f64 = 0.05;

/// A point holds a motion when this part of its way goes into the face or out of it. The facets of a mesh of a round part
/// give less from 16 of them on.
const HOLDS: f64 = 0.2;
/// So far beside the place it is asked whether the scan lies about as well there, as parts of its size.
const SLIDES: [f64; 7] = [1e-4, 2e-4, 5e-4, 1e-3, 2e-3, 5e-3, 1e-2];
/// The place has to be better than one beside it by this in the mean squared distance.
const CLEARLY: f64 = 1.1;

/// A direction in which few points hold the scan, and how the place compares with one beside it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Loose {
    /// That of a shift; zero for a motion that is a turn as well.
    pub direction: [f64; 3],
    /// The part of the points that hold it.
    pub share: f64,
    /// The mean squared distance beside the place, by [`FAR`] of the size of the scan, over that in the place. For a motion
    /// that is a turn as well, that of the points that hold it where it says more.
    pub gain: f64,
    /// How far it can slide and lie about as well.
    pub free_m: f64,
}

impl Loose {
    /// Whether it is further than the noise moves a fit, and than anybody asks about.
    fn says(&self, noise_m: f64) -> bool {
        const LEAST_M: f64 = 5e-5;
        self.free_m > LEAST_M.max(3.0 * noise_m)
    }
}

/// A group of points far off: a defect of the part, something that lies on it, or the sign of a wrong place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cluster {
    /// The part of the points that are far off.
    pub part: f64,
    pub largest_m: f64,
    /// Where the furthest one lies, in the coordinates of the reference.
    pub at: [f64; 3],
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
    /// The part of the points that hold the free motion that is held worst, and the same of the locked ones; see
    /// [`holding`].
    pub holding: Option<f64>,
    pub locked: [Option<f64>; 2],
    /// Whether points for which a body has no answer lie together.
    pub lost: bool,
    /// Points that are far off together, when they are not so many that the whole fit is poor.
    pub cluster: Option<Cluster>,
}

/// At most [`LOOKED_AT`] of `n` indexes: one of every so many, and not always the same one, because a scan can go round the
/// faces in that rhythm.
pub(super) fn spread_indices(n: u64) -> impl Iterator<Item = u64> {
    spread_of(n, LOOKED_AT)
}
/// The same for at most `most` of them.
pub(super) fn spread_of(n: u64, most: u64) -> impl Iterator<Item = u64> {
    let step = n.div_ceil(most).max(1);
    let at = move |k: u64| k * step + (k.wrapping_mul(SCATTER) >> 32) % step;
    (0..n.div_ceil(step)).map(at).filter(move |i| *i < n)
}

/// Looks at the points `of` of `cloud`, all without it, where `pose` puts them on
/// `target`. With `patches` only those count that lie on these faces.
pub fn look(
    (cloud, of): (&PointSet, Option<&[u64]>),
    (target, frame, patches): (Reference<'_, '_, '_>, FrameRef, Option<&[u64]>),
    (pose, held_by_lock): (&Rigid, &Held),
    stop: &AtomicBool,
) -> R<Fitted> {
    let failed = |e: String| refused("not_judged", &e);
    let n = of.map_or(cloud.len(), |of| of.len() as u64);
    let index = PointIndex::build(cloud.buffer(), 1).map_err(|e| failed(e.to_string()))?;
    let (mut points, mut normals, mut noise) = (Vec::new(), Vec::new(), Vec::new());
    let mut beside: Vec<Vec<[f64; 3]>> = Vec::new();
    for i in spread_indices(n) {
        let i = of.map_or(Some(i), |of| of.get(i as usize).copied());
        let Some(p) = i.and_then(|i| cloud.point(i)) else { continue };
        let (mut near, mut plane) = (Vec::new(), None);
        for k in NEIGHBOURS {
            let found = index.knn(p, k).map_err(|e| failed(e.to_string()))?;
            near = found.iter().filter_map(|x| cloud.point(x.index)).collect();
            match shape_of(&near) {
                // Along one line, or so close together that the noise is as large: more of them show it.
                Shape::Line | Shape::Neither => {}
                Shape::Plane(d, scatter) => {
                    plane = Some((d, scatter));
                    break;
                }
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
    // With a limit, however wide, a body may leave out as many of these few points as it has to: the fit itself has
    // looked at all of them.
    let options = CorrOptions { max_distance: Some(NOWHERE), patches: None, threads: 1 };
    let feet = |points: &[[f64; 3]]| {
        let set = PointSet::from_points(frame, points).map_err(|e| failed(e.to_string()))?;
        correspond(&set, target, &options, stop).map_err(|e| refused(e.code(), &e.to_string()))
    };
    let found = feet(&points)?;
    let c = found.correspondences();
    noise.sort_by(f64::total_cmp);
    let noise_m = noise.get(noise.len() / 2).copied().unwrap_or(0.0);
    // On a thin sheet with few points the scatter is that of both sides. Half of the points are never far off in a fit that
    // is right, so their distance bounds it.
    let mut near: Vec<f64> =
        c.dist.iter().zip(&c.reason).filter(|(_, r)| **r == CorrReason::Hit).map(|(d, _)| d.abs()).collect();
    near.sort_by(f64::total_cmp);
    let noise_m = near.get(near.len() / 2).map_or(noise_m, |d| noise_m.min(1.5 * d));
    let is_far = (FAR * size_m).max(FAR_NOISE * noise_m);
    let is_off = (OFF * size_m).max(OFF_NOISE * noise_m);
    let mut off: Vec<(f64, [f64; 3])> = Vec::new();
    let (mut seen, mut far, mut with, mut sum) = (0usize, 0usize, 0usize, 0.0);
    let mut elsewhere = Vec::new();
    // On a mesh those are the points beyond an open border, which are left out on purpose.
    let gone = |r: &CorrReason| match target {
        // Beyond a limit that nothing reaches is nowhere.
        _ if matches!(r, CorrReason::NoHit | CorrReason::BeyondMaxDistance) => true,
        Reference::Cad(_) => *r == CorrReason::NormalUndefined(SignUndefined::Degenerate),
        _ => false,
    };
    let lost: Vec<_> = points.iter().zip(&c.reason).filter(|(_, r)| gone(r)).map(|(p, _)| (1.0, *p)).collect();
    // How much of the points looks along each direction.
    let mut held = [0.0; 6];
    let mut held_by = Vec::new();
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
        far += usize::from(d.abs() > is_far);
        if d.abs() > is_off {
            off.extend(points.get(i).map(|p| (d.abs(), *p)));
        }
        let (CorrReason::Hit, Some(foot)) = (reason, c.normal.get(i)) else { continue };
        let [x, y, z] = *foot;
        held_by.extend(points.get(i).map(|p| (*p, *foot)));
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
    // What the points around a point show is not always its face: they reach round an edge, to the back of a sheet or to
    // the next line of the scan. The feet of the same points show the same then, when the scan is in its place. So the two
    // are held against each other, and only what differs counts.
    let each = elsewhere.len().div_ceil(ASKED).max(1);
    let (mut asked, mut turned) = (0usize, 0usize);
    for (i, own) in elsewhere.iter().step_by(each) {
        let near = beside.get(*i).into_iter().flatten();
        let near = near.map(|p| Transform::Rigid(*pose).apply_point(p).map_err(|e| failed(e.to_string())));
        let around = feet(&near.collect::<R<Vec<_>>>()?)?;
        asked += 1;
        let around = around.correspondences();
        let known = |(p, r): (&[f64; 3], &CorrReason)| {
            matches!(r, CorrReason::Hit | CorrReason::NormalUndefined(_)).then_some(*p)
        };
        let known: Vec<_> = around.foot.iter().zip(&around.reason).filter_map(known).collect();
        turned += usize::from(match shape_of(&known) {
            Shape::Plane(d, _) => across(own, &d),
            // The feet lie on an edge or in a corner, and the points in a plane beside it.
            Shape::Line | Shape::Neither => true,
        });
    }
    // Some points far off, a dent, must not hide what the others hold.
    let cap = 2.0 * FAR * size_m;
    let mean = |c: &fid_align_solve::Correspondences| {
        let (mut n, mut sum) = (0usize, 0.0);
        for (reason, d) in c.reason.iter().zip(&c.dist) {
            if matches!(reason, CorrReason::Hit | CorrReason::NormalUndefined(_)) {
                n += 1;
                sum += d.abs().min(cap) * d.abs().min(cap);
            }
        }
        sum / n.max(1) as f64
    };
    let turned = part(turned, asked) * part(elsewhere.len(), with);
    let mut loose: Option<Loose> = None;
    let here = if on.is_empty() { 0.0 } else { mean(feet(&on)?.correspondences()) };
    let holds = holding(&held_by, held_by_lock);
    // The three shifts, and the motion that is held worst, which can be a turn or both together.
    let shifts = match held_by_lock.locked.iter().any(|d| !d.turn) {
        false => ways(held, seen),
        // With a shift locked, those that are left.
        true => {
            let share = |d: &Dof| {
                let into = |(_, n): &([f64; 3], [f64; 3])| d.along[0] * n[0] + d.along[1] * n[1] + d.along[2] * n[2];
                let sum = held_by.iter().map(|f| into(f) * into(f)).sum::<f64>();
                (sum / seen.max(1) as f64, d.along)
            };
            held_by_lock.free.iter().filter(|d| !d.turn).map(share).collect()
        }
    };
    let shifts = shifts.into_iter().map(|(share, d)| (share, d, Motion::shift(d)));
    let worst = holds.iter().map(|h| (h.free, [0.0; 3], h.worst));
    for (share, direction, motion) in shifts.chain(worst).filter(|w| w.0 < LITTLE) {
        // A shift is easier to understand, so the other one is asked only where no shift says anything.
        if direction == [0.0; 3] && loose.as_ref().is_some_and(|l| l.says(noise_m)) {
            break;
        }
        let most = on.iter().map(|p| length(motion.of(p))).fold(0.0, f64::max);
        if most <= 0.0 {
            continue;
        }
        // Where only a turn with a shift is free, the points that go into their faces or out of them are asked too: a dent
        // or a bend makes the mean of all so large that it does not show what these say.
        let turns = direction == [0.0; 3];
        let holds = |f: &&([f64; 3], [f64; 3])| {
            let d = motion.of(&f.0);
            turns && (d[0] * f.1[0] + d[1] * f.1[1] + d[2] * f.1[2]).abs() > HOLDS * length(d)
        };
        let holding: Vec<[f64; 3]> = held_by.iter().filter(holds).map(|f| f.0).collect();
        let held_here = if holding.is_empty() { 0.0 } else { mean(feet(&holding)?.correspondences()) };
        // The point that moves most moves by this much.
        let gain = |by: f64| -> R<f64> {
            let to = |p: &[f64; 3]| {
                let d = motion.of(p);
                [0, 1, 2].map(|k| p[k] + by / most * d[k])
            };
            let of = |points: &[[f64; 3]], here: f64| -> R<f64> {
                let there = mean(feet(&points.iter().map(to).collect::<Vec<_>>())?.correspondences());
                Ok(if here > 0.0 { there / here } else { f64::INFINITY })
            };
            let all = of(&on, here)?;
            Ok(if holding.is_empty() { all } else { all.max(of(&holding, held_here)?) })
        };
        for way in [1.0, -1.0] {
            let worst = gain(way * FAR * size_m)?;
            // How far it goes before the scan lies worse.
            let mut free_m = 0.0;
            for part in SLIDES {
                if gain(way * part * size_m)? >= CLEARLY {
                    break;
                }
                free_m = part * size_m;
            }
            if worst < CLEARLY {
                free_m = free_m.max(FAR * size_m);
            }
            if loose.as_ref().is_none_or(|l| (free_m, -worst) > (l.free_m, -l.gain)) {
                loose = Some(Loose { direction, share, gain: worst, free_m });
            }
        }
    }
    Ok(Fitted {
        points: seen,
        directed: with,
        turned,
        far: part(far, seen),
        rms_m: fid_num::f::sqrt(sum / seen.max(1) as f64).unwrap_or(0.0),
        size_m,
        loose,
        holding: holds.map(|h| h.free),
        locked: holds.map_or([None; 2], |h| h.locked),
        noise_m,
        lost: cluster(&lost, points.len(), size_m).is_some(),
        cluster: cluster(&off, seen, size_m),
    })
}

impl Fitted {
    /// The direction in which another place fits about as well.
    pub fn slides(&self) -> Option<&Loose> {
        self.loose.as_ref().filter(|l| l.gain < CLEARLY)
    }
    /// The same for a place so near that it is no other one, and further than the noise moves a fit.
    pub fn slides_little(&self) -> Option<&Loose> {
        self.loose.as_ref().filter(|l| l.gain >= CLEARLY && l.says(self.noise_m))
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
pub(super) fn main_axes(target: Reference<'_, '_, '_>) -> Option<([f64; 3], [[f64; 3]; 3])> {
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
pub(super) fn weight(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> f64 {
    length(side(a, b, c))
}
/// The direction in which it looks, unless it has no area.
pub(super) fn normal(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> Option<[f64; 3]> {
    let (n, l) = (side(a, b, c), weight(a, b, c));
    (l > 0.0).then(|| n.map(|x| x / l))
}
fn side(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> [f64; 3] {
    let (u, v) = ([b[0] - a[0], b[1] - a[1], b[2] - a[2]], [c[0] - a[0], c[1] - a[1], c[2] - a[2]]);
    [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]]
}

/// The motions that a fit may make and those that its locks hold.
#[derive(Debug, Clone, Default)]
pub struct Held {
    /// Shifts along these directions, and turns about these directions through `at`.
    pub free: Vec<Dof>,
    pub locked: Vec<Dof>,
    pub at: [f64; 3],
}
impl Held {
    /// All of the six motions, or those that `locks` leaves, along the axes of `frame` and about its origin.
    pub fn by(frame: &Rigid, locks: &[bool; 6]) -> Held {
        let mut held = Held { at: frame.t(), ..Held::default() };
        let r = frame.r();
        for (k, locked) in locks.iter().enumerate() {
            let dof = Dof { turn: k > 2, along: r.map(|row| row[k % 3]) };
            if *locked { &mut held.locked } else { &mut held.free }.push(dof);
        }
        held
    }
    pub fn free() -> Held {
        Held::by(&Rigid::IDENTITY, &[false; 6])
    }
}
/// A shift along a direction, or a turn about it.
#[derive(Debug, Clone, Copy)]
pub struct Dof {
    pub turn: bool,
    pub along: [f64; 3],
}

/// A small motion: a shift, and a turn about a direction through a place.
#[derive(Debug, Clone, Copy)]
struct Motion {
    t: [f64; 3],
    turn: [f64; 3],
    at: [f64; 3],
}
impl Motion {
    fn shift(t: [f64; 3]) -> Motion {
        Motion { t, turn: [0.0; 3], at: [0.0; 3] }
    }
    /// The way of a point.
    fn of(&self, p: &[f64; 3]) -> [f64; 3] {
        let q = [0, 1, 2].map(|k| p[k] - self.at[k]);
        let [a, b, c] = self.turn;
        [self.t[0] + b * q[2] - c * q[1], self.t[1] + c * q[0] - a * q[2], self.t[2] + a * q[1] - b * q[0]]
    }
}

/// See [`holding`].
#[derive(Debug, Clone, Copy)]
struct Holding {
    free: f64,
    /// Of the shifts, and of the turns.
    locked: [Option<f64>; 2],
    worst: Motion,
}

/// Of the motions that are free, the part of the `faces`, given as a point and its normal each, that holds the one held
/// worst: a round part with one groove can turn but for the walls of that. And of the locked ones the part that would hold
/// the one held worst, if the free ones could follow it.
fn holding(faces: &[([f64; 3], [f64; 3])], held: &Held) -> Option<Holding> {
    let n = faces.len() as f64;
    let sum = faces.iter().fold([0.0; 3], |c, (p, _)| [c[0] + p[0], c[1] + p[1], c[2] + p[2]]);
    let middle = sum.map(|x| x / n);
    let from = |p: &[f64; 3], o: &[f64; 3]| [p[0] - o[0], p[1] - o[1], p[2] - o[2]];
    let wide = faces.iter().map(|(p, _)| length(from(p, &middle)).powi(2)).sum::<f64>() / n;
    let wide = fid_num::f::sqrt(wide).ok().filter(|w| *w > 0.0)?;
    let cross =
        |a: [f64; 3], b: [f64; 3]| [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
    // With all shifts free it is the same where the turns are about, and the middle is the best place to count.
    let at = if held.free.iter().filter(|d| !d.turn).count() == 3 { middle } else { held.at };
    // The way of a point; that of a turn counts at the mean distance.
    let way = |d: &Dof, p: &[f64; 3]| {
        if d.turn {
            cross(d.along, from(p, &at)).map(|x| x / wide)
        } else {
            d.along
        }
    };
    let into = |d: &Dof, (p, up): &([f64; 3], [f64; 3])| {
        let g = way(d, p);
        g[0] * up[0] + g[1] * up[1] + g[2] * up[2]
    };
    let k = held.free.len();
    let mut m = vec![0.0; k * k];
    let mut b = vec![vec![0.0; k]; held.locked.len()];
    for f in faces {
        let row: Vec<f64> = held.free.iter().map(|d| into(d, f)).collect();
        for (h, v) in m.iter_mut().zip(row.iter().flat_map(|a| row.iter().map(move |b| a * b))) {
            *h += v;
        }
        for (b, d) in b.iter_mut().zip(&held.locked) {
            let e = into(d, f);
            for (h, v) in b.iter_mut().zip(&row) {
                *h -= v * e;
            }
        }
    }
    let share = |dofs: &[(Dof, f64)]| {
        let holds = |f: &&([f64; 3], [f64; 3])| {
            let mut go = [0.0; 3];
            for (d, by) in dofs {
                let g = way(d, &f.0);
                go = [go[0] + by * g[0], go[1] + by * g[1], go[2] + by * g[2]];
            }
            (go[0] * f.1[0] + go[1] * f.1[1] + go[2] * f.1[2]).abs() > HOLDS * length(go)
        };
        faces.iter().filter(holds).count() as f64 / n
    };
    let eig = sym_eig(&Mat::new(k, k, m).ok()?, 1e-15).ok()?;
    let v = eig.vectors();
    let mut worst = Vec::new();
    for (i, d) in held.free.iter().enumerate() {
        worst.push((*d, v.get(i, 0).ok()?));
    }
    let free = share(&worst);
    let mut motion = Motion { t: [0.0; 3], turn: [0.0; 3], at };
    for (d, by) in &worst {
        let (to, by) = if d.turn { (&mut motion.turn, by / wide) } else { (&mut motion.t, *by) };
        for (x, a) in to.iter_mut().zip(d.along) {
            *x += by * a;
        }
    }
    let most = eig.values().iter().fold(0.0f64, |a, x| a.max(*x));
    let mut locked = [None; 2];
    for (d, b) in held.locked.iter().zip(&b) {
        let mut all: Vec<(Dof, f64)> = held.free.iter().map(|d| (*d, 0.0)).collect();
        for (c, value) in eig.values().iter().enumerate().filter(|(_, x)| **x > 1e-6 * most) {
            let mut along = 0.0;
            for (i, b) in b.iter().enumerate() {
                along += v.get(i, c).ok()? * b;
            }
            for (i, x) in all.iter_mut().enumerate() {
                x.1 += v.get(i, c).ok()? * along / value;
            }
        }
        all.push((*d, 1.0));
        let part = share(&all);
        let [shift, turn] = &mut locked;
        let least: &mut Option<f64> = if d.turn { turn } else { shift };
        *least = Some(least.map_or(part, |l| l.min(part)));
    }
    Some(Holding { free, locked, worst: motion })
}

/// The group of the points `off`, of `seen` ones, about the one that is furthest off and not alone.
fn cluster(off: &[(f64, [f64; 3])], seen: usize, size: f64) -> Option<Cluster> {
    let mut all: Vec<&(f64, [f64; 3])> = off.iter().collect();
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    let near = |a: &[f64; 3], b: &[f64; 3]| length([a[0] - b[0], a[1] - b[1], a[2] - b[2]]) < 0.1 * size;
    let (largest_m, at) = all.into_iter().find(|p| off.iter().filter(|q| near(&p.1, &q.1)).count() >= GROUP)?;
    Some(Cluster { part: part(off.len(), seen), largest_m: *largest_m, at: *at })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use fid_align_solve::{OrientedFoot, OrientedReference};

    /// The plane z = 0 that has no answer above a round place, whatever the reason.
    #[derive(Debug)]
    struct Gap(f64);
    impl OrientedReference for Gap {
        fn frame(&self) -> FrameRef {
            FrameRef::from_bytes([0; 16])
        }
        fn entity_count(&self) -> u64 {
            1
        }
        fn must_answer(&self) -> bool {
            true
        }
        fn closest(&self, p: [f64; 3], _: Option<f64>) -> Result<Option<OrientedFoot>, &'static str> {
            let foot =
                OrientedFoot { foot: [p[0], p[1], 0.0], normal: [0.0, 0.0, 1.0], entity: 0, distance: p[2].abs() };
            Ok((p[0] * p[0] + p[1] * p[1] > self.0 * self.0).then_some(foot))
        }
    }

    /// Points that lie together and have no answer are noticed, and more than one in twenty refuse the search, with any
    /// number of threads.
    #[test]
    fn points_without_an_answer_are_noticed_whatever_the_reason() {
        let points: Vec<[f64; 3]> =
            (0..4900).map(|i| [f64::from(i % 70 - 35) * 1e-3, f64::from(i / 70 - 35) * 1e-3, 1e-6]).collect();
        let cloud = PointSet::from_points(FrameRef::from_bytes([0; 16]), &points).unwrap();
        let go = AtomicBool::new(false);
        let look_at = |gap: f64| {
            let target = Gap(gap);
            let to = (Reference::Oriented(&target), cloud.frame(), None);
            look((&cloud, None), to, (&Rigid::IDENTITY, &Held::free()), &go).map(|f| f.lost)
        };
        assert_eq!((look_at(0.0).unwrap(), look_at(5e-3).unwrap()), (false, true));
        for threads in [1, 4] {
            let target = Gap(12e-3);
            let options = CorrOptions { max_distance: None, patches: None, threads };
            let e = correspond(&cloud, Reference::Oriented(&target), &options, &go).unwrap_err();
            assert_eq!(e.code(), "points_without_answer");
            let target = Gap(5e-3);
            let found = correspond(&cloud, Reference::Oriented(&target), &options, &go).unwrap();
            let gone = points.iter().filter(|p| p[0] * p[0] + p[1] * p[1] <= 25e-6).count() as u64;
            assert_eq!((found.summary().no_hit, found.summary().hits), (gone, 4900 - gone));
        }
    }
}
