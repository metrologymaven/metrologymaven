//! Ray-cast wall thickness, definition `thk.ray.v1` (spec node `SCAN.THK.RAY`).
//!
//! From a point `p` with outward unit normal `n` the ray `p - s n` runs into the material. The
//! thickness is the `s` of its first hit with `s > epsilon`. The point is `NO_MATCH` when there is no
//! hit up to the maximum thickness, when the first hit is a synthesized triangle, or when the angle
//! between the ray and the outward normal there is above the cutoff.
//!
//! # Mesh
//!
//! Triangles touching the start vertex are skipped. The intersection shears the triangle so that the
//! ray is the z axis and takes the signs of the three edge functions (Woop, Benthin and Wald's
//! watertight test [unverified citation detail]). Two triangles sharing an edge evaluate the same products there, so a ray through
//! an edge or a vertex cannot slip between them. Hits are ordered by `s`, then by triangle number.
//!
//! # Cloud
//!
//! The hit is the point of the opposite side with the smallest `s` among those within the corridor
//! radius of the ray (ties: lowest index). `s` is its projection onto the ray. The ray is searched in
//! steps with balls that cover the corridor.

use crate::field::{Outcome, ThicknessFieldBuilder};
use crate::wall::{along, angle, cross, dot, sub, unit, CloudSurface, Kind, MeshSurface, SurfaceView, WallParams, V3};
use crate::ThkError;
use fid_geo_dist::batch::BatchConfig;
use std::sync::atomic::AtomicBool;

/// Most corridor steps along one ray.
const MAX_STEPS: f64 = 1e6;

/// Measures every selected point of `surface` into `out`.
pub fn ray_thickness(
    surface: &SurfaceView<'_>,
    params: &WallParams,
    selection: Option<&[bool]>,
    config: &BatchConfig,
    cancel: &AtomicBool,
    out: &mut ThicknessFieldBuilder,
) -> Result<(), ThkError> {
    params.check()?;
    match &surface.kind {
        Kind::Mesh(m) => surface.each(selection, config, cancel, out, |i, p, n| on_mesh(m, i, p, n, params)),
        Kind::Cloud(c) => {
            let corridor = params.corridor.ok_or(ThkError::BadParameter("corridor"))?;
            if params.max_thickness / corridor > MAX_STEPS {
                return Err(ThkError::BadParameter("corridor"));
            }
            surface.each(selection, config, cancel, out, |_, p, n| on_cloud(surface, c, p, n, corridor, params))
        }
    }
}

fn accept(s: f64, d: &V3, normal: Option<V3>, params: &WallParams) -> Outcome {
    match normal.and_then(|n| angle(d, &n)) {
        Some(a) if a <= params.max_angle => Outcome::Valid(s),
        _ => Outcome::NoMatch,
    }
}

fn on_mesh(m: &MeshSurface<'_>, start: usize, p: &V3, n: &V3, params: &WallParams) -> Result<Outcome, ThkError> {
    let d = n.map(|x| 0.0 - x);
    let near = m.bvh.ray(*p, d, 0.0, params.max_thickness).map_err(|e| ThkError::Surface(e.code()))?;
    let shear = Shear::new(&d);
    let mut best: Option<(f64, u64)> = None;
    for t in near {
        let (corners, ids) = m.corners(t).ok_or(ThkError::Surface("triangle index"))?;
        if m.touches(&ids, start) {
            continue;
        }
        if let Some(s) = shear.hit(p, &corners) {
            if s > params.epsilon && s <= params.max_thickness && best.is_none_or(|b| s < b.0) {
                best = Some((s, t));
            }
        }
    }
    let Some((s, t)) = best else { return Ok(Outcome::NoMatch) };
    if m.synthesized.get(t as usize) != Some(&false) {
        return Ok(Outcome::NoMatch);
    }
    let (c, _) = m.corners(t).ok_or(ThkError::Surface("triangle index"))?;
    Ok(accept(s, &d, unit(&cross(&sub(&c[1], &c[0]), &sub(&c[2], &c[0]))), params))
}

/// The shear that turns the ray direction into the z axis.
struct Shear {
    axes: [usize; 3],
    k: V3,
}

impl Shear {
    fn new(d: &V3) -> Shear {
        let mut z = 0;
        for i in 1..3 {
            if d[i].abs() > d[z].abs() {
                z = i;
            }
        }
        let (x, y) = ((z + 1) % 3, (z + 2) % 3);
        Shear { axes: [x, y, z], k: [d[x] / d[z], d[y] / d[z], 1.0 / d[z]] }
    }

    /// The ray parameter of the hit, on either side of the triangle; its border counts.
    fn hit(&self, o: &V3, corners: &[V3; 3]) -> Option<f64> {
        let [x, y, z] = self.axes;
        let q = corners.map(|c| {
            let v = sub(&c, o);
            [v[x] - self.k[0] * v[z], v[y] - self.k[1] * v[z], self.k[2] * v[z]]
        });
        let edge = |a: &V3, b: &V3| a[0] * b[1] - a[1] * b[0];
        let w = [edge(&q[1], &q[2]), edge(&q[2], &q[0]), edge(&q[0], &q[1])];
        if w.iter().any(|v| *v < 0.0) && w.iter().any(|v| *v > 0.0) {
            return None;
        }
        let det = (w[0] + w[1]) + w[2];
        if det == 0.0 {
            return None;
        }
        let s = ((w[0] * q[0][2] + w[1] * q[1][2]) + w[2] * q[2][2]) / det;
        s.is_finite().then_some(s)
    }
}

fn on_cloud(
    surface: &SurfaceView<'_>,
    c: &CloudSurface,
    p: &V3,
    n: &V3,
    corridor: f64,
    params: &WallParams,
) -> Result<Outcome, ThkError> {
    let d = n.map(|x| 0.0 - x);
    // A ball of radius 1.5 r around every second r of the ray holds the corridor cylinder between.
    let reach = 1.5 * corridor;
    let mut from = 0.0;
    while from < params.max_thickness {
        let to = from + 2.0 * corridor;
        let centre = along(p, from + corridor, &d);
        let near = c.tree.radius(&c.points, centre, reach).map_err(|e| ThkError::Surface(e.code()))?;
        let mut best: Option<(f64, u64)> = None;
        for q in near {
            let Some(other) = surface.normal(q.index as usize) else { continue };
            if dot(&other, n) > 0.0 {
                continue;
            }
            let at = c.points.point(q.index).ok_or(ThkError::Surface("point index"))?;
            let v = sub(&at, p);
            let s = dot(&v, &d);
            let off = along(&v, -s, &d);
            if !(s > params.epsilon && s <= params.max_thickness && s >= from && s < to)
                || dot(&off, &off) > corridor * corridor
            {
                continue;
            }
            if best.is_none_or(|b| s < b.0 || (s == b.0 && q.index < b.1)) {
                best = Some((s, q.index));
            }
        }
        if let Some((s, i)) = best {
            return Ok(accept(s, &d, surface.normal(i as usize), params));
        }
        from = to;
    }
    Ok(Outcome::NoMatch)
}
