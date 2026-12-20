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
pub fn memory_estimate(n: u64) -> u64 {
    // PREP keys and vertices, kd permutation, and a maximum-sized fan with votes.
    n.saturating_mul(192 + MAX_NEIGHBOURS as u64 * (8 + 24 + 24))
}
pub fn reconstruct(c: &PointCloud, valid: &[bool], p: &ReconParams, budget: Budget) -> Result<Stitched> {
    if memory_estimate(c.len()) <= budget.bytes {
        return ordered(reconstruct_in_memory(c, valid, p)?, c, p.prep.h);
    }
    let index = PointIndex::build(c.buffer(), 1)?;
    tiled(c, valid, p, budget.tile_cells, &index)
}

/// STITCH's standalone contract numbers by source. The reconstruction
/// interface numbers by cell Morton code, keeping provenance aligned.
fn ordered(mut out: Stitched, c: &PointCloud, h: f64) -> Result<Stitched> {
    let origin = c.aabb().map_err(|_| PolyError::Inconsistent)?.min();
    let mut keys = Vec::new();
    for (i, &id) in out.report.vertex_sources.iter().enumerate() {
        keys.push((morton(cell_of(c.point(id).ok_or(PolyError::Inconsistent)?, origin, h)?), i));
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
        c.frame(),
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
    check_params(&p.prep)?;
    crate::fan::check_gap(p.g)?;
    if edge == 0 || valid.len() as u64 != c.len() {
        return Err(PolyError::InvalidParameter { name: "tile", reason: "invalid edge or validity mask" });
    }
    let origin = c.aabb().map_err(|_| PolyError::Inconsistent)?.min();
    let h = p.prep.h;
    let mut tiles = BTreeMap::new();
    let owner = |cell: [u32; 3]| cell.map(|v| v / edge);
    for (i, &ok) in valid.iter().enumerate() {
        if ok {
            let point = c.point(i as u64).ok_or(PolyError::Inconsistent)?;
            let tile = owner(cell_of(point, origin, h)?);
            tiles.insert(morton(tile), tile);
        }
    }
    let mut vs = VertexSet { vertices: Vec::new(), h, smoothing: p.prep.smoothing, max_displacement_m: 0. };
    let mut runs = Vec::new();
    for tile in tiles.into_values() {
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
        let mut ids = index.query(&b)?;
        ids.sort_unstable();
        ids.dedup();
        ids.retain(|&i| valid.get(i as usize) == Some(&true));
        let mut points = Vec::new();
        let mut normals = [Vec::new(), Vec::new(), Vec::new()];
        for &id in &ids {
            points.push(c.point(id).ok_or(PolyError::Inconsistent)?);
            let n = c.attributes().normal_at(id).ok_or(PolyError::Inconsistent)?;
            for k in 0..3 {
                normals[k].push(n[k]);
            }
        }
        let part = PointCloud::new(
            c.frame(),
            PointBuffer::from_points(&points),
            AttributeSet { normal: Some(normals), ..Default::default() },
        )
        .map_err(|_| PolyError::Inconsistent)?;
        let mut local = prepare_at(&part, &vec![true; ids.len()], &p.prep, origin)?;
        let mut owned = Vec::new();
        for (i, v) in local.vertices.iter_mut().enumerate() {
            v.source = *ids.get(v.source as usize).ok_or(PolyError::Inconsistent)?;
            if owner(v.cell) == tile {
                vs.max_displacement_m = fid_num::f::total_max(vs.max_displacement_m, v.displacement_m)?;
                vs.vertices.push(*v);
                owned.push(i);
            }
        }
        let mut run = crate::fan::owned_fans(&local, p.g, p.prep.threads, Some(owned))?;
        run.sort_unstable_by_key(|f| f.centre);
        runs.push(run);
    }
    // Each centre owns exactly one sorted fan run entry, merged by source.
    let mut merged = BTreeMap::new();
    for fan in runs.into_iter().flatten() {
        if merged.insert(fan.centre, fan).is_some() {
            return Err(PolyError::Inconsistent);
        }
    }
    let fs = merged.into_values().collect::<Vec<_>>();
    ordered(stitch(&fs, &vs, c.frame())?, c, h)
}
