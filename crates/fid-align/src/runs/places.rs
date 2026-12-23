//! Whether the part also lies elsewhere on its reference, as well or better (D-131). Good distances do not show it: a plain
//! block fits after half a turn, a flange after a sixth, a rib one pitch further.
//!
//! The places to try come from the part itself: turns about the directions of its faces and about its main axes all the way
//! round, moves along them, and every way to put its box into that of the reference. The best of them are fitted for some
//! steps with a sample of the points before they are compared, because a tried place is never quite the right one.
//!
//! This is no search for a scan that lies anywhere: that is `align.run_prealign`. It starts from a fit that has settled.

use super::fitted::{main_axes, refused};
use crate::workspace::R;
use fid_align_solve::{correspond, CorrOptions, CorrReason, Correspondences, Reference};
use fid_geo_types::{FrameRef, PointSet};
use fid_num::la::{sym_eig, Mat};
use std::sync::atomic::AtomicBool;

type P3 = [f64; 3];

/// Points with which all places are tried, and with which the best of them are fitted and compared.
const TRIED: usize = 150;
const FITTED: usize = 1000;
/// A turn of 5 degrees from one try to the next.
const TURNS: usize = 72;
/// Steps along the size of the reference.
const MOVES: usize = 60;
/// The best places of each kind that are fitted, and the steps for it.
const BEST: usize = 8;
const STEPS: usize = 12;
/// After that so many are fitted with all points, those that are no further off than so many times the distances here.
const LAST: usize = 16;
const NEAR: f64 = 3.0;
/// A point that is further off than this part of the size of the scan counts as if it were just that far: things that are
/// no part of the part must not decide.
const CAP: f64 = 0.05;
/// Two places are one when no point differs by more than this part of the size.
const SAME: f64 = 0.01;
/// Another place fits as well when its distances (RMS) are at most this much larger, and clearly better when they are less
/// than that part of those here.
const AS_WELL: f64 = 1.1;
const BETTER: f64 = 0.6;
/// The rounding of a scan without noise, as a part of the size.
const NOTHING: f64 = 1e-6;

/// A turn and a move of the points where they lie now.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    pub r: [P3; 3],
    pub t: P3,
}

/// Another place of the scan.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub motion: Motion,
    pub rms_m: f64,
}

/// What was found.
#[derive(Debug, Clone, PartialEq)]
pub struct Places {
    /// The distances (RMS) where the scan lies, of the same points as those of the others.
    pub here_m: f64,
    /// The other places that fit as well or better, the best first. A turn about an axis about which every turn fits is
    /// none: that is a direction that nothing holds.
    pub others: Vec<Place>,
}

impl Places {
    /// The place that fits clearly better than here.
    pub fn better(&self) -> Option<&Place> {
        self.others.first().filter(|p| p.rms_m < BETTER * self.here_m)
    }
}

impl Motion {
    const NONE: Motion = Motion { r: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], t: [0.0; 3] };

    pub fn of(&self, p: P3) -> P3 {
        let [a, b, c] = self.r.map(|r| dot(r, p));
        [a + self.t[0], b + self.t[1], c + self.t[2]]
    }
    /// `self` after `first`.
    pub fn after(&self, first: &Motion) -> Motion {
        let col = |k: usize| [first.r[0][k], first.r[1][k], first.r[2][k]];
        let cols = [col(0), col(1), col(2)];
        Motion { r: self.r.map(|row| cols.map(|c| dot(row, c))), t: self.of(first.t) }
    }
    pub fn back(&self) -> Motion {
        let r = [0, 1, 2].map(|i| [self.r[0][i], self.r[1][i], self.r[2][i]]);
        Motion { r, t: r.map(|row| -dot(row, self.t)) }
    }
    /// The angle of its turn, and how far it moves `p`.
    pub fn size(&self, p: P3) -> (f64, f64) {
        let cos = 0.5 * (self.r[0][0] + self.r[1][1] + self.r[2][2] - 1.0);
        let by = sub(self.of(p), p);
        (fid_num::f::acos(cos.clamp(-1.0, 1.0)).unwrap_or(0.0), root(dot(by, by)))
    }
    /// A turn about the direction `d` through `at` with this cosine and sine.
    fn turn(d: P3, at: P3, cos: f64, sin: f64) -> Motion {
        let k = 1.0 - cos;
        let [x, y, z] = d;
        let r = [
            [cos + k * x * x, k * x * y - sin * z, k * x * z + sin * y],
            [k * y * x + sin * z, cos + k * y * y, k * y * z - sin * x],
            [k * z * x - sin * y, k * z * y + sin * x, cos + k * z * z],
        ];
        let q = r.map(|row| dot(row, at));
        Motion { r, t: sub(at, q) }
    }
    fn shift(t: P3) -> Motion {
        Motion { t, ..Motion::NONE }
    }
    /// The axis of its turn when that is more than 3 degrees.
    fn axis(&self) -> Option<P3> {
        let r = &self.r;
        let v = [r[2][1] - r[1][2], r[0][2] - r[2][0], r[1][0] - r[0][1]];
        let trace = r[0][0] + r[1][1] + r[2][2];
        if trace > 1.0 + 2.0 * 0.998_629_534_754_573_9 {
            return None;
        }
        // Near half a turn the axis is that of the symmetric part.
        if trace < -0.9 {
            let k = (0..3).fold(0, |m, k| if r[k][k] > r[m][m] { k } else { m });
            let mut a = [r[0][k] + r[k][0], r[1][k] + r[k][1], r[2][k] + r[k][2]];
            a[k] += 2.0;
            return unit(a);
        }
        unit(v)
    }
}

fn dot(a: P3, b: P3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn sub(a: P3, b: P3) -> P3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn cross(a: P3, b: P3) -> P3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn root(x: f64) -> f64 {
    fid_num::f::sqrt(x.max(0.0)).unwrap_or(0.0)
}
fn unit(a: P3) -> Option<P3> {
    let l = root(dot(a, a));
    (l > 1e-300).then(|| a.map(|x| x / l))
}

/// The points, the reference, and what stops it.
struct Try<'a, 'r, 's, 'b> {
    target: Reference<'r, 's, 'b>,
    frame: FrameRef,
    stop: &'a AtomicBool,
    threads: usize,
    cap: f64,
}

impl Try<'_, '_, '_, '_> {
    fn feet(&self, points: &[P3]) -> R<Correspondences> {
        let set = PointSet::from_points(self.frame, points).map_err(|e| refused("not_judged", &e.to_string()))?;
        // What is further off counts as that far, so that nobody has to look for it.
        let options = CorrOptions { max_distance: Some(self.cap), patches: None, threads: self.threads };
        let found =
            correspond(&set, self.target, &options, self.stop).map_err(|e| refused(e.code(), &e.to_string()))?;
        Ok(found.into_correspondences())
    }
    /// The distance (RMS) of `points` after each motion.
    fn scores(&self, points: &[P3], motions: &[Motion]) -> R<Vec<f64>> {
        if points.is_empty() {
            return Ok(vec![f64::INFINITY; motions.len()]);
        }
        let moved: Vec<P3> = motions.iter().flat_map(|m| points.iter().map(|p| m.of(*p))).collect();
        let feet = self.feet(&moved)?;
        let each = feet.dist.chunks(points.len()).zip(feet.reason.chunks(points.len()));
        Ok(each
            .map(|(dist, reason)| {
                let sum = dist.iter().zip(reason).fold(0.0, |s, (d, r)| {
                    let d = if seen(r) { d.abs().min(self.cap) } else { self.cap };
                    s + d * d
                });
                root(sum / dist.len().max(1) as f64)
            })
            .collect())
    }
    /// Some steps of a fit along the normals from each motion.
    fn fit(&self, points: &[P3], motions: &mut [Motion]) -> R<()> {
        for _ in 0..STEPS {
            let moved: Vec<P3> = motions.iter().flat_map(|m| points.iter().map(|p| m.of(*p))).collect();
            let feet = self.feet(&moved)?;
            let n = points.len();
            for (k, m) in motions.iter_mut().enumerate() {
                let at = k * n..(k + 1) * n;
                let (Some(p), Some(q), Some(d), Some(l), Some(r)) = (
                    moved.get(at.clone()),
                    feet.foot.get(at.clone()),
                    feet.normal.get(at.clone()),
                    feet.dist.get(at.clone()),
                    feet.reason.get(at),
                ) else {
                    continue;
                };
                // Later steps look at the nearer points only: the far ones are what does not belong there.
                let near: Vec<_> = (0..n).filter(|i| r[*i] == CorrReason::Hit && l[*i].abs() < self.cap).collect();
                let Some(step) = step(&near.iter().map(|i| (p[*i], q[*i], d[*i])).collect::<Vec<_>>()) else {
                    continue;
                };
                *m = step.after(m);
            }
        }
        Ok(())
    }
}
fn seen(r: &CorrReason) -> bool {
    matches!(r, CorrReason::Hit | CorrReason::NormalUndefined(_))
}

/// The motion that makes the distances of the points to the planes through their feet smallest. Directions that nothing
/// holds stay as they are.
fn step(rows: &[(P3, P3, P3)]) -> Option<Motion> {
    if rows.len() < 12 {
        return None;
    }
    let n = rows.len() as f64;
    let sum = rows.iter().fold([0.0; 3], |c, (p, ..)| [c[0] + p[0], c[1] + p[1], c[2] + p[2]]);
    let middle = sum.map(|x| x / n);
    let wide = root(rows.iter().map(|(p, ..)| dot(sub(*p, middle), sub(*p, middle))).sum::<f64>() / n);
    if wide <= 0.0 {
        return None;
    }
    let (mut m, mut b) = (vec![0.0; 36], [0.0; 6]);
    for (p, q, d) in rows {
        let t = cross(sub(*p, middle), *d);
        let row = [d[0], d[1], d[2], t[0] / wide, t[1] / wide, t[2] / wide];
        let e = dot(sub(*q, *p), *d);
        for (h, v) in m.iter_mut().zip(row.iter().flat_map(|a| row.iter().map(move |b| a * b))) {
            *h += v;
        }
        for (h, v) in b.iter_mut().zip(row) {
            *h += v * e;
        }
    }
    let eig = sym_eig(&Mat::new(6, 6, m).ok()?, 1e-15).ok()?;
    let v = eig.vectors();
    let most = eig.values().iter().fold(0.0f64, |a, x| a.max(*x));
    let mut x = [0.0; 6];
    for (k, value) in eig.values().iter().enumerate() {
        if *value <= 1e-6 * most {
            continue;
        }
        let mut along = 0.0;
        for (i, b) in b.iter().enumerate() {
            along += v.get(i, k).ok()? * b;
        }
        for (i, x) in x.iter_mut().enumerate() {
            *x += v.get(i, k).ok()? * along / value;
        }
    }
    let turn = [x[3] / wide, x[4] / wide, x[5] / wide];
    let angle = root(dot(turn, turn));
    // The step is that of a small turn, and none goes further than some 17 degrees.
    let small = angle.min(0.3);
    let (sin, cos) = (small - small * small * small / 6.0, 1.0 - small * small / 2.0);
    let l = root(sin * sin + cos * cos);
    let turned = unit(turn).map_or(Motion::NONE, |d| Motion::turn(d, middle, cos / l, sin / l));
    Some(Motion::shift([x[0], x[1], x[2]]).after(&turned))
}

/// Directions of the faces that are worth a turn: the three of a frame, the main axes, and those of other large faces.
struct Shape {
    middle: P3,
    frame: [P3; 3],
    axes: Vec<P3>,
    corners: Vec<P3>,
}
impl Shape {
    fn of(target: Reference<'_, '_, '_>) -> Option<Shape> {
        /// Faces within 2 degrees count as one, and those below a twentieth of the surface are not asked.
        const ONE: f64 = 0.999_390_827_019_095_7;
        const LEAST: f64 = 0.05;
        const MOST: usize = 9;
        let (middle, main) = main_axes(target)?;
        let Reference::Mesh(t) = target else { return None };
        let mesh = t.target().mesh();
        let mut sides: Vec<(f64, P3)> = Vec::new();
        let mut total = 0.0;
        for t in mesh.triangles() {
            let [Some(a), Some(b), Some(c)] = t.map(|v| mesh.vertices().point(v)) else { continue };
            let n = cross(sub(b, a), sub(c, a));
            let (area, Some(d)) = (root(dot(n, n)), unit(n)) else { continue };
            total += area;
            let known = sides.iter().position(|(_, s)| dot(*s, d).abs() > ONE);
            if let Some(s) = known.and_then(|k| sides.get_mut(k)) {
                s.0 += area;
            } else if known.is_none() && sides.len() < 400 {
                // A curved face has any number of directions, and none of them is large.
                sides.push((area, d));
            }
        }
        sides.sort_by(|a, b| b.0.total_cmp(&a.0));
        let large: Vec<P3> = sides.iter().filter(|s| s.0 > LEAST * total).map(|s| s.1).collect();
        // A frame along the faces where there are any, else along the main axes.
        let first = large.first().copied().unwrap_or(main[2]);
        let level = large.iter().chain(&main).find(|d| dot(**d, first).abs() < 0.05).copied().unwrap_or(main[0]);
        let along = dot(level, first);
        let second = unit([level[0] - along * first[0], level[1] - along * first[1], level[2] - along * first[2]])?;
        let frame = [first, second, cross(first, second)];
        let mut axes: Vec<P3> = Vec::new();
        for d in frame.iter().chain(&main).chain(&large) {
            if axes.len() < MOST && axes.iter().all(|a| dot(*a, *d).abs() < ONE) {
                axes.push(*d);
            }
        }
        let corners = (0..mesh.vertices().len()).filter_map(|i| mesh.vertices().point(i)).collect();
        Some(Shape { middle, frame, axes, corners })
    }
}

/// How far points reach along three directions.
fn reach(points: impl Iterator<Item = P3>, frame: &[P3; 3]) -> [(f64, f64); 3] {
    points.fold([(f64::INFINITY, f64::NEG_INFINITY); 3], |mut r, p| {
        for (r, d) in r.iter_mut().zip(frame) {
            let x = dot(p, *d);
            *r = (r.0.min(x), r.1.max(x));
        }
        r
    })
}

/// The 24 turns that take a frame onto itself.
fn quarter_turns(frame: &[P3; 3]) -> Vec<[P3; 3]> {
    let mut out = Vec::new();
    for (a, b) in (0..3).flat_map(|a| (0..3).map(move |b| (a, b))).filter(|(a, b)| a != b) {
        for (s, t) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
            let (x, y) = (frame[a].map(|v| v * s), frame[b].map(|v| v * t));
            let to = [x, y, cross(x, y)];
            // The sum of what each direction becomes times itself.
            let r = [0, 1, 2].map(|i| [0, 1, 2].map(|j| (0..3).map(|k| to[k][i] * frame[k][j]).sum::<f64>()));
            out.push(r);
        }
    }
    out
}

fn every<T: Copy>(all: &[T], n: usize) -> Vec<T> {
    all.iter().step_by(all.len().div_ceil(n).max(1)).copied().collect()
}

/// The indexes of the best of `scores` that are better than those next to them, at most [`BEST`].
fn dips(scores: &[f64], round: bool) -> Vec<usize> {
    let n = scores.len();
    let at = |i: isize| match round {
        true => scores.get(i.rem_euclid(n.max(1) as isize) as usize).copied(),
        false => usize::try_from(i).ok().and_then(|i| scores.get(i)).copied(),
    };
    let dip = |i: &usize| {
        let (i, here) = (*i as isize, scores[*i]);
        here.is_finite() && at(i - 1).is_none_or(|x| here <= x) && at(i + 1).is_none_or(|x| here <= x)
    };
    let mut out: Vec<usize> = (0..n).filter(dip).collect();
    out.sort_by(|a, b| scores[*a].total_cmp(&scores[*b]).then(a.cmp(b)));
    out.truncate(BEST);
    out
}

/// The other places of a scan that lies with `points` on the mesh `target`, where it was fitted. `None` for a reference
/// that is no mesh.
pub fn others(
    points: &[P3],
    (target, frame): (Reference<'_, '_, '_>, FrameRef),
    threads: usize,
    stop: &AtomicBool,
) -> R<Option<Places>> {
    let Some(shape) = Shape::of(target) else { return Ok(None) };
    let world = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let size = reach(points.iter().copied(), &world).map(|(a, b)| b - a);
    let size = root(dot(size, size));
    if points.len() < 12 || !(size > 0.0 && size.is_finite()) {
        return Ok(None);
    }
    let on = Try { target, frame, stop, threads, cap: CAP * size };
    let (few, more) = (every(points, TRIED), every(points, FITTED));

    // All the way round about every axis.
    let mut found: Vec<Motion> = Vec::new();
    let mut take = |motions: &[Motion], round: bool| -> R<()> {
        let scores = on.scores(&few, motions)?;
        found.extend(dips(&scores, round).into_iter().filter_map(|i| motions.get(i)));
        Ok(())
    };
    let angle = |k: usize| core::f64::consts::TAU * k as f64 / TURNS as f64;
    for d in &shape.axes {
        let round: Vec<Motion> = (1..TURNS)
            .filter_map(|k| {
                let (s, c) = (fid_num::f::sin(angle(k)).ok()?, fid_num::f::cos(angle(k)).ok()?);
                Some(Motion::turn(*d, shape.middle, c, s))
            })
            .collect();
        take(&round, false)?;
    }
    // Along the faces.
    let room = reach(shape.corners.iter().copied(), &shape.frame);
    for (d, (low, high)) in shape.frame.iter().zip(room) {
        let by = |k: i32| f64::from(k) * (high - low) / MOVES as f64;
        let along: Vec<Motion> = (-(MOVES as i32)..=MOVES as i32)
            .filter(|k| k.abs() > 1)
            .map(|k| Motion::shift(d.map(|x| x * by(k))))
            .collect();
        take(&along, false)?;
    }
    // Every way to put the box of the scan into that of the reference: in the middle or against a side.
    let mut boxed = Vec::new();
    for r in quarter_turns(&shape.frame) {
        let turn = Motion { r, t: [0.0; 3] };
        let mine = reach(few.iter().map(|p| turn.of(*p)), &shape.frame);
        for k in 0..27usize {
            let mut t = [0.0; 3];
            for (i, d) in shape.frame.iter().enumerate() {
                let ((a, b), (low, high)) = (mine[i], room[i]);
                let by = [low - a, high - b, 0.5 * (low + high - a - b)][k / [1, 3, 9][i] % 3];
                t = [t[0] + by * d[0], t[1] + by * d[1], t[2] + by * d[2]];
            }
            boxed.push(Motion { t, ..turn });
        }
    }
    let scores = on.scores(&few, &boxed)?;
    let mut order: Vec<usize> = (0..boxed.len()).collect();
    order.sort_by(|a, b| scores[*a].total_cmp(&scores[*b]).then(a.cmp(b)));
    found.extend(order.into_iter().take(3 * BEST).filter_map(|i| boxed.get(i)));

    // Axes about which every turn fits: what is turned about them is in no other place.
    let odd = [37.0f64, 83.0, 131.0, 173.0, 227.0, 281.0, 319.0];
    let mut spun = Vec::new();
    for d in &shape.axes {
        for a in odd {
            let a = a.to_radians();
            if let (Ok(s), Ok(c)) = (fid_num::f::sin(a), fid_num::f::cos(a)) {
                spun.push(Motion::turn(*d, shape.middle, c, s));
            }
        }
    }
    let first = spun.clone();
    on.fit(&few, &mut spun)?;
    on.fit(&few, &mut found)?;
    let mut here = on.scores(&more, &[Motion::NONE])?;
    let here = here.pop().unwrap_or(f64::INFINITY);
    let as_well = |rms: f64| rms <= AS_WELL * here + NOTHING * size;
    let apart = |a: &Motion, b: &Motion| {
        let far = |p: &P3| {
            let d = sub(a.of(*p), b.of(*p));
            root(dot(d, d))
        };
        few.iter().map(far).fold(0.0, f64::max)
    };
    let spun_scores = on.scores(&more, &spun)?;
    let mut round: Vec<P3> = Vec::new();
    for (k, d) in shape.axes.iter().enumerate() {
        let of = k * odd.len()..(k + 1) * odd.len();
        let kept = of.filter(|i| as_well(spun_scores[*i]) && apart(&spun[*i], &first[*i]) < 0.05 * size).count();
        if kept >= 5 {
            round.push(*d);
        }
    }

    // Most have come to one of a few places by now, or to none.
    let scores = on.scores(&more, &found)?;
    let mut order: Vec<(f64, Motion)> = scores.into_iter().zip(found).filter(|(rms, _)| *rms <= NEAR * here).collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut found: Vec<Motion> = Vec::new();
    for (_, m) in order {
        if found.len() < LAST && found.iter().all(|f| apart(f, &m) >= 0.1 * SAME * size) {
            found.push(m);
        }
    }
    on.fit(&more, &mut found)?;
    let scores = on.scores(&more, &found)?;
    let mut all: Vec<Place> = found.into_iter().zip(scores).map(|(motion, rms_m)| Place { motion, rms_m }).collect();
    all.sort_by(|a, b| a.rms_m.total_cmp(&b.rms_m));
    let mut others: Vec<Place> = Vec::new();
    for p in all.into_iter().filter(|p| as_well(p.rms_m)) {
        let same = |o: &Motion| {
            let between = p.motion.after(&o.back());
            let about = |d: &P3| between.axis().is_some_and(|a| dot(a, *d).abs() > 0.99);
            apart(o, &p.motion) < SAME * size || round.iter().any(about)
        };
        if !same(&Motion::NONE) && !others.iter().any(|o| same(&o.motion)) {
            others.push(p);
        }
    }
    Ok(Some(Places { here_m: here, others }))
}
