#![forbid(unsafe_code)]

//! Watertight, manifold, consistently outward-oriented isosurface extraction via
//! **Kuhn 6-Tetrahedra Marching Tetrahedra** + optional local-gradient sub-voxel vertex
//! projection (`D0`, KNP-1).
//!
//! Because every voxel cube is decomposed into the 6 positive-volume Kuhn simplices along the
//! main cube diagonal `(0,0,0) -> (1,1,1)`, opposite faces of every cell share the exact same
//! translated diagonal. Consequently, for any interior object whose outer boundary voxels lie
//! strictly below `threshold`, the extracted `fid_geo_types::Mesh` is mathematically guaranteed
//! to certify `closed == true`, `oriented == true`, `boundary_edges == 0`,
//! `nonmanifold_edges == 0`, `misoriented_pairs == 0`, and `degenerate == 0`.

use crate::error::CtVoxelError;
use crate::grid::VoxelGrid;
use crate::threshold::{refine_surface_point, SubvoxelConfig};
use fid_geo_types::{digest_mesh, Mesh};
use fid_types::Digest;
use std::collections::BTreeMap;

/// Default maximum extracted vertices before failing closed with `BudgetExceeded`.
pub const DEFAULT_MAX_VERTICES: usize = 20_000_000;

/// Options controlling watertight isosurface extraction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IsosurfaceOptions {
    /// When `true`, project every unique extracted mesh vertex onto the continuous
    /// `I(p) = threshold` isosurface along the local gradient normal (`subvoxel` config).
    /// Topology is strictly preserved while eliminating $O(h^2)$ linear edge bias.
    pub subvoxel_refinement: bool,
    /// Configuration for sub-voxel vertex refinement.
    pub subvoxel: SubvoxelConfig,
    /// Upper bound on unique vertices before failing closed.
    pub max_vertices: usize,
}

impl Default for IsosurfaceOptions {
    fn default() -> Self {
        Self { subvoxel_refinement: true, subvoxel: SubvoxelConfig::default(), max_vertices: DEFAULT_MAX_VERTICES }
    }
}

/// Result of watertight isosurface extraction.
#[derive(Debug, Clone, PartialEq)]
pub struct IsosurfaceResult {
    /// Validated `fid-geo-types` indexed triangle mesh with certified `TopologyFacts`.
    pub mesh: Mesh,
    /// Threshold used for extraction.
    pub threshold: f64,
    /// Number of unique vertices refined by local-gradient sub-voxel projection.
    pub refined_vertices: u64,
    /// Number of vertices kept at linear edge crossings (refinement disabled or zero gradient).
    pub unrefined_vertices: u64,
    /// `D0` canonical SHA-256 digest of the extracted `Mesh`.
    pub mesh_digest: Digest,
}

/// Bit-encoded cube corner offsets `[dx, dy, dz]` for corner index `c = dx | (dy << 1) | (dz << 2)`.
const CORNER_OFFSETS: [[usize; 3]; 8] = [
    [0, 0, 0], // 0
    [1, 0, 0], // 1
    [0, 1, 0], // 2
    [1, 1, 0], // 3
    [0, 0, 1], // 4
    [1, 0, 1], // 5
    [0, 1, 1], // 6
    [1, 1, 1], // 7
];

/// The 6 positive-orientation Kuhn tetrahedra partitioning `[0,1]^3` along `(0,0,0) -> (1,1,1)`.
/// Every tuple `[a, b, c, d]` satisfies `((p_b - p_a) x (p_c - p_a)) . (p_d - p_a) == +1`.
const KUHN_TETS: [[usize; 4]; 6] = [
    [0, 1, 3, 7], // (x, y, z)
    [0, 1, 7, 5], // (x, z, y) swapped to det = +1
    [0, 2, 7, 3], // (y, x, z) swapped to det = +1
    [0, 2, 6, 7], // (y, z, x)
    [0, 4, 5, 7], // (z, x, y)
    [0, 4, 7, 6], // (z, y, x) swapped to det = +1
];

/// Extracts a watertight, outward-oriented triangle `Mesh` at `I(p) = threshold` using
/// Kuhn 6-Tetrahedra Marching Tetrahedra with optional sub-voxel gradient refinement (`D0`, KNP-1).
pub fn extract_isosurface_mesh(
    grid: &VoxelGrid,
    threshold: f64,
    opts: &IsosurfaceOptions,
) -> Result<IsosurfaceResult, CtVoxelError> {
    if !threshold.is_finite() {
        return Err(CtVoxelError::InvalidThreshold { detail: "threshold must be finite" });
    }
    if opts.max_vertices == 0 {
        return Err(CtVoxelError::InvalidParameter { field: "max_vertices", detail: "must be at least 1" });
    }
    if opts.subvoxel_refinement {
        opts.subvoxel.validate()?;
    }

    let [nx, ny, nz] = grid.dims();
    let origin = grid.origin_m();
    let spacing = grid.spacing_m();
    let vals = grid.values();

    let mut edge_to_vert: BTreeMap<(u64, u64), u64> = BTreeMap::new();
    let mut vertices: Vec<[f64; 3]> = Vec::new();
    let mut triangles: Vec<[u64; 3]> = Vec::new();

    for z in 0..(nz - 1) {
        for y in 0..(ny - 1) {
            for x in 0..(nx - 1) {
                let mut c_idx = [0u64; 8];
                let mut c_val = [0.0f64; 8];
                let mut c_pos = [[0.0f64; 3]; 8];
                let mut mask_cube = 0u8;

                for c in 0..8usize {
                    let [dx, dy, dz] = CORNER_OFFSETS[c];
                    let cx = x + dx;
                    let cy = y + dy;
                    let cz = z + dz;
                    let lin = cx + nx * (cy + ny * cz);
                    let v = *vals.get(lin).ok_or(CtVoxelError::InvalidDimensions {
                        dims: grid.dims(),
                        detail: "voxel index out of bounds",
                    })?;
                    c_idx[c] = lin as u64;
                    c_val[c] = v;
                    c_pos[c] = [
                        origin[0] + (cx as f64) * spacing[0],
                        origin[1] + (cy as f64) * spacing[1],
                        origin[2] + (cz as f64) * spacing[2],
                    ];
                    if v >= threshold {
                        mask_cube |= 1u8 << c;
                    }
                }

                // Fast skip cells entirely inside or entirely outside the isosurface.
                if mask_cube == 0 || mask_cube == 0xFF {
                    continue;
                }

                for tet in &KUHN_TETS {
                    let mut tet_mask = 0u8;
                    for (bit, &ci) in tet.iter().enumerate() {
                        if (mask_cube & (1u8 << ci)) != 0 {
                            tet_mask |= 1u8 << bit;
                        }
                    }
                    if tet_mask == 0 || tet_mask == 0x0F {
                        continue;
                    }

                    // Emit 1 or 2 outward-oriented triangles for this simplex.
                    emit_tet_triangles(
                        *tet,
                        tet_mask,
                        &c_idx,
                        &c_val,
                        &c_pos,
                        threshold,
                        opts.max_vertices,
                        &mut edge_to_vert,
                        &mut vertices,
                        &mut triangles,
                    )?;
                }
            }
        }
    }

    let mut refined_vertices = 0u64;
    let mut unrefined_vertices = 0u64;
    if opts.subvoxel_refinement {
        for v in &mut vertices {
            if let Some(refined) = refine_surface_point(grid, *v, threshold, &opts.subvoxel)? {
                *v = refined.position_m;
                refined_vertices += 1;
            } else {
                unrefined_vertices += 1;
            }
        }
    } else {
        unrefined_vertices = vertices.len() as u64;
    }

    let mesh = Mesh::from_points(grid.frame(), &vertices, &triangles)?;
    let mesh_digest = Digest::from_bytes(digest_mesh(&mesh).to_bytes());
    Ok(IsosurfaceResult { mesh, threshold, refined_vertices, unrefined_vertices, mesh_digest })
}

#[allow(clippy::too_many_arguments)]
fn get_or_insert_edge_vertex(
    ca: usize,
    cb: usize,
    c_idx: &[u64; 8],
    c_val: &[f64; 8],
    c_pos: &[[f64; 3]; 8],
    threshold: f64,
    max_vertices: usize,
    edge_to_vert: &mut BTreeMap<(u64, u64), u64>,
    vertices: &mut Vec<[f64; 3]>,
) -> Result<u64, CtVoxelError> {
    let ia = c_idx[ca];
    let ib = c_idx[cb];
    // Canonical ordered endpoint pair so shared edges compute bit-identical coordinates!
    let (lo_c, hi_c, key) = if ia < ib { (ca, cb, (ia, ib)) } else { (cb, ca, (ib, ia)) };
    if let Some(&vid) = edge_to_vert.get(&key) {
        return Ok(vid);
    }
    if vertices.len() >= max_vertices {
        return Err(CtVoxelError::BudgetExceeded { needed: (vertices.len() as u64) + 1, limit: max_vertices as u64 });
    }
    let va = c_val[lo_c];
    let vb = c_val[hi_c];
    let denom = vb - va;
    let t = if denom == 0.0 || !denom.is_finite() { 0.5 } else { (threshold - va) / denom };
    let t_clamped = fid_num::f::total_clamp(t, 0.0, 1.0)?;
    let pa = c_pos[lo_c];
    let pb = c_pos[hi_c];
    let p =
        [pa[0] + t_clamped * (pb[0] - pa[0]), pa[1] + t_clamped * (pb[1] - pa[1]), pa[2] + t_clamped * (pb[2] - pa[2])];
    let vid = vertices.len() as u64;
    vertices.push(p);
    edge_to_vert.insert(key, vid);
    Ok(vid)
}

/// Emits outward-oriented triangles for one positively oriented Kuhn tetrahedron `t = [t0,t1,t2,t3]`.
///
/// Every case uses an **even permutation** of `(t0, t1, t2, t3)` (preserving positive volume
/// determinant `+1`) so triangle normals consistently point from inside (`v >= threshold`)
/// to outside (`v < threshold`).
#[allow(clippy::too_many_arguments)]
fn emit_tet_triangles(
    t: [usize; 4],
    mask: u8,
    c_idx: &[u64; 8],
    c_val: &[f64; 8],
    c_pos: &[[f64; 3]; 8],
    threshold: f64,
    max_vertices: usize,
    edge_to_vert: &mut BTreeMap<(u64, u64), u64>,
    vertices: &mut Vec<[f64; 3]>,
    triangles: &mut Vec<[u64; 3]>,
) -> Result<(), CtVoxelError> {
    let mut edge = |a: usize, b: usize| -> Result<u64, CtVoxelError> {
        get_or_insert_edge_vertex(a, b, c_idx, c_val, c_pos, threshold, max_vertices, edge_to_vert, vertices)
    };

    // Helper for 1-inside case given even permutation [in0, out1, out2, out3]:
    // outward triangle is (e(in0, out1), e(in0, out2), e(in0, out3)).
    // Helper for 1-outside (3-inside) case given even permutation [out0, in1, in2, in3]:
    // outward triangle is (e(out0, in1), e(out0, in3), e(out0, in2)).
    // Helper for 2-inside case given even permutation [in0, in1, out2, out3]:
    // outward quad is (e02, e13, e12) + (e02, e03, e13).
    match mask {
        // 1 vertex inside (even permutations placing the inside vertex first):
        0b0001 => {
            let p = [t[0], t[1], t[2], t[3]];
            triangles.push([edge(p[0], p[1])?, edge(p[0], p[2])?, edge(p[0], p[3])?]);
        }
        0b0010 => {
            let p = [t[1], t[0], t[3], t[2]];
            triangles.push([edge(p[0], p[1])?, edge(p[0], p[2])?, edge(p[0], p[3])?]);
        }
        0b0100 => {
            let p = [t[2], t[0], t[1], t[3]];
            triangles.push([edge(p[0], p[1])?, edge(p[0], p[2])?, edge(p[0], p[3])?]);
        }
        0b1000 => {
            let p = [t[3], t[0], t[2], t[1]];
            triangles.push([edge(p[0], p[1])?, edge(p[0], p[2])?, edge(p[0], p[3])?]);
        }

        // 3 vertices inside / 1 vertex outside (even permutations placing the outside vertex first):
        0b1110 => {
            let p = [t[0], t[1], t[2], t[3]];
            triangles.push([edge(p[0], p[1])?, edge(p[0], p[3])?, edge(p[0], p[2])?]);
        }
        0b1101 => {
            let p = [t[1], t[0], t[3], t[2]];
            triangles.push([edge(p[0], p[1])?, edge(p[0], p[3])?, edge(p[0], p[2])?]);
        }
        0b1011 => {
            let p = [t[2], t[0], t[1], t[3]];
            triangles.push([edge(p[0], p[1])?, edge(p[0], p[3])?, edge(p[0], p[2])?]);
        }
        0b0111 => {
            let p = [t[3], t[0], t[2], t[1]];
            triangles.push([edge(p[0], p[1])?, edge(p[0], p[3])?, edge(p[0], p[2])?]);
        }

        // 2 vertices inside / 2 vertices outside (even permutations placing [in0, in1, out2, out3]):
        0b0011 => {
            let p = [t[0], t[1], t[2], t[3]];
            let e02 = edge(p[0], p[2])?;
            let e03 = edge(p[0], p[3])?;
            let e12 = edge(p[1], p[2])?;
            let e13 = edge(p[1], p[3])?;
            triangles.push([e02, e13, e12]);
            triangles.push([e02, e03, e13]);
        }
        0b0101 => {
            let p = [t[0], t[2], t[3], t[1]];
            let e02 = edge(p[0], p[2])?;
            let e03 = edge(p[0], p[3])?;
            let e12 = edge(p[1], p[2])?;
            let e13 = edge(p[1], p[3])?;
            triangles.push([e02, e13, e12]);
            triangles.push([e02, e03, e13]);
        }
        0b1001 => {
            let p = [t[0], t[3], t[1], t[2]];
            let e02 = edge(p[0], p[2])?;
            let e03 = edge(p[0], p[3])?;
            let e12 = edge(p[1], p[2])?;
            let e13 = edge(p[1], p[3])?;
            triangles.push([e02, e13, e12]);
            triangles.push([e02, e03, e13]);
        }
        0b0110 => {
            let p = [t[1], t[2], t[0], t[3]];
            let e02 = edge(p[0], p[2])?;
            let e03 = edge(p[0], p[3])?;
            let e12 = edge(p[1], p[2])?;
            let e13 = edge(p[1], p[3])?;
            triangles.push([e02, e13, e12]);
            triangles.push([e02, e03, e13]);
        }
        0b1010 => {
            let p = [t[1], t[3], t[2], t[0]];
            let e02 = edge(p[0], p[2])?;
            let e03 = edge(p[0], p[3])?;
            let e12 = edge(p[1], p[2])?;
            let e13 = edge(p[1], p[3])?;
            triangles.push([e02, e13, e12]);
            triangles.push([e02, e03, e13]);
        }
        0b1100 => {
            let p = [t[2], t[3], t[0], t[1]];
            let e02 = edge(p[0], p[2])?;
            let e03 = edge(p[0], p[3])?;
            let e12 = edge(p[1], p[2])?;
            let e13 = edge(p[1], p[3])?;
            triangles.push([e02, e13, e12]);
            triangles.push([e02, e03, e13]);
        }
        _ => {}
    }
    Ok(())
}
