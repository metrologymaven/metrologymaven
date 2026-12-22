//! The curvature of the objective of a surface best-fit, put together from every point (`ALN.BFIT.STOP` REQ-010,
//! D-092).
//!
//! The gradient of a fit is `sum w B^T g`, with `B` the motion of a point by the parameters and `g` its pull: `y - q`
//! for `point_to_point` and `n (n . (y - q))` for `point_to_plane`, with the foot `q` and the normal `n` there. Its
//! derivative has two parts:
//!
//! - `sum w B^T (dg/dy) B`. How the pull changes with the place of the point is measured: the point is moved by a small
//!   step along two directions across the vector to its foot, and the foot is searched again. Along that vector the
//!   foot stays. So this is 1 across a corner, 0 in a plane, and in between on a curved face. Two searches for all
//!   points do for any number of parameters.
//! - `sum w g . d^2 y`, because the points move on circles. This is known without a search.
//!
//! All sums run over all points. A sample would not do: where only the curvature holds a direction, the two parts cancel
//! to a small rest, and a sample gets that wrong.
//!
//! A pull that jumps, because the point went over to another face within the small step, says nothing about the
//! curvature. Such a point counts as on a plane. That the whole is right is checked by the steps it leads to.
//!
//! KNP-1: fixed order, no FMA, no hash containers; what goes wrong is `None`.

use core::sync::atomic::AtomicBool;

use fid_geo_frame::Transform;
use fid_geo_types::PointSet;
use fid_num::red;

use super::bestfit::{cross, dot3, sub, Ctx, State, TwistMap};
use super::corr::{correspond, CorrOptions};
use super::metric::Metric;

type V3 = [f64; 3];

/// How far a point is moved, as a part of the size of the data.
const NUDGE: f64 = 1e-7;
/// A pull that changes by more than this many times the step has jumped.
const JUMP: f64 = 16.0;
/// Points per block of the sums.
const BLOCK: usize = 4096;

fn pull(metric: Metric, y: &V3, q: &V3, n: &V3) -> V3 {
    let v = sub(y, q);
    match metric {
        Metric::PointToPoint => v,
        Metric::PointToPlane => n.map(|x| x * dot3(n, &v)),
    }
}

fn unit(v: V3) -> Option<V3> {
    let size = red::norm2(&v).ok()?;
    (size > 0.0).then(|| v.map(|x| x / size))
}

/// Two directions across `u`.
fn across(u: &V3) -> Option<[V3; 2]> {
    let axis = if u[0].abs() < 0.6 { [1.0, 0.0, 0.0] } else { [0.0, 1.0, 0.0] };
    let a = unit(cross(u, &axis))?;
    Some([a, cross(u, &a)])
}

/// The derivative of the gradient at `st` along the directions, row by row, from the points `used`, and how much of it
/// can be noise. `free` are the parameters that the directions are in, `size` is that of the data and `blur` the
/// rounding of a coordinate.
pub(super) fn curvature(
    ctx: &Ctx<'_, '_, '_, '_>,
    st: &State,
    used: &[usize],
    free: &[usize],
    directions: &[Vec<f64>],
    (size, blur): (f64, f64),
    cancel: &AtomicBool,
) -> Option<(Vec<f64>, f64)> {
    let (p, n) = (ctx.params, directions.len());
    let c = st.corr.correspondences();
    let nudge = NUDGE * size;
    let short = 16.0 * blur;

    // The place, the pull and its three directions for each point.
    let mut at: Vec<(V3, V3, [V3; 3], f64)> = Vec::new();
    at.try_reserve_exact(used.len()).ok()?;
    for s in used {
        let (y, q, normal, w) = (st.moved.get(*s)?, c.foot.get(*s)?, c.normal.get(*s)?, ctx.weights.get(*s)?);
        let v = sub(y, q);
        // A vector as short as the rounding points anywhere.
        let u = if red::norm2(&v).ok()? <= short { unit(*normal)? } else { unit(v)? };
        let [a, b] = across(&u)?;
        at.push((*y, pull(p.metric, y, q, normal), [u, a, b], *w));
    }
    // How the pull changes along the three.
    let mut change: Vec<[V3; 3]> = Vec::new();
    change.try_reserve_exact(used.len()).ok()?;
    for ((_, _, [u, ..], _), s) in at.iter().zip(used) {
        // The foot stays when the point moves along the vector to it.
        change.push([pull(p.metric, u, &[0.0; 3], c.normal.get(*s)?), [0.0; 3], [0.0; 3]]);
    }
    for k in 1..3 {
        let moved: Vec<V3> = at
            .iter()
            .map(|(y, _, d, _)| core::array::from_fn(|i| y[i] + nudge * d.get(k).map_or(0.0, |d| d[i])))
            .collect();
        let points = PointSet::from_points(p.frame, &moved).ok()?;
        let options = CorrOptions { max_distance: None, patches: p.scope.patches, threads: p.threads };
        let there = correspond(&points, ctx.reference, &options, cancel).ok()?;
        let there = there.correspondences();
        for (i, (y, (_, g, ..))) in moved.iter().zip(&at).enumerate() {
            let to = pull(p.metric, y, there.foot.get(i)?, there.normal.get(i)?);
            let by = sub(&to, g).map(|x| x / nudge);
            if there.valid.get(i) == Some(&true) && by.iter().all(|x| x.abs() <= JUMP) {
                *change.get_mut(i)?.get_mut(k)? = by;
            }
        }
    }

    // The motions by the directions in the parent frame: a shift of the middle and a turn about it.
    let lock = Transform::Rigid(p.constraints.lock_frame());
    let map = TwistMap::new(&st.lin);
    let [t0, t1, t2, ..] = st.lin.params();
    let pivot = lock.apply_point(&[t0, t1, t2]).ok()?;
    let turn = |v: V3| lock.apply_dir(&v).ok();
    let [a, b, c] = *map.axes();
    let axes = [turn(a)?, turn(b)?, turn(c)?];
    let shifts = [turn([1.0, 0.0, 0.0])?, turn([0.0, 1.0, 0.0])?, turn([0.0, 0.0, 1.0])?];
    let first = at.first()?.0;
    let arm = sub(&first, &pivot);
    let mut motions: Vec<(V3, V3, V3)> = Vec::with_capacity(n);
    for d in directions {
        let mut full = [0.0; 6];
        for (k, x) in free.iter().zip(d) {
            *full.get_mut(*k)? = *x;
        }
        let [a, b, c, e, f, g] = full;
        let mix =
            |v: &[V3; 3], [a, b, c]: V3| -> V3 { core::array::from_fn(|i| (v[0][i] * a + v[1][i] * b) + v[2][i] * c) };
        let w = mix(&axes, [e, f, g]);
        let (s, r) = (mix(&shifts, [a, b, c]), cross(&w, &arm));
        motions.push((core::array::from_fn(|i| s[i] + r[i]), w, [e, f, g]));
    }

    // Both sums in blocks, each entry by the pinned sum.
    let mut entries: Vec<Vec<f64>> = vec![Vec::new(); n * n];
    let (mut force, mut moment) = (vec![Vec::new(); 3], vec![Vec::new(); 9]);
    for (points, changes) in at.chunks(BLOCK).zip(change.chunks(BLOCK)) {
        let mut parts: Vec<Vec<f64>> = vec![Vec::with_capacity(points.len()); n * n + 12];
        for ((y, g, d, w), by) in points.iter().zip(changes) {
            let r = sub(y, &first);
            let along: Vec<V3> = motions
                .iter()
                .map(|(s, turn, _)| {
                    let c = cross(turn, &r);
                    core::array::from_fn(|i| s[i] + c[i])
                })
                .collect();
            for (k, m) in along.iter().enumerate() {
                let [a, b, c] = [0, 1, 2].map(|i| dot3(&d[i], m));
                let answer: V3 = core::array::from_fn(|i| (by[0][i] * a + by[1][i] * b) + by[2][i] * c);
                for (j, other) in along.iter().enumerate() {
                    parts.get_mut(j * n + k)?.push(w * dot3(other, &answer));
                }
            }
            for (i, g) in g.iter().enumerate() {
                parts.get_mut(n * n + i)?.push(w * g);
                for (j, x) in r.iter().enumerate() {
                    parts.get_mut(n * n + 3 + 3 * i + j)?.push(w * g * x);
                }
            }
        }
        for (to, part) in entries.iter_mut().chain(&mut force).chain(&mut moment).zip(&parts) {
            to.push(red::sum(part).ok()?);
        }
    }
    let total = |of: &[Vec<f64>]| of.iter().map(|x| red::sum(x).ok()).collect::<Option<Vec<f64>>>();
    let (mut out, force, moment) = (total(&entries)?, total(&force)?, total(&moment)?);

    // Turns by the three angles follow each other, the last angle outermost. The second derivative of `y` by an inner
    // and an outer one is `outer x (inner x r)`, with r from the pivot.
    let m = |i: usize, j: usize| Some(moment.get(3 * i + j)? + force.get(i)? * arm[j]);
    let trace = m(0, 0)? + m(1, 1)? + m(2, 2)?;
    let mut bend = [[0.0; 3]; 3];
    for (i, inner) in axes.iter().enumerate() {
        for (j, outer) in axes.iter().enumerate().skip(i) {
            let mut x = 0.0;
            for (k, a) in inner.iter().enumerate() {
                for (l, b) in outer.iter().enumerate() {
                    x += a * m(k, l)? * b;
                }
            }
            x -= dot3(inner, outer) * trace;
            *bend.get_mut(i)?.get_mut(j)? = x;
            *bend.get_mut(j)?.get_mut(i)? = x;
        }
    }
    for (j, (_, _, a)) in motions.iter().enumerate() {
        for (k, (_, _, b)) in motions.iter().enumerate() {
            let row: V3 = core::array::from_fn(|i| dot3(&bend[i], b));
            *out.get_mut(j * n + k)? += dot3(a, &row);
        }
    }
    // The odd part comes from edges, where the pull of `point_to_plane` is no derivative.
    let even =
        (0..n * n).map(|x| Some(0.5 * (out.get(x)? + out.get(x % n * n + x / n)?))).collect::<Option<Vec<_>>>()?;
    Some((even, blur / nudge))
}
