//! Finding what is wrong with a mesh (spec node `SCAN.MESHOP.REPAIR.DETECT`).
//!
//! | kind | what | location |
//! |---|---|---|
//! | self-intersection | two triangles with a common point they should not have | both triangles, ascending |
//! | non-manifold edge | an edge of three or more triangles | its vertices, ascending |
//! | non-manifold vertex | a vertex whose triangles form several fans | the vertex |
//! | duplicate | a triangle with the vertices of an earlier one | the triangle, the first of the set |
//! | degenerate | a repeated index, collinear corners, or an area below the threshold | the triangle |
//! | winding | an edge that both its triangles run through in the same direction | its vertices |
//!
//! Edges, fans and vertices are those of SCAN.POLY.QUAL: by vertex number, without triangles that
//! repeat one. Locations are in ascending order of their numbers, with a point in metres.
//!
//! # Self-intersection
//!
//! Decided by exact signs, never by a tolerance. Two triangles without a common corner intersect when
//! they touch at all; with one common corner, when they share another point; with a common edge, when
//! they lie in one plane on the same side of it. Corners with identical coordinates are common, so
//! the seams of a triangle soup are not intersections. Duplicates and triangles with collinear
//! corners are not tested. The candidates come from a triangle tree.
use crate::edit::{add, area, edge, norm, scale, sides, sub, vertices, Result, Tri, BAD, V};
use crate::exact::{flat_axes, segment_meets, side, turn};
use crate::MeshOpError;
use fid_geo_dist::batch::{map_indexed, BatchConfig, MapError};
use fid_geo_index::PrimitiveBvh;
use fid_geo_types::Mesh;
use std::cmp::Ordering;
use std::sync::atomic::AtomicBool;

/// Default number of locations kept per kind.
pub const DEFAULT_LOCATIONS: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DefectOptions {
    /// Locations kept per kind; the counts are always complete.
    pub max_locations: usize,
    /// Area in square metres below which a triangle is degenerate; above zero.
    pub degenerate_area: f64,
    /// Whether to look for self-intersections, the slowest part.
    pub intersections: bool,
    pub threads: usize,
}
impl Default for DefectOptions {
    fn default() -> Self {
        DefectOptions {
            max_locations: DEFAULT_LOCATIONS,
            degenerate_area: crate::DEFAULT_DEGENERATE_AREA,
            intersections: true,
            threads: 1,
        }
    }
}

/// One defect: triangle or vertex numbers as the module documentation says, and a point there.
#[derive(Debug, Clone, PartialEq)]
pub struct Location {
    pub ids: Vec<u64>,
    pub point: V,
}

/// All defects of one kind.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    pub count: u64,
    /// The first ones, up to the limit.
    pub locations: Vec<Location>,
}
impl Found {
    fn add(&mut self, limit: usize, ids: Vec<u64>, point: V) {
        self.count += 1;
        if self.locations.len() < limit {
            self.locations.push(Location { ids, point });
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DefectReport {
    pub self_intersections: Found,
    pub nonmanifold_edges: Found,
    pub nonmanifold_vertices: Found,
    pub duplicates: Found,
    pub degenerates: Found,
    pub winding: Found,
}
impl DefectReport {
    /// Every kind with its wire name, in report order.
    pub fn kinds(&self) -> [(&'static str, &Found); 6] {
        [
            ("self_intersections", &self.self_intersections),
            ("nonmanifold_edges", &self.nonmanifold_edges),
            ("nonmanifold_vertices", &self.nonmanifold_vertices),
            ("duplicates", &self.duplicates),
            ("degenerates", &self.degenerates),
            ("winding_inconsistencies", &self.winding),
        ]
    }
    pub fn is_clean(&self) -> bool {
        self.kinds().iter().all(|(_, f)| f.count == 0)
    }
}

/// Whether a triangle repeats a vertex number.
pub(crate) fn repeats([a, b, c]: Tri) -> bool {
    a == b || b == c || c == a
}
pub(crate) fn corners(v: &[V], t: Tri) -> Result<[V; 3]> {
    let get = |i: u64| v.get(i as usize).copied().ok_or(MeshOpError::Op { code: "scan.mesh.invalid_index" });
    Ok([get(t[0])?, get(t[1])?, get(t[2])?])
}
/// Whether a triangle is degenerate for the detector and the repair.
pub(crate) fn degenerate(v: &[V], t: Tri, threshold: f64) -> Result<bool> {
    Ok(repeats(t) || flat_axes(corners(v, t)?)?.is_none() || area(v, t)? < threshold)
}
/// The triangles that repeat the vertices of an earlier one: (triangle, first of its set).
pub(crate) fn duplicates(triangles: &[Tri]) -> Vec<(usize, usize)> {
    let mut keys: Vec<(Tri, usize)> = triangles
        .iter()
        .enumerate()
        .filter(|(_, t)| !repeats(**t))
        .map(|(i, t)| {
            let mut k = *t;
            k.sort_unstable();
            (k, i)
        })
        .collect();
    keys.sort_unstable();
    let mut out: Vec<(usize, usize)> =
        keys.chunk_by(|a, b| a.0 == b.0).flat_map(|g| g[1..].iter().map(|k| (k.1, g[0].1))).collect();
    out.sort_unstable();
    out
}
/// The triangles at every edge: (edge, triangle, whether it runs from the lower to the higher
/// vertex), sorted.
pub(crate) fn half_edges(triangles: &[Tri]) -> Vec<([u64; 2], usize, bool)> {
    let mut out: Vec<_> = triangles
        .iter()
        .enumerate()
        .filter(|(_, t)| !repeats(**t))
        .flat_map(|(i, t)| sides(*t).map(|[a, b, _]| (edge(a, b), i, a < b)))
        .collect();
    out.sort_unstable();
    out
}
/// The fans of every vertex with several: (vertex, its fans by their lowest triangle, each sorted).
pub(crate) fn split_fans(triangles: &[Tri]) -> Vec<(u64, Vec<Vec<usize>>)> {
    let mut at: Vec<(u64, usize)> =
        triangles.iter().enumerate().filter(|(_, t)| !repeats(**t)).flat_map(|(i, t)| t.map(|v| (v, i))).collect();
    at.sort_unstable();
    let mut out = Vec::new();
    for group in at.chunk_by(|a, b| a.0 == b.0) {
        let v = group[0].0;
        // (other end of an edge at v, position in the group)
        let mut spokes: Vec<(u64, usize)> = Vec::with_capacity(2 * group.len());
        for (k, (_, t)) in group.iter().enumerate() {
            spokes.extend(triangles[*t].iter().filter(|w| **w != v).map(|w| (*w, k)));
        }
        spokes.sort_unstable();
        let mut root: Vec<usize> = (0..group.len()).collect();
        let find = |root: &mut Vec<usize>, mut k: usize| {
            while root[k] != k {
                root[k] = root[root[k]];
                k = root[k];
            }
            k
        };
        for pair in spokes.windows(2).filter(|p| p[0].0 == p[1].0) {
            let (a, b) = (find(&mut root, pair[0].1), find(&mut root, pair[1].1));
            root[a.max(b)] = a.min(b);
        }
        let mut fans: Vec<Vec<usize>> = Vec::new();
        let mut slot = vec![usize::MAX; group.len()];
        for (k, (_, t)) in group.iter().enumerate() {
            let r = find(&mut root, k);
            if slot[r] == usize::MAX {
                slot[r] = fans.len();
                fans.push(Vec::new());
            }
            fans[slot[r]].push(*t);
        }
        if fans.len() > 1 {
            out.push((v, fans));
        }
    }
    out
}

/// Whether two triangles that are neither degenerate nor duplicates share a point beyond their
/// common corners.
pub(crate) fn intersect(s: [V; 3], t: [V; 3]) -> Result<bool> {
    let common: Vec<(usize, usize)> =
        (0..3).flat_map(|i| (0..3).filter(move |&j| s[i] == t[j]).map(move |j| (i, j))).collect();
    let opposite = |s: [V; 3], i: usize, t: [V; 3]| segment_meets(s[(i + 1) % 3], s[(i + 2) % 3], t);
    match common.as_slice() {
        [] => {
            for k in 0..3 {
                if opposite(s, k, t)? || opposite(t, k, s)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        // Another common point can be followed away from the corner until one triangle ends, which is
        // on the side opposite the corner.
        [(i, j)] => Ok(opposite(s, *i, t)? || opposite(t, *j, s)?),
        [(i, j), (k, l)] => {
            let (a, b, p, q) = (s[*i], s[*k], s[3 - i - k], t[3 - j - l]);
            if side(a, b, p, q)? != Ordering::Equal {
                return Ok(false);
            }
            let Some((x, y)) = flat_axes(s)? else { return Ok(false) };
            Ok(turn(a, b, p, x, y)? == turn(a, b, q, x, y)?)
        }
        // The same three corners under other numbers.
        _ => Ok(true),
    }
}

/// Every defect of `mesh` (module documentation).
pub fn detect_defects(mesh: &Mesh, options: &DefectOptions) -> Result<DefectReport> {
    detect_defects_asking(mesh, options, &|| false)
}

/// As [`detect_defects`]; fails with `scan.mesh.cancelled` soon after `cancelled` says so.
pub fn detect_defects_asking(
    mesh: &Mesh,
    options: &DefectOptions,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<DefectReport> {
    if !(options.degenerate_area.is_finite() && options.degenerate_area > 0.) {
        return Err(BAD);
    }
    let v = vertices(mesh)?;
    let triangles: Vec<Tri> = mesh.triangles().collect();
    detect(mesh, &v, &triangles, options, cancelled)
}

fn detect(
    mesh: &Mesh,
    v: &[V],
    triangles: &[Tri],
    options: &DefectOptions,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<DefectReport> {
    let stopped = MeshOpError::Op { code: "scan.mesh.cancelled" };
    let limit = options.max_locations;
    let mut out = DefectReport::default();
    let at = |i: u64| v.get(i as usize).copied().ok_or(BAD);
    let middle = |t: Tri| -> Result<V> {
        let [a, b, c] = corners(v, t)?;
        Ok(scale(add(add(a, b), c), 1. / 3.))
    };
    // Which triangles the intersection test leaves out.
    let mut skip = vec![false; triangles.len()];
    for (i, first) in duplicates(triangles) {
        skip[i] = true;
        out.duplicates.add(limit, vec![i as u64, first as u64], middle(triangles[i])?);
    }
    for (i, &t) in triangles.iter().enumerate() {
        if degenerate(v, t, options.degenerate_area)? {
            skip[i] = skip[i] || repeats(t) || flat_axes(corners(v, t)?)?.is_none();
            out.degenerates.add(limit, vec![i as u64], middle(t)?);
        }
    }
    for g in half_edges(triangles).chunk_by(|a, b| a.0 == b.0) {
        let [a, b] = g[0].0;
        let point = scale(add(at(a)?, at(b)?), 0.5);
        if g.len() > 2 {
            out.nonmanifold_edges.add(limit, vec![a, b], point);
        } else if g.len() == 2 && g[0].2 == g[1].2 {
            out.winding.add(limit, vec![a, b], point);
        }
    }
    for (i, _) in split_fans(triangles) {
        out.nonmanifold_vertices.add(limit, vec![i], at(i)?);
    }
    if options.intersections && !triangles.is_empty() {
        let ids: Vec<u64> = (0..triangles.len() as u64).collect();
        let bvh = PrimitiveBvh::build(mesh, &ids, 1).map_err(|e| MeshOpError::Op { code: e.code() })?;
        // The intersecting partners with a higher number, ascending.
        let partners = |i: usize| -> Result<Vec<usize>> {
            if skip[i] {
                return Ok(Vec::new());
            }
            let s = corners(v, triangles[i])?;
            let bounds = bvh.triangle_aabb(i as u64).ok_or(BAD)?;
            let near = bvh.aabb(&bounds).map_err(|e| MeshOpError::Op { code: e.code() })?;
            let mut hits = Vec::new();
            for j in near.into_iter().map(|j| j as usize).filter(|&j| j > i && !skip[j]) {
                if intersect(s, corners(v, triangles[j])?)? {
                    hits.push(j);
                }
            }
            Ok(hits)
        };
        let config = BatchConfig { threads: options.threads, ..BatchConfig::default() };
        let stop = AtomicBool::new(false);
        let counts = map_indexed(triangles.len(), 0u64, &config, &stop, |i| {
            if i.is_multiple_of(1024) && cancelled() {
                stop.store(true, std::sync::atomic::Ordering::Release);
            }
            partners(i).map(|p| p.len() as u64)
        })
        .map_err(|e| match e {
            MapError::Item { error, .. } => error,
            MapError::InvalidThreads { .. } => BAD,
            MapError::Cancelled => stopped.clone(),
            _ => MeshOpError::AllocationFailed,
        })?;
        for (k, (i, _)) in counts.iter().enumerate().filter(|(_, n)| **n > 0).enumerate() {
            if k.is_multiple_of(1024) && cancelled() {
                return Err(stopped);
            }
            for j in partners(i)? {
                let point = scale(add(middle(triangles[i])?, middle(triangles[j])?), 0.5);
                out.self_intersections.add(limit, vec![i as u64, j as u64], point);
            }
        }
    }
    Ok(out)
}

/// The angle in radians between two triangles at their common edge `a b`, pi when flat, from the
/// corners `p` and `q` opposite it.
pub(crate) fn opening(a: V, b: V, p: V, q: V) -> Result<f64> {
    use crate::edit::{cross, dot};
    let e = sub(b, a);
    let l = dot(e, e);
    if l <= 0. {
        return Ok(0.);
    }
    let out = |p: V| {
        let d = sub(p, a);
        sub(d, scale(e, dot(d, e) / l))
    };
    let (u, w) = (out(p), out(q));
    fid_num::f::atan2(norm(cross(u, w))?, dot(u, w)).map_err(|_| MeshOpError::NonFinite)
}
