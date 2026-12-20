//! Tile-local PREP and FAN, one deterministic global stitch. The input query
//! contract is implemented by both the point tree and the engine's chunk index.
use crate::{
    prep::{cell_of, check_params, morton, prepare_at},
    *,
};
use fid_geo_index::PointIndex;
use fid_geo_types::{Aabb, AttributeSet, Mesh, PointBuffer, PointCloud};
use std::collections::BTreeMap;
type Result<T> = std::result::Result<T, PolyError>;

pub trait TileIndex {
    fn query(&self, b: &Aabb) -> Result<Vec<u64>>;
}
impl TileIndex for PointIndex<'_> {
    fn query(&self, b: &Aabb) -> Result<Vec<u64>> {
        Ok(self.in_box(b)?)
    }
}
#[derive(Debug, Clone, Copy)]
pub struct Budget {
    pub bytes: u64,
    pub tile_cells: u32,
}
impl Default for Budget {
    fn default() -> Self {
        Self { bytes: 2 << 30, tile_cells: 32 }
    }
}
// The budget covers reconstruction scratch and output. Caller-owned input
// storage and its chunk/index caches have independent limits. Reserve for
// simultaneous position, kd, fan, source map and half-edge tables. The full
// path must allow MAX_NEIGHBOURS votes per centre. Tiles pay for the actual
// coalesced candidates at stitch time instead.
const VERTEX_BYTES: u64 = 1024;
const CANDIDATE_BYTES: u64 = 768;
const TILE_POINT_BYTES: u64 = 5120;
pub fn memory_estimate(n: u64) -> u64 {
    n.saturating_mul(TILE_POINT_BYTES + MAX_NEIGHBOURS as u64 * CANDIDATE_BYTES)
}
impl Budget {
    fn check(self, needed: u64) -> Result<()> {
        if needed > self.bytes {
            return Err(PolyError::BudgetExceeded { needed, limit: self.bytes });
        }
        Ok(())
    }
}

type Point = [f64; 3];
/// Callback with original scan index, position and (possibly missing) normal.
pub type Visitor<'a> = dyn FnMut(u64, Point, Option<Point>) -> Result<()> + 'a;
/// Visit rows of a verified input. An absent box is the initial streaming
/// pass that discovers occupied tiles. The visitor may terminate a read early.
pub trait TileSource {
    fn frame(&self) -> fid_geo_types::FrameRef;
    fn origin(&self) -> Result<Point>;
    fn visit(&self, bounds: Option<&Aabb>, emit: &mut Visitor<'_>) -> Result<()>;
}

struct Memory<'a> {
    cloud: &'a PointCloud,
    valid: &'a [bool],
    index: Option<&'a dyn TileIndex>,
}
impl TileSource for Memory<'_> {
    fn frame(&self) -> fid_geo_types::FrameRef {
        self.cloud.frame()
    }
    fn origin(&self) -> Result<Point> {
        Ok(self.cloud.aabb().map_err(|_| PolyError::Inconsistent)?.min())
    }
    fn visit(&self, bounds: Option<&Aabb>, emit: &mut Visitor<'_>) -> Result<()> {
        if self.cloud.len() != self.valid.len() as u64 {
            return Err(PolyError::InvalidParameter { name: "valid", reason: "length mismatch" });
        }
        let mut row = |id: u64| -> Result<()> {
            if self.valid.get(id as usize) == Some(&true) {
                let p = self.cloud.point(id).ok_or(PolyError::Inconsistent)?;
                if bounds.is_none_or(|b| b.contains(p)) {
                    let n = self.cloud.attributes().normal_at(id).ok_or(PolyError::Inconsistent)?;
                    emit(id, p, Some(n))?;
                }
            }
            Ok(())
        };
        if let (Some(index), Some(b)) = (self.index, bounds) {
            for id in index.query(b)? {
                row(id)?;
            }
        } else {
            // A caller without a chunk index still gets bounded scratch.
            // No full-cloud permutation or kd tree is constructed here.
            for id in 0..self.cloud.len() {
                row(id)?;
            }
        }
        Ok(())
    }
}

pub fn reconstruct(c: &PointCloud, valid: &[bool], p: &ReconParams, budget: Budget) -> Result<Stitched> {
    if memory_estimate(c.len()) <= budget.bytes {
        let origin = c.aabb().map_err(|_| PolyError::Inconsistent)?.min();
        return ordered(reconstruct_in_memory(c, valid, p)?, |id| {
            Ok(morton(cell_of(c.point(id).ok_or(PolyError::Inconsistent)?, origin, p.prep.h)?))
        });
    }
    tiled_source(&Memory { cloud: c, valid, index: None }, p, budget)
}

/// STITCH's standalone contract numbers by source. The reconstruction
/// interface numbers by cell Morton code, keeping provenance aligned.
fn ordered(mut out: Stitched, key: impl Fn(u64) -> Result<u128>) -> Result<Stitched> {
    let mut keys = Vec::new();
    for (i, &id) in out.report.vertex_sources.iter().enumerate() {
        keys.push((key(id)?, i));
    }
    keys.sort_unstable();
    let mut new_id = vec![0; keys.len()];
    let mut points = Vec::new();
    let mut normals = [Vec::new(), Vec::new(), Vec::new()];
    let mut sources = Vec::new();
    let mut statuses = Vec::new();
    let mut fans = Vec::new();
    for (i, &(_, j)) in keys.iter().enumerate() {
        new_id[j] = i as u64;
        points.push(out.mesh.vertex(j as u64).ok_or(PolyError::Inconsistent)?);
        let normal = out.mesh.vertex_attrs().normal_at(j as u64).ok_or(PolyError::Inconsistent)?;
        for k in 0..3 {
            normals[k].push(normal[k]);
        }
        sources.push(out.report.vertex_sources[j]);
        statuses.push(out.report.vertex_status[j]);
        fans.push(out.report.fan_status[j]);
    }
    let tris = out.mesh.triangles().map(|t| t.map(|j| new_id[j as usize])).collect();
    out.mesh = Mesh::new(
        out.mesh.frame(),
        PointBuffer::from_points(&points),
        AttributeSet { normal: Some(normals), ..Default::default() },
        tris,
    )
    .map_err(|_| PolyError::Inconsistent)?;
    out.report.vertex_sources = sources;
    out.report.vertex_status = statuses;
    out.report.fan_status = fans;
    Ok(out)
}

pub fn tiled(c: &PointCloud, valid: &[bool], p: &ReconParams, edge: u32, index: &dyn TileIndex) -> Result<Stitched> {
    tiled_source(&Memory { cloud: c, valid, index: Some(index) }, p, Budget { tile_cells: edge, ..Budget::default() })
}

type Vote = ([u64; 3], u8);

/// At most one compressed run per binary level. Equal source triples are
/// reduced immediately, irrespective of the order the tiles were visited.
#[derive(Default)]
struct Runs {
    levels: Vec<Option<Vec<Vote>>>,
    entries: u64,
}
fn merge(a: Vec<Vote>, b: Vec<Vote>) -> Result<Vec<Vote>> {
    let mut merged = Vec::new();
    merged
        .try_reserve_exact(a.len().checked_add(b.len()).ok_or(PolyError::Allocation)?)
        .map_err(|_| PolyError::Allocation)?;
    let (mut left, mut right) = (a.into_iter().peekable(), b.into_iter().peekable());
    while let (Some(x), Some(y)) = (left.peek(), right.peek()) {
        let item = match x.0.cmp(&y.0) {
            std::cmp::Ordering::Less => left.next(),
            std::cmp::Ordering::Greater => right.next(),
            std::cmp::Ordering::Equal => {
                let count = x.1 + y.1;
                if count > 3 {
                    return Err(PolyError::Inconsistent);
                }
                let key = x.0;
                left.next();
                right.next();
                Some((key, count))
            }
        };
        merged.push(item.ok_or(PolyError::Inconsistent)?);
    }
    merged.extend(left);
    merged.extend(right);
    Ok(merged)
}
impl Runs {
    fn push(&mut self, mut run: Vec<Vote>) -> Result<()> {
        run.sort_unstable_by_key(|v| v.0);
        let mut n = 0;
        for i in 0..run.len() {
            if n > 0 && run[n - 1].0 == run[i].0 {
                if run[n - 1].1 == 3 {
                    return Err(PolyError::Inconsistent);
                }
                run[n - 1].1 += 1;
            } else {
                run[n] = run[i];
                n += 1;
            }
        }
        run.truncate(n);
        for slot in &mut self.levels {
            let Some(other) = slot.take() else {
                self.entries += run.capacity() as u64;
                *slot = Some(run);
                return Ok(());
            };
            self.entries -= other.capacity() as u64;
            run = merge(other, run)?;
        }
        self.entries += run.capacity() as u64;
        self.levels.push(Some(run));
        Ok(())
    }
    fn finish(self) -> Result<Vec<Vote>> {
        self.levels.into_iter().flatten().try_fold(Vec::new(), merge)
    }
}

/// Chunk-backed reconstruction. Tiles own complete cells, with the
/// neighbourhood halo used for preparation and local surface fans only.
pub fn tiled_source(source: &dyn TileSource, p: &ReconParams, budget: Budget) -> Result<Stitched> {
    check_params(&p.prep)?;
    crate::fan::check_gap(p.g)?;
    let edge = budget.tile_cells;
    if edge == 0 {
        return Err(PolyError::InvalidParameter { name: "tile", reason: "zero tile edge" });
    }
    let origin = source.origin()?;
    let h = p.prep.h;
    let owner = |cell: [u32; 3]| cell.map(|v| v / edge);
    let mut tiles = BTreeMap::new();
    source.visit(None, &mut |_, point, normal| {
        if normal.is_some() {
            let tile = owner(cell_of(point, origin, h)?);
            let code = morton(tile);
            let next_len = tiles.len() as u64 + 1;
            if let std::collections::btree_map::Entry::Vacant(entry) = tiles.entry(code) {
                budget.check(next_len.saturating_mul(192))?;
                entry.insert(tile);
            }
        }
        Ok(())
    })?;
    let tile_bytes = (tiles.len() as u64).saturating_mul(192);
    let mut runs = Runs::default();
    let mut statuses = Vec::new();
    let mut vs = VertexSet { vertices: Vec::new(), h, smoothing: p.prep.smoothing, max_displacement_m: 0. };
    for tile in tiles.into_values() {
        let retained = tile_bytes
            .saturating_add((vs.vertices.len() as u64).saturating_mul(VERTEX_BYTES))
            .saturating_add(runs.entries.saturating_mul(96));
        let halo = 2. * h + p.g;
        // Re-evaluate the adjacent full cells as well. A clipped adjacent cell
        // cannot affect an owned fan when its nearest edge lies beyond g+h.
        let pad = halo + 2. * h;
        let bounds = |upper: bool| {
            std::array::from_fn(|k| {
                let x = origin[k] + (tile[k] as f64 + if upper { 1. } else { 0. }) * edge as f64 * h;
                let fuzz = 8. * f64::EPSILON * (x.abs() + origin[k].abs());
                if upper {
                    x + pad + fuzz
                } else {
                    x - pad - fuzz
                }
            })
        };
        let b = Aabb::new(bounds(false), bounds(true)).map_err(|_| PolyError::Inconsistent)?;
        let mut rows = Vec::new();
        source.visit(Some(&b), &mut |id, point, normal| {
            if let Some(n) = normal {
                let next = (rows.len() as u64 + 1).saturating_mul(TILE_POINT_BYTES);
                budget.check(retained.saturating_add(next))?;
                rows.try_reserve(1).map_err(|_| PolyError::Allocation)?;
                rows.push((id, point, n));
            }
            Ok(())
        })?;
        rows.sort_unstable_by_key(|r| r.0);
        if rows.windows(2).any(|r| r[0].0 == r[1].0) {
            return Err(PolyError::Inconsistent);
        }
        let points = rows.iter().map(|row| row.1).collect::<Vec<_>>();
        let normals = std::array::from_fn(|k| rows.iter().map(|row| row.2[k]).collect());
        let part = PointCloud::new(
            source.frame(),
            PointBuffer::from_points(&points),
            AttributeSet { normal: Some(normals), ..Default::default() },
        )
        .map_err(|_| PolyError::Inconsistent)?;
        let mut local = prepare_at(&part, &vec![true; rows.len()], &p.prep, origin)?;
        let mut owned = Vec::new();
        for (i, v) in local.vertices.iter_mut().enumerate() {
            v.source = rows.get(v.source as usize).ok_or(PolyError::Inconsistent)?.0;
            if owner(v.cell) == tile {
                vs.max_displacement_m = fid_num::f::total_max(vs.max_displacement_m, v.displacement_m)?;
                vs.vertices.push(*v);
                owned.push(i);
            }
        }
        let fans = crate::fan::owned_fans(&local, p.g, p.prep.threads, Some(owned))?;
        let mut votes = Vec::new();
        votes.try_reserve_exact(fans.iter().map(|fan| fan.triangles.len()).sum()).map_err(|_| PolyError::Allocation)?;
        for fan in fans {
            statuses.push((fan.centre, fan.status));
            for mut tri in fan.triangles {
                tri.sort_unstable();
                votes.push((tri, 1));
            }
        }
        drop(local);
        drop(rows);
        drop(points);
        drop(part);
        let vertex_bytes = (vs.vertices.len() as u64).saturating_mul(VERTEX_BYTES);
        let vote_bytes = runs.entries.saturating_add(votes.capacity() as u64).saturating_mul(96);
        budget.check(tile_bytes.saturating_add(vertex_bytes).saturating_add(vote_bytes))?;
        runs.push(votes)?;
    }
    let votes = runs.finish()?;
    let needed = (vs.vertices.len() as u64)
        .saturating_mul(VERTEX_BYTES)
        .saturating_add((votes.len() as u64).saturating_mul(CANDIDATE_BYTES));
    budget.check(needed)?;
    vs.vertices.sort_unstable_by_key(|v| v.source);
    let mesh = crate::stitch::counted(&vs, source.frame(), statuses, votes)?;
    ordered(mesh, |id| {
        let index = vs.vertices.binary_search_by_key(&id, |v| v.source).map_err(|_| PolyError::Inconsistent)?;
        Ok(morton(vs.vertices[index].cell))
    })
}
