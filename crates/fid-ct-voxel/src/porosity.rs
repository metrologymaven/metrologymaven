#![forbid(unsafe_code)]

//! Iterative connected-component internal void / porosity cataloguing (`D0`, KNP-1).
//!
//! Classifies air voxels (`I < threshold`) reachable from any of the 6 outer volume boundary
//! faces as exterior background, then labels every remaining enclosed internal air cavity as
//! an individual pore with deterministic volume, equivalent spherical diameter (`fid_num::f::cbrt`),
//! attenuation-deficit-weighted centroid, bounding box, exposed surface area, and Wadell sphericity.

use crate::error::CtVoxelError;
use crate::grid::{canonical_f64_bits, VoxelGrid};
use core::cmp::Ordering;
use fid_geo_types::Aabb;
use fid_kci::kci::Sha256;
use fid_num::{f as numf, red};
use fid_types::Digest;

/// Voxel neighbourhood connectivity for flood-filling air regions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connectivity {
    /// 6-connectivity (face-adjacent neighbours along `+-x, +-y, +-z`).
    Face6,
    /// 26-connectivity (face-, edge-, and corner-adjacent neighbours in `[-1, 1]^3 \ {0}`).
    Full26,
}

/// Options for internal void / porosity analysis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PorosityOptions {
    /// Neighbourhood connectivity used for exterior background and internal pore flood fills.
    pub connectivity: Connectivity,
    /// Minimum voxel count for a cavity to be reported as a pore (default `1`).
    pub min_voxels: u64,
}

impl Default for PorosityOptions {
    fn default() -> Self {
        Self { connectivity: Connectivity::Face6, min_voxels: 1 }
    }
}

/// Metrological descriptor for one enclosed internal void (pore).
#[derive(Debug, Clone, PartialEq)]
pub struct PoreSpec {
    /// 1-based deterministic rank ID (`1` = largest pore).
    pub id: u32,
    /// Number of air voxels in this enclosed cavity.
    pub voxel_count: u64,
    /// Physical cavity volume `voxel_count * dx * dy * dz` in cubic metres.
    pub volume_m3: f64,
    /// Equivalent spherical diameter `(6 * volume / pi)^(1/3)` in metres.
    pub equivalent_diameter_m: f64,
    /// Attenuation-deficit-weighted (`threshold - I`) centroid in metres.
    pub centroid_m: [f64; 3],
    /// World-space bounding box of the pore voxel centers.
    pub aabb: Aabb,
    /// Exposed voxel-face surface area estimate in square metres.
    pub surface_area_est_m2: f64,
    /// Wadell sphericity `pi^(1/3) * (6 * V)^(2/3) / A` clamped to `[0, 1]`.
    pub sphericity: f64,
}

/// Deterministic `D0` porosity analysis report over a 3D CT volume.
#[derive(Debug, Clone, PartialEq)]
pub struct PorosityReport {
    /// Threshold separating air (`< threshold`) from solid material (`>= threshold`).
    pub threshold: f64,
    /// Total solid material voxels (`>= threshold`).
    pub material_voxels: u64,
    /// Total air voxels connected to the outer volume boundary.
    pub exterior_air_voxels: u64,
    /// Total enclosed internal air voxels across ALL cavities (including below `min_voxels`).
    pub void_voxels: u64,
    /// Physical solid material volume in cubic metres.
    pub material_volume_m3: f64,
    /// Physical enclosed void volume in cubic metres.
    pub void_volume_m3: f64,
    /// Global porosity fraction `void_voxels / (material_voxels + void_voxels)` (`0.0` if no solid).
    pub porosity_fraction: f64,
    /// Enclosed internal pores meeting `min_voxels`, sorted largest-first (`D0`).
    pub pores: Vec<PoreSpec>,
    /// Deterministic `D0` SHA-256 digest of the porosity report.
    pub digest: Digest,
}

const OFFSETS_6: [[isize; 3]; 6] = [[-1, 0, 0], [1, 0, 0], [0, -1, 0], [0, 1, 0], [0, 0, -1], [0, 0, 1]];

/// Analyses enclosed internal voids (porosity) in `grid` below `threshold` using strictly
/// iterative flood fills (zero recursion, `D0`, KNP-1).
pub fn analyse_porosity(
    grid: &VoxelGrid,
    threshold: f64,
    opts: &PorosityOptions,
) -> Result<PorosityReport, CtVoxelError> {
    if !threshold.is_finite() {
        return Err(CtVoxelError::InvalidThreshold { detail: "threshold must be finite" });
    }
    if opts.min_voxels == 0 {
        return Err(CtVoxelError::InvalidParameter { field: "min_voxels", detail: "must be at least 1" });
    }

    let [nx, ny, nz] = grid.dims();
    let total = grid.len();
    let vals = grid.values();
    let [dx, dy, dz] = grid.spacing_m();
    let vox_vol = grid.voxel_volume_m3();
    let area_x = dy * dz;
    let area_y = dx * dz;
    let area_z = dx * dy;

    // Label map: 0 = unvisited air, 1 = solid material, 2 = exterior air, 3 = visited internal void.
    let mut state = Vec::new();
    state.try_reserve_exact(total).map_err(|_| CtVoxelError::AllocationFailed)?;
    let mut material_voxels = 0u64;
    for &v in vals {
        if v >= threshold {
            state.push(1u8);
            material_voxels += 1;
        } else {
            state.push(0u8);
        }
    }

    let mut stack: Vec<usize> = Vec::new();
    let mut exterior_air_voxels = 0u64;

    // Step 1: seed iterative flood fill from all air voxels on the 6 outer volume faces.
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                let on_border = x == 0 || x + 1 == nx || y == 0 || y + 1 == ny || z == 0 || z + 1 == nz;
                if !on_border {
                    continue;
                }
                let idx = x + nx * (y + ny * z);
                if state[idx] == 0 {
                    state[idx] = 2;
                    exterior_air_voxels += 1;
                    stack.push(idx);
                    while let Some(cur) = stack.pop() {
                        let cx = cur % nx;
                        let rem = cur / nx;
                        let cy = rem % ny;
                        let cz = rem / ny;
                        visit_neighbours([cx, cy, cz], [nx, ny, nz], opts.connectivity, |nb| {
                            if state[nb] == 0 {
                                state[nb] = 2;
                                exterior_air_voxels += 1;
                                stack.push(nb);
                            }
                        });
                    }
                }
            }
        }
    }

    // Step 2: collect all enclosed internal air components in canonical (z, y, x) order.
    let mut void_voxels = 0u64;
    let mut raw_pores: Vec<PoreSpec> = Vec::new();
    let mut comp_indices: Vec<usize> = Vec::new();

    for idx in 0..total {
        if state[idx] != 0 {
            continue;
        }
        comp_indices.clear();
        state[idx] = 3;
        stack.push(idx);
        while let Some(cur) = stack.pop() {
            comp_indices.push(cur);
            let cx = cur % nx;
            let rem = cur / nx;
            let cy = rem % ny;
            let cz = rem / ny;
            visit_neighbours([cx, cy, cz], [nx, ny, nz], opts.connectivity, |nb| {
                if state[nb] == 0 {
                    state[nb] = 3;
                    stack.push(nb);
                }
            });
        }

        let count = comp_indices.len() as u64;
        void_voxels += count;
        if count < opts.min_voxels {
            continue;
        }

        // Sort component indices ascending so fixed-order reductions are 100% traversal-independent!
        comp_indices.sort_unstable();

        let mut wx_terms = Vec::new();
        let mut wy_terms = Vec::new();
        let mut wz_terms = Vec::new();
        let mut w_terms = Vec::new();
        wx_terms.try_reserve_exact(comp_indices.len()).map_err(|_| CtVoxelError::AllocationFailed)?;
        wy_terms.try_reserve_exact(comp_indices.len()).map_err(|_| CtVoxelError::AllocationFailed)?;
        wz_terms.try_reserve_exact(comp_indices.len()).map_err(|_| CtVoxelError::AllocationFailed)?;
        w_terms.try_reserve_exact(comp_indices.len()).map_err(|_| CtVoxelError::AllocationFailed)?;

        let first_idx = comp_indices[0];
        let f_pos = index_to_world(grid, first_idx, nx, ny);
        let mut min_p = f_pos;
        let mut max_p = f_pos;
        let mut faces_x = 0u64;
        let mut faces_y = 0u64;
        let mut faces_z = 0u64;

        for &ci in &comp_indices {
            let cx = ci % nx;
            let rem = ci / nx;
            let cy = rem % ny;
            let cz = rem / ny;
            let pos = grid.voxel_center_m(cx, cy, cz);
            for axis in 0..3usize {
                min_p[axis] = numf::total_min(min_p[axis], pos[axis])?;
                max_p[axis] = numf::total_max(max_p[axis], pos[axis])?;
            }
            let deficit = threshold - vals[ci];
            let weight = if deficit > 0.0 && deficit.is_finite() { deficit } else { 1.0 };
            w_terms.push(weight);
            wx_terms.push(weight * (pos[0] - f_pos[0]));
            wy_terms.push(weight * (pos[1] - f_pos[1]));
            wz_terms.push(weight * (pos[2] - f_pos[2]));

            // Count exposed 6-neighbour faces touching non-void (solid) voxels using exact
            // integer counters to eliminate floating-point accumulation drift.
            for [ox, oy, oz] in OFFSETS_6 {
                let nx_i = (cx as isize) + ox;
                let ny_i = (cy as isize) + oy;
                let nz_i = (cz as isize) + oz;
                let exposed = if nx_i < 0
                    || nx_i >= (nx as isize)
                    || ny_i < 0
                    || ny_i >= (ny as isize)
                    || nz_i < 0
                    || nz_i >= (nz as isize)
                {
                    true
                } else {
                    let nb = (nx_i as usize) + nx * ((ny_i as usize) + ny * (nz_i as usize));
                    state[nb] == 1
                };
                if exposed {
                    if ox != 0 {
                        faces_x += 1;
                    } else if oy != 0 {
                        faces_y += 1;
                    } else {
                        faces_z += 1;
                    }
                }
            }
        }

        let surface_area = ((faces_x as f64) * area_x + (faces_y as f64) * area_y) + (faces_z as f64) * area_z;
        if !surface_area.is_finite() {
            return Err(CtVoxelError::NonFiniteInput { field: "surface_area_est_m2", index: None });
        }

        let w_sum = red::sum(&w_terms)?;
        let centroid_m = if w_sum > 0.0 && w_sum.is_finite() {
            [
                f_pos[0] + red::sum(&wx_terms)? / w_sum,
                f_pos[1] + red::sum(&wy_terms)? / w_sum,
                f_pos[2] + red::sum(&wz_terms)? / w_sum,
            ]
        } else {
            [0.5 * min_p[0] + 0.5 * max_p[0], 0.5 * min_p[1] + 0.5 * max_p[1], 0.5 * min_p[2] + 0.5 * max_p[2]]
        };
        if !(centroid_m[0].is_finite() && centroid_m[1].is_finite() && centroid_m[2].is_finite()) {
            return Err(CtVoxelError::NonFiniteInput { field: "pore_centroid_m", index: None });
        }

        let volume_m3 = (count as f64) * vox_vol;
        if !volume_m3.is_finite() {
            return Err(CtVoxelError::NonFiniteInput { field: "pore_volume_m3", index: None });
        }
        let eq_diam = numf::cbrt((6.0 * volume_m3) / core::f64::consts::PI)?;
        let sphericity = if surface_area > 0.0 {
            let sphere_area = (core::f64::consts::PI * eq_diam) * eq_diam;
            numf::total_clamp(sphere_area / surface_area, 0.0, 1.0)?
        } else {
            0.0
        };
        let aabb = Aabb::new(min_p, max_p)?;

        raw_pores.push(PoreSpec {
            id: 0,
            voxel_count: count,
            volume_m3,
            equivalent_diameter_m: eq_diam,
            centroid_m,
            aabb,
            surface_area_est_m2: surface_area,
            sphericity,
        });
    }

    // Canonical D0 sort: largest voxel count first, ties broken by totalOrder centroid (x, y, z).
    raw_pores
        .sort_by(|a, b| b.voxel_count.cmp(&a.voxel_count).then_with(|| cmp_f64_triple(a.centroid_m, b.centroid_m)));
    for (idx, pore) in raw_pores.iter_mut().enumerate() {
        pore.id = u32::try_from(idx + 1)
            .map_err(|_| CtVoxelError::BudgetExceeded { needed: (idx as u64) + 1, limit: u64::from(u32::MAX) })?;
    }

    let material_volume_m3 = (material_voxels as f64) * vox_vol;
    if !material_volume_m3.is_finite() {
        return Err(CtVoxelError::NonFiniteInput { field: "material_volume_m3", index: None });
    }
    let void_volume_m3 = (void_voxels as f64) * vox_vol;
    if !void_volume_m3.is_finite() {
        return Err(CtVoxelError::NonFiniteInput { field: "void_volume_m3", index: None });
    }
    let part_voxels = material_voxels.saturating_add(void_voxels);
    let porosity_fraction = if part_voxels > 0 { (void_voxels as f64) / (part_voxels as f64) } else { 0.0 };

    let digest = digest_porosity_report(
        threshold,
        material_voxels,
        exterior_air_voxels,
        void_voxels,
        material_volume_m3,
        void_volume_m3,
        porosity_fraction,
        &raw_pores,
    );

    Ok(PorosityReport {
        threshold,
        material_voxels,
        exterior_air_voxels,
        void_voxels,
        material_volume_m3,
        void_volume_m3,
        porosity_fraction,
        pores: raw_pores,
        digest,
    })
}

fn index_to_world(grid: &VoxelGrid, idx: usize, nx: usize, ny: usize) -> [f64; 3] {
    let cx = idx % nx;
    let rem = idx / nx;
    let cy = rem % ny;
    let cz = rem / ny;
    grid.voxel_center_m(cx, cy, cz)
}

fn cmp_f64_triple(a: [f64; 3], b: [f64; 3]) -> Ordering {
    a[0].total_cmp(&b[0]).then_with(|| a[1].total_cmp(&b[1])).then_with(|| a[2].total_cmp(&b[2]))
}

fn visit_neighbours<F: FnMut(usize)>(pos: [usize; 3], dims: [usize; 3], conn: Connectivity, mut f: F) {
    let [cx, cy, cz] = pos;
    let [nx, ny, nz] = dims;
    match conn {
        Connectivity::Face6 => {
            if cx > 0 {
                f((cx - 1) + nx * (cy + ny * cz));
            }
            if cx + 1 < nx {
                f((cx + 1) + nx * (cy + ny * cz));
            }
            if cy > 0 {
                f(cx + nx * ((cy - 1) + ny * cz));
            }
            if cy + 1 < ny {
                f(cx + nx * ((cy + 1) + ny * cz));
            }
            if cz > 0 {
                f(cx + nx * (cy + ny * (cz - 1)));
            }
            if cz + 1 < nz {
                f(cx + nx * (cy + ny * (cz + 1)));
            }
        }
        Connectivity::Full26 => {
            let x_lo = cx.saturating_sub(1);
            let x_hi = if cx + 1 < nx { cx + 1 } else { cx };
            let y_lo = cy.saturating_sub(1);
            let y_hi = if cy + 1 < ny { cy + 1 } else { cy };
            let z_lo = cz.saturating_sub(1);
            let z_hi = if cz + 1 < nz { cz + 1 } else { cz };
            for z in z_lo..=z_hi {
                for y in y_lo..=y_hi {
                    for x in x_lo..=x_hi {
                        if x == cx && y == cy && z == cz {
                            continue;
                        }
                        f(x + nx * (y + ny * z));
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn digest_porosity_report(
    threshold: f64,
    material_voxels: u64,
    exterior_air_voxels: u64,
    void_voxels: u64,
    material_volume_m3: f64,
    void_volume_m3: f64,
    porosity_fraction: f64,
    pores: &[PoreSpec],
) -> Digest {
    let mut h = Sha256::new();
    h.update(b"FIDCTP\x01");
    h.update(&canonical_f64_bits(threshold));
    h.update(&material_voxels.to_le_bytes());
    h.update(&exterior_air_voxels.to_le_bytes());
    h.update(&void_voxels.to_le_bytes());
    h.update(&canonical_f64_bits(material_volume_m3));
    h.update(&canonical_f64_bits(void_volume_m3));
    h.update(&canonical_f64_bits(porosity_fraction));
    h.update(&(pores.len() as u64).to_le_bytes());
    for p in pores {
        h.update(&p.id.to_le_bytes());
        h.update(&p.voxel_count.to_le_bytes());
        h.update(&canonical_f64_bits(p.volume_m3));
        h.update(&canonical_f64_bits(p.equivalent_diameter_m));
        for &c in &p.centroid_m {
            h.update(&canonical_f64_bits(c));
        }
        for &c in &p.aabb.min() {
            h.update(&canonical_f64_bits(c));
        }
        for &c in &p.aabb.max() {
            h.update(&canonical_f64_bits(c));
        }
        h.update(&canonical_f64_bits(p.surface_area_est_m2));
        h.update(&canonical_f64_bits(p.sphericity));
    }
    Digest::from_bytes(h.finish())
}
