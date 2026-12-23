//! Every cylinder that the points allow.
//!
//! A cylinder has 5 numbers. Points at a few places, on a short arc or on two rings can lie on several cylinders, also
//! exactly on a wrong one while the right one shows the form of the part or a stray point. So neither the lowest RMS
//! nor a form of zero says which one the feature is. There is one rule for all points, however many there are:
//!
//! 1. **Search.** Least-squares cylinders from the three principal axes of the points, from [`GRID`] directions spread
//!    evenly over the half sphere, for a long narrow cloud from [`FINE`] times 8 more about its long axis, and from the
//!    direction that the caller knows; from each of them once from the algebraic circle and once from the parabola
//!    across the best line. Up to 64 points are used as they are; of more, [`SAMPLE`] spread over the list and those
//!    that are far apart. The solver works with the curvature and not the radius, so that a flat arc is no edge.
//! 2. **One stray point.** The same again without one place, if more than 6 are left over, or 5 without a known
//!    direction: for each of the [`LEAD`] best cylinders that differ, the [`TRIES`] places that hold it the most and
//!    the [`TRIES`] that are the farthest from it.
//! 3. **Score.** With `n` the number of places (closer together than [`PLACE`] of the size of the cloud is one place;
//!    [`PLACES`] at the most, because the form of a part is no new accident at each point) and `m` the mean of the
//!    squares, `G = (n + PLACES) / 2 * ln(n m + PLACES FORM^2)`: the marginal likelihood for points whose scatter is
//!    not known, but is of the size [`FORM`] on real parts.
//!    For a cylinder across the answer it is at least [`ROUGH`] times the lowest RMS: a rough part shows that it is one. A cylinder without one place pays for it with the chance of
//!    a stray point somewhere within [`STRAY`].
//! 4. **Doubt.** The points allow each cylinder whose `G` is within [`LIMIT`] of the lowest, also one that the answer
//!    becomes when its radius is held at another value and the rest is fitted again (a flat arc; the ends of that range
//!    count). If one of them has its axis more than 30 degrees from that of the answer, or a radius that differs by more
//!    than [`WIDE`], the answer is refused. If one differs by more than [`RATIO`] or 5 degrees, the answer carries the doubt.
//!
//! With a known direction only cylinders within 30 degrees of it are looked at. Six places near a known direction are
//! enough for an answer, and too few to notice a stray one among them.
//!
//! The limits are measured and \[unverified\] otherwise, see `tests/any_points.rs`.

use core::cmp::Ordering;

use super::{apart, far_apart, sample, Candidate, SEARCH_POINTS};
use crate::contract::{unit_direction, FitError, PointsView, Thresholds, FLAT, V3};
use crate::init::PreparedCylinder;
use fid_num::{f, red};

const GRID: usize = 48;
const FINE: [f64; 3] = [0.3, 1.0, 3.0];
const SAMPLE: usize = 48;
const LEAD: usize = 8;
const TRIES: usize = 3;
const PLACE: f64 = 0.01;
const PLACES: usize = 25;
/// Metres: the RMS of a form of 20 um. No more than [`FORM_PART`] of the largest radius on which the points lie
/// within it: a wire is rounder.
const FORM: f64 = 7e-6;
const FORM_PART: f64 = 0.01;
/// Metres: but no less than this, because a chip shows no radius of its own.
const FORM_LEAST: f64 = 2e-6;
/// For a cylinder across the answer, no less than this many times the lowest RMS.
const ROUGH: f64 = 3.0;
/// Metres.
const STRAY: f64 = 0.05;
const LIMIT: f64 = 16.0;
const RATIO: f64 = 1.03;
const WIDE: f64 = 1.25;
/// The cosine of 5 degrees.
const TURNED_COS: f64 = 0.996_194_698_091_745_5;

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// `a + x b`.
fn along(a: V3, x: f64, b: V3) -> V3 {
    [a[0] + x * b[0], a[1] + x * b[1], a[2] + x * b[2]]
}

fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// A cylinder, or a plane, by a point `s` of its surface, the unit normal `m` there towards the axis, the unit
/// direction `d` of the axis, `n = d x m`, and the curvature `k`.
#[derive(Debug, Clone, Copy)]
struct Bent {
    d: V3,
    m: V3,
    n: V3,
    s: V3,
    k: f64,
}

/// Of a point: distance from the surface, `(distance from the axis) k`, and the point in the frame `n`, `m`, `d`.
struct At {
    off: f64,
    rho: f64,
    t: f64,
    h: f64,
    z: f64,
}

impl Bent {
    fn new(d: V3, m: V3, s: V3, k: f64) -> Option<Bent> {
        let d = unit_direction(d).ok()?;
        let m = unit_direction(along(m, -dot(d, m), d)).ok()?;
        k.is_finite().then_some(Bent { d, m, n: cross(d, m), s, k })
    }

    fn at(&self, q: &V3) -> Option<At> {
        let q = along(*q, -1.0, self.s);
        let (t, h, z) = (dot(q, self.n), dot(q, self.m), dot(q, self.d));
        let a = 0.5 * self.k * (t * t + h * h) - h;
        let square = 1.0 + 2.0 * self.k * a;
        let rho = if square > 0.0 { f::sqrt(square).ok()? } else { 0.0 };
        Some(At { off: 2.0 * a / (1.0 + rho), rho, t, h, z })
    }

    /// The derivatives of the distance by a shift along `m`, a turn of `m` towards `n`, the turns of `d` towards `m` and
    /// `n`, and the curvature.
    fn slope(&self, a: &At) -> [f64; 5] {
        let by = 1.0 / if a.rho > 1e-6 { a.rho } else { 1e-6 };
        let u = 1.0 - self.k * a.h;
        [u * by, -a.t * by, a.z * u * by, -self.k * a.t * a.z * by, 0.5 * (a.t * a.t + a.h * a.h - a.off * a.off) * by]
    }

    /// The sum of the squares over the points that are not `out`.
    fn sum(&self, points: &[V3], out: &[bool]) -> Option<f64> {
        let mut sum = 0.0;
        for (i, q) in points.iter().enumerate() {
            if out.get(i) != Some(&true) {
                let off = self.at(q)?.off;
                sum += off * off;
            }
        }
        sum.is_finite().then_some(sum)
    }

    /// The step `x` of the parameters of [`Bent::slope`].
    fn moved(&self, x: &[f64; 5]) -> Option<Bent> {
        let m = along(along(self.m, x[1], self.n), -x[2], self.d);
        let d = along(along(self.d, x[2], self.m), x[3], self.n);
        Bent::new(d, m, along(self.s, x[0], self.m), self.k + x[4])
    }

    fn is_same(&self, o: &Bent) -> bool {
        let (a, b) = (self.k.abs(), o.k.abs());
        dot(self.d, o.d).abs() > 1.0 - 1e-7 && (a - b).abs() < 1e-4 * if a > 1e-3 { a } else { 1e-3 }
    }

    /// Whether this is another cylinder than `o`, and not the same one less well known.
    fn differs(&self, o: &Bent, by: f64) -> Result<bool, FitError> {
        let (a, b) = (self.k.abs(), o.k.abs());
        let turned = if by < WIDE { dot(self.d, o.d).abs() < TURNED_COS } else { apart(self.d, o.d)? };
        Ok(turned || a > by * b || b > by * a)
    }
}

/// Levenberg-Marquardt over the first `np` parameters of [`Bent::slope`]; without those of the points that are `out`.
fn solve(from: Bent, points: &[V3], out: &[bool], np: usize, steps: usize) -> Option<Bent> {
    let (mut c, mut sum, mut damp) = (from, from.sum(points, out)?, 1e-3);
    for _ in 0..steps {
        let (mut h, mut g) = ([[0.0; 5]; 5], [0.0; 5]);
        for (i, q) in points.iter().enumerate() {
            if out.get(i) == Some(&true) {
                continue;
            }
            let at = c.at(q)?;
            let j = c.slope(&at);
            for a in 0..np {
                g[a] += j[a] * at.off;
                for b in a..np {
                    h[a][b] += j[a] * j[b];
                }
            }
        }
        let mut better = None;
        for _ in 0..8 {
            if let Some(x) = step(&h, &g, np, damp) {
                if let Some((t, s)) = c.moved(&x).and_then(|t| Some((t, t.sum(points, out)?))) {
                    if s < sum {
                        better = Some((t, s));
                        break;
                    }
                }
            }
            damp = if damp > 1e-10 { 10.0 * damp } else { 1e-9 };
        }
        let Some((t, s)) = better else { return Some(c) };
        let done = sum - s <= 1e-10 * sum;
        (c, sum) = (t, s);
        damp = if damp > 1e-11 { 0.1 * damp } else { 1e-12 };
        if done {
            break;
        }
    }
    Some(c)
}

/// The solution of the damped normal equations, whose upper half is `h`.
fn step(h: &[[f64; 5]; 5], g: &[f64; 5], np: usize, damp: f64) -> Option<[f64; 5]> {
    let mut by = [0.0; 5];
    for i in 0..np {
        by[i] = f::sqrt(h[i][i] * (1.0 + damp) + 1e-300).ok()?;
    }
    let mut a = [[0.0; 6]; 5];
    for i in 0..np {
        for j in 0..np {
            let x = if i == j {
                1.0
            } else if j > i {
                h[i][j] / (by[i] * by[j])
            } else {
                h[j][i] / (by[i] * by[j])
            };
            a[i][j] = x;
        }
        a[i][5] = -g[i] / by[i];
    }
    for i in 0..np {
        let row = a[i];
        if row[i].is_nan() || row[i] <= 1e-14 {
            return None;
        }
        for lower in a.iter_mut().take(np).skip(i + 1) {
            let part = lower[i] / row[i];
            for l in i..6 {
                lower[l] -= part * row[l];
            }
        }
    }
    let mut x = [0.0; 5];
    for i in (0..np).rev() {
        let mut sum = a[i][5];
        for l in i + 1..np {
            sum -= a[i][l] * x[l];
        }
        x[i] = sum / a[i][i];
    }
    for i in 0..np {
        x[i] /= by[i];
    }
    Some(x)
}

/// How much each point holds the five numbers of the cylinder: 0 for not at all, 1 for alone.
fn held(c: &Bent, points: &[V3]) -> Option<Vec<f64>> {
    let mut slopes = Vec::new();
    for q in points {
        slopes.push(c.slope(&c.at(q)?));
    }
    let mut held = vec![0.0; points.len()];
    // Gram-Schmidt on the five columns.
    let mut columns: Vec<Vec<f64>> = Vec::new();
    for a in 0..5 {
        let mut v: Vec<f64> = slopes.iter().map(|j| j[a]).collect();
        let before = red::norm2(&v).ok()?;
        for _ in 0..2 {
            for w in &columns {
                let part = red::dot(&v, w).ok()?;
                for (x, y) in v.iter_mut().zip(w) {
                    *x -= part * y;
                }
            }
        }
        let after = red::norm2(&v).ok()?;
        if after > 1e-10 * before {
            for (x, sum) in v.iter_mut().zip(&mut held) {
                *x /= after;
                *sum += *x * *x;
            }
            columns.push(v);
        }
    }
    Some(held)
}

/// The starts along `a`: from the algebraic circle, and from the parabola across the best line, seen along `a`.
fn starts(a: V3, points: &[V3], k: Option<f64>) -> Option<[Option<Bent>; 2]> {
    let mut least = 0;
    for l in 1..3 {
        if a[l].abs() < a[least].abs() {
            least = l;
        }
    }
    let mut x = [0.0; 3];
    x[least] = 1.0;
    let e1 = unit_direction(cross(a, x)).ok()?;
    let e2 = cross(a, e1);
    let (mut uu, mut vv, mut uv, mut wu, mut wv, mut ww, mut n) = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    // The points are about their centroid already, nearly so if one is left out or they are a sample.
    for q in points {
        let (u, v) = (dot(*q, e1), dot(*q, e2));
        let w = u * u + v * v;
        uu += u * u;
        vv += v * v;
        uv += u * v;
        wu += w * u;
        wv += w * v;
        ww += w;
        n += 1.0;
    }
    let turn = 0.5 * f::atan2(2.0 * uv, uu - vv).ok()?;
    let (cos, sin) = (f::cos(turn).ok()?, f::sin(turn).ok()?);
    let (mut tt, mut t4, mut tth) = (0.0, 0.0, 0.0);
    for q in points {
        let (u, v) = (dot(*q, e1), dot(*q, e2));
        let (t, h) = (u * cos + v * sin, v * cos - u * sin);
        tt += t * t;
        t4 += t * t * t * t;
        tth += t * t * h;
    }
    let made = |m: V3, off: f64, curve: f64| Bent::new(a, m, along([0.0; 3], off, m), k.unwrap_or(curve));
    let spread = t4 - tt * tt / n;
    let flat = if spread > 0.0 {
        let curve = 2.0 * tth / spread;
        made(along(along([0.0; 3], -sin, e1), cos, e2), -0.5 * curve * tt / n, curve)
    } else {
        None
    };
    let (det, all) = (uu * vv - uv * uv, uu + vv);
    let round = if det > 1e-14 * all * all {
        let (cu, cv) = (0.5 * (wu * vv - wv * uv) / det, 0.5 * (wv * uu - wu * uv) / det);
        let r = f::sqrt(cu * cu + cv * cv + ww / n).ok()?;
        let l = f::sqrt(cu * cu + cv * cv).ok()?;
        let (mu, mv) = if l > 1e-12 * r { (cu / l, cv / l) } else { (1.0, 0.0) };
        made(along(along([0.0; 3], mu, e1), mv, e2), l - r, 1.0 / r)
    } else {
        None
    };
    Some([round, flat])
}

/// The points in the unit of twice their RMS along their longest axis, about their centroid.
struct Cloud {
    points: Vec<V3>,
    /// Closer than this is one place.
    same: f64,
    places: f64,
    /// `FORM` and `STRAY`.
    form: f64,
    stray: f64,
    directions: Vec<V3>,
    /// Metres of one.
    unit: f64,
    centroid: V3,
}

fn cloud(prep: &PreparedCylinder, near: Option<V3>) -> Result<Cloud, FitError> {
    let n = prep.len();
    let mut extents = prep.deg.shape.singular_values;
    let axes = prep.deg.shape.axes;
    for x in &mut extents {
        *x /= f::sqrt(n as f64)?;
    }
    let size = 2.0 * extents[0];
    let point =
        |i: usize| -> Option<V3> { Some([prep.qx.get(i)? / size, prep.qy.get(i)? / size, prep.qz.get(i)? / size]) };
    let slim = extents[1] / extents[0];
    let same = f::total_min(PLACE, 4.0 * PLACE * slim)?;
    let mut places: Vec<V3> = Vec::new();
    for q in (0..n).filter_map(point) {
        if places.len() == PLACES {
            break;
        }
        if !places.iter().any(|p| is_one(p, &q, same)) {
            places.push(q);
        }
    }
    let points: Vec<V3> = if n <= SEARCH_POINTS {
        (0..n).filter_map(point).collect()
    } else {
        sample(n, SAMPLE).chain(far_apart(prep)?).filter_map(point).collect()
    };
    let mut directions = axes.to_vec();
    for i in 0..GRID {
        let [x, y, z] = spread(i)?;
        directions.push(along(along(along([0.0; 3], x, axes[1]), y, axes[2]), z, axes[0]));
    }
    if slim < 0.3 {
        let slim = f::total_max(slim, 1e-6)?;
        for part in FINE {
            for i in 0..8 {
                let t = f64::from(i) * core::f64::consts::FRAC_PI_4;
                let v = along(axes[0], part * slim * f::cos(t)?, axes[1]);
                directions.push(unit_direction(along(v, part * slim * f::sin(t)?, axes[2]))?);
            }
        }
    }
    directions.extend(near);
    let map = prep.map();
    Ok(Cloud {
        points,
        same,
        places: places.len() as f64,
        form: map.forward_length(FORM)? / size,
        stray: map.forward_length(STRAY)? / size,
        directions,
        unit: map.inverse_length(size)?,
        centroid: map.inverse([0.0; 3])?,
    })
}

/// The standard deviation of the radius (metres) for points that are off by 1 metre, each on its own: what the arrangement of the
/// points makes of their scatter. `held` for a given direction. `None` if the points do not hold the radius.
pub(super) fn hold(pts: &PointsView<'_>, own: &Candidate, held: bool) -> Result<Option<f64>, FitError> {
    let own_unit = own.radius;
    let mut c = [0.0; 3];
    let n = pts.len() as f64;
    let points = || pts.xyz().chunks_exact(3).map(|q| [q[0], q[1], q[2]]);
    for q in points() {
        c = along(c, 1.0 / n, q);
    }
    let d = unit_direction(own.direction)?;
    let foot = along(own.point, dot(along(c, -1.0, own.point), d), d);
    let at = along(foot, -1.0, c);
    let to_axis = if red::norm2(&at)? > 1e-9 * own_unit { at } else { crate::init::basis_fast(d)?.0 };
    let m = unit_direction(to_axis)?;
    let Some(own) = Bent::new(d, m, along([0.0; 3], -1.0, m), 1.0) else { return Ok(None) };
    // The upper half of the normal equations, scaled, with the radius last: its last pivot is what the others leave.
    let mut h = [[0.0; 5]; 5];
    for q in points() {
        let Some(at) = own.at(&along([0.0; 3], 1.0 / own_unit, along(q, -1.0, foot))) else { return Ok(None) };
        let j = own.slope(&at);
        for a in 0..5 {
            for b in a..5 {
                h[a][b] += j[a] * j[b];
            }
        }
    }
    let order: &[usize] = if held { &[0, 1, 4] } else { &[0, 1, 2, 3, 4] };
    let mut a = [[0.0; 5]; 5];
    for (i, k) in order.iter().enumerate() {
        for (j, l) in order.iter().enumerate() {
            let x = if k <= l { h[*k][*l] } else { h[*l][*k] };
            a[i][j] = x / f::sqrt(h[*k][*k] * h[*l][*l] + f64::MIN_POSITIVE)?;
        }
    }
    let last = order.len() - 1;
    for i in 0..last {
        let row = a[i];
        if row[i].is_nan() || row[i] < 1e-12 {
            return Ok(None);
        }
        for lower in a.iter_mut().take(last + 1).skip(i + 1) {
            let part = lower[i] / row[i];
            for l in i..=last {
                lower[l] -= part * row[l];
            }
        }
    }
    let left = a[last][last] * h[4][4];
    if left.is_nan() || a[last][last] < 1e-12 {
        return Ok(None);
    }
    // The curvature is that of a radius of 1, so its deviation is that of the radius in parts of itself, and a point is
    // off by 1 metre and not by one radius.
    Ok(Some(1.0 / f::sqrt(left)?))
}

/// Direction `i` of [`GRID`] that are spread evenly over the half sphere, by the golden angle.
fn spread(i: usize) -> Result<V3, FitError> {
    let z = 1.0 - (i as f64 + 0.5) / GRID as f64;
    let t = i as f64 * 2.399_963_229_728_653;
    let s = f::sqrt(1.0 - z * z)?;
    Ok([s * f::cos(t)?, s * f::sin(t)?, z])
}

fn is_one(a: &V3, b: &V3, same: f64) -> bool {
    let w = along(*a, -1.0, *b);
    dot(w, w) <= same * same
}

/// The sum of the squares of a cylinder over `of` points.
struct Residuals {
    sum: f64,
    of: f64,
    without_one: bool,
}

impl Cloud {
    /// Rule 3, with `form` as the size of the scatter.
    fn score(&self, r: &Residuals, form: f64) -> Result<f64, FitError> {
        let most = PLACES as f64;
        let n = if r.without_one { self.places - 1.0 } else { self.places };
        let g = 0.5 * (n + most) * f::ln(r.sum / r.of * n + most * form * form)?;
        if !r.without_one {
            return Ok(g);
        }
        Ok(g + 0.5 * f::ln((self.places + most) / core::f64::consts::TAU)? + f::ln(self.stray)?)
    }

    /// Whether a message calls it a plane.
    fn is_flat(&self, c: &Bent) -> bool {
        c.k.abs() * FLAT < self.unit
    }

    fn of(&self, pts: &PointsView<'_>, c: &Bent) -> Result<Candidate, FitError> {
        let axis = along(c.s, 1.0 / c.k, c.m);
        let axis = along(axis, -dot(axis, c.d), c.d);
        Candidate::of(pts, along(self.centroid, self.unit, axis), c.d, self.unit / c.k.abs())
    }
}

/// Adds a cylinder that is new and near the known direction.
fn add(c: Option<Bent>, near: Option<V3>, to: &mut Vec<Bent>) -> Result<(), FitError> {
    let Some(c) = c else { return Ok(()) };
    let off = near.map_or(Ok(false), |near| apart(c.d, near))?;
    if c.k.abs() > 1e-9 && !off && !to.iter().any(|o| o.is_same(&c)) {
        to.push(c);
    }
    Ok(())
}

/// Rule 1, with the curvature `k` if the radius is known.
fn from_all_directions(cloud: &Cloud, k: Option<f64>, near: Option<V3>, to: &mut Vec<Bent>) -> Result<(), FitError> {
    let np = if k.is_some() { 4 } else { 5 };
    for d in &cloud.directions {
        for start in starts(*d, &cloud.points, k).into_iter().flatten().flatten() {
            add(solve(start, &cloud.points, &[], np, 40), near, to)?;
        }
    }
    Ok(())
}

/// The best least-squares cylinder that rule 1 finds, for a cloud of more than 64 points on those of the search: a point
/// of the axis, its unit direction and the radius, all in the units of `prep`.
pub(super) fn lowest(
    prep: &PreparedCylinder,
    radius: Option<f64>,
    near: Option<V3>,
) -> Result<Option<(V3, V3, f64)>, FitError> {
    let cloud = cloud(prep, near)?;
    let mut found = Vec::new();
    from_all_directions(&cloud, radius.map(|r| cloud.unit / r), near, &mut found)?;
    let mut best: Option<(f64, Bent)> = None;
    for c in found {
        let Some(sum) = c.sum(&cloud.points, &[]) else { continue };
        if best.as_ref().is_none_or(|(least, _)| sum < *least) {
            best = Some((sum, c));
        }
    }
    let size = prep.map().forward_length(cloud.unit)?;
    Ok(best.map(|(_, c)| {
        let axis = along(c.s, 1.0 / c.k, c.m);
        (along(axis, -dot(axis, c.d), c.d).map(|x| x * size), c.d, size / c.k.abs())
    }))
}

/// What the points allow besides an answer.
pub(super) struct Doubt {
    /// Those that differ from the answer and from each other, the best first.
    pub others: Vec<Candidate>,
    /// One of them is so different that the points do not hold the feature.
    pub wide: bool,
}

/// The cylinders other than `own` that the points allow; `None` if the search proves that there is none. `radius` and
/// `near` are what the caller knows: only cylinders with that radius, and within 30 degrees of that direction, are
/// looked at.
pub(super) fn others(
    pts: &PointsView<'_>,
    thresholds: &Thresholds,
    (radius, near): (Option<f64>, Option<V3>),
    own: &Candidate,
) -> Result<Option<Doubt>, FitError> {
    let near = near.map(unit_direction).transpose()?;
    let mut cloud = cloud(&crate::init::prepare_cylinder_cloud(pts, thresholds)?, near)?;
    let k = radius.map(|r| cloud.unit / r);
    let np = if k.is_some() { 4 } else { 5 };
    let count = cloud.points.len() as f64;
    // The answer itself, on these points.
    let at = along(own.point, -1.0, cloud.centroid).map(|x| x / cloud.unit);
    let d = unit_direction(own.direction)?;
    let at = along(at, -dot(at, d), d);
    let to_axis = if red::norm2(&at)? > 1e-9 { at } else { crate::init::basis_fast(d)?.0 };
    let m = unit_direction(to_axis)?;
    let r = own.radius / cloud.unit;
    let Some(own) = Bent::new(d, m, along(at, -r, m), 1.0 / r) else {
        return Ok(Some(Doubt { others: Vec::new(), wide: true }));
    };

    let mut found = vec![own];
    from_all_directions(&cloud, k, near, &mut found)?;
    let mut widest = r;
    let found: Vec<(f64, Bent)> = found.into_iter().filter_map(|c| Some((c.sum(&cloud.points, &[])?, c))).collect();
    for (sum, c) in &found {
        if *sum <= count * cloud.form * cloud.form {
            widest = f::total_max(widest, 1.0 / c.k.abs())?;
        }
    }
    let least = cloud.form * (FORM_LEAST / FORM);
    cloud.form = f::total_min(cloud.form, f::total_max(FORM_PART * widest, least)?)?;
    let cloud = cloud;
    let points = &cloud.points[..];
    // Score, cylinder, and the sum of its squares over so many points, without one place or not.
    let mut all: Vec<(f64, Bent, Residuals)> = Vec::new();
    for (sum, c) in found {
        let of = Residuals { sum, of: count, without_one: false };
        all.push((cloud.score(&of, cloud.form)?, c, of));
    }
    let order = |a: &(f64, Bent, Residuals), b: &(f64, Bent, Residuals)| a.0.total_cmp(&b.0);
    all.sort_by(order);

    if cloud.places > if near.is_some() { 6.0 } else { 5.0 } {
        let starts_all: Vec<Bent> = all.iter().map(|x| x.1).collect();
        for i in suspects(&starts_all, points, cloud.same)? {
            let Some(at) = points.get(i) else { continue };
            let out: Vec<bool> = points.iter().map(|q| is_one(at, q, cloud.same)).collect();
            let left = out.iter().filter(|x| !**x).count();
            if left < 5 {
                continue;
            }
            let mut without = Vec::new();
            for c in &starts_all {
                add(solve(*c, points, &out, np, 40), near, &mut without)?;
            }
            for (_, d) in cloud.directions.iter().enumerate().filter(|(i, _)| *i < 3 || i % 2 == 0) {
                for start in starts(*d, points, k).into_iter().flatten().flatten() {
                    add(solve(start, points, &out, np, 25), near, &mut without)?;
                }
            }
            for c in without {
                if let Some(sum) = c.sum(points, &out) {
                    let of = Residuals { sum, of: left as f64, without_one: true };
                    all.push((cloud.score(&of, cloud.form)?, c, of));
                }
            }
        }
        all.sort_by(order);
    }

    let Some(lowest) = all.first().map(|x| x.0) else { return Ok(Some(Doubt { others: Vec::new(), wide: true })) };
    let mut differ: Vec<Bent> = Vec::new();
    // A rough part shows it in the best of them all.
    let mut rough = f64::INFINITY;
    for (.., of) in &all {
        rough = f::total_min(rough, of.sum / of.of)?;
    }
    let rough = f::total_max(cloud.form, ROUGH * f::sqrt(rough)?)?;
    let mut lowest_rough = f64::INFINITY;
    for (.., of) in &all {
        lowest_rough = f::total_min(lowest_rough, cloud.score(of, rough)?)?;
    }
    for (score, c, of) in &all {
        let across = apart(c.d, own.d)? && cloud.score(of, rough)? <= lowest_rough + LIMIT;
        if !(across || *score <= lowest + LIMIT) || !c.differs(&own, RATIO)? {
            continue;
        }
        let mut new = true;
        for o in &differ {
            new = new && c.differs(o, RATIO)? && !(cloud.is_flat(c) && cloud.is_flat(o));
        }
        if new {
            differ.push(*c);
        }
    }
    if k.is_none() {
        for up in [true, false] {
            if let Some(end) = end_of_valley(&cloud, own, up, lowest)? {
                differ.push(end);
            }
        }
    }
    if differ.is_empty() {
        // Five places lie on a cylinder whatever they are of.
        let few = near.is_none() && cloud.places <= 5.0;
        return Ok(few.then_some(Doubt { others: Vec::new(), wide: true }));
    }
    let (mut others, mut wide) = (Vec::new(), false);
    for c in &differ {
        wide = wide || c.differs(&own, WIDE)?;
        others.push(cloud.of(pts, c)?);
    }
    Ok(Some(Doubt { others, wide }))
}

/// The places to leave out, rule 2.
fn suspects(found: &[Bent], points: &[V3], same: f64) -> Result<Vec<usize>, FitError> {
    let mut lead: Vec<Bent> = Vec::new();
    for c in found {
        let mut new = lead.len() < LEAD;
        for o in &lead {
            new = new && c.differs(o, RATIO)?;
        }
        if new {
            lead.push(*c);
        }
    }
    let mut out: Vec<usize> = Vec::new();
    for c in &lead {
        let off: Option<Vec<f64>> = points.iter().map(|q| Some(c.at(q)?.off.abs())).collect();
        for by in [held(c, points), off].into_iter().flatten() {
            let mut order: Vec<usize> = (0..points.len()).collect();
            order.sort_by(|a, b| match (by.get(*a), by.get(*b)) {
                (Some(a), Some(b)) => b.total_cmp(a),
                _ => Ordering::Equal,
            });
            for i in order.into_iter().take(TRIES) {
                let Some(q) = points.get(i) else { continue };
                if !out.iter().filter_map(|j| points.get(*j)).any(|o| is_one(o, q, same)) {
                    out.push(i);
                }
            }
        }
    }
    Ok(out)
}

/// How far the radius of the answer can grow, or shrink, with the points still allowing it; `None` if not by [`RATIO`].
fn end_of_valley(cloud: &Cloud, own: Bent, up: bool, lowest: f64) -> Result<Option<Bent>, FitError> {
    let (mut by, mut end, mut from) = (RATIO, None, own);
    for _ in 0..8 {
        from.k = if up { own.k / by } else { own.k * by };
        let Some(c) = solve(from, &cloud.points, &[], 4, 40) else { break };
        let Some(sum) = c.sum(&cloud.points, &[]) else { break };
        if cloud.score(&Residuals { sum, of: cloud.points.len() as f64, without_one: false }, cloud.form)?
            > lowest + LIMIT
        {
            break;
        }
        (end, from) = (Some(c), c);
        by *= by;
    }
    Ok(end)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    /// No direction is farther than 18 degrees from one that the search starts at.
    #[test]
    fn the_directions_leave_no_gap() {
        let all: Vec<V3> = (0..GRID).map(|i| spread(i).unwrap()).collect();
        let mut farthest = 1.0_f64;
        for i in 0..200 {
            for j in 0..200 {
                let (z, t) = ((f64::from(i) + 0.5) / 200.0, core::f64::consts::TAU * f64::from(j) / 200.0);
                let s = (1.0 - z * z).sqrt();
                let v = [s * t.cos(), s * t.sin(), z];
                farthest = farthest.min(all.iter().map(|a| dot(*a, v).abs()).fold(0.0, f64::max));
            }
        }
        assert!(farthest > 18.0_f64.to_radians().cos(), "{}", farthest.acos().to_degrees());
    }

    /// The derivatives are those of the distance.
    #[test]
    fn the_slope_is_that_of_the_distance() {
        let c = Bent::new([0.1, 0.2, 1.0], [1.0, 0.3, 0.0], [0.01, -0.02, 0.03], 1.7).unwrap();
        for q in [[0.3, 0.2, 0.1], [-0.4, 0.3, -0.7], [0.9, -0.2, 0.4]] {
            let slope = c.slope(&c.at(&q).unwrap());
            for i in 0..5 {
                let off = |by: f64| {
                    let mut x = [0.0; 5];
                    x[i] = by;
                    c.moved(&x).unwrap().at(&q).unwrap().off
                };
                let of = (off(1e-6) - off(-1e-6)) / 2e-6;
                assert!((of - slope[i]).abs() < 1e-7, "{i}: {of} {}", slope[i]);
            }
        }
    }
}
