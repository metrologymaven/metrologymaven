#![forbid(unsafe_code)]

//! Volumetric ray-cast wall thickness metrology with safeguarded Newton-Raphson / bisection
//! opposite-wall root finding (`D0`, KNP-1).

use crate::error::CtVoxelError;
use crate::grid::{canonical_f64_bits, usize_min, InterpolationMode, VoxelGrid};
use crate::threshold::{vec3_dot, vec3_norm};
use fid_geo_types::Mesh;
use fid_kci::kci::Sha256;
use fid_num::{f as numf, red};
use fid_types::Digest;

/// Options for inward ray-cast wall thickness measurement.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WallThicknessOptions {
    /// Interpolation kernel used for surface gradient normals and opposite-wall root finding.
    pub interpolation: InterpolationMode,
    /// Initial inward offset in multiples of `grid.min_spacing_m()` to step cleanly inside the
    /// material before marching (default `0.25`).
    pub start_offset_voxels: f64,
    /// Ray-marching bracket step in multiples of `grid.min_spacing_m()` (default `0.25`).
    pub step_voxels: f64,
    /// Maximum ray search distance in metres (if `None`, defaults to the volume diagonal).
    pub max_distance_m: Option<f64>,
    /// Maximum safeguarded Newton-Raphson + bisection iterations per opposite-wall root (default `40`).
    pub max_refine_iters: usize,
    /// Opposite-wall root tolerance in multiples of `grid.min_spacing_m()` (default `1e-13`).
    pub pos_tol_voxels: f64,
}

impl Default for WallThicknessOptions {
    fn default() -> Self {
        Self {
            interpolation: InterpolationMode::TricubicCatmullRom,
            start_offset_voxels: 0.25,
            step_voxels: 0.25,
            max_distance_m: None,
            max_refine_iters: 40,
            pos_tol_voxels: 1e-13,
        }
    }
}

impl WallThicknessOptions {
    /// Validates all parameters fail-closed.
    pub fn validate(&self) -> Result<(), CtVoxelError> {
        if !self.start_offset_voxels.is_finite() || self.start_offset_voxels <= 0.0 || self.start_offset_voxels > 4.0 {
            return Err(CtVoxelError::InvalidParameter {
                field: "start_offset_voxels",
                detail: "must be finite and in (0, 4]",
            });
        }
        if !self.step_voxels.is_finite() || self.step_voxels <= 0.0 || self.step_voxels > 4.0 {
            return Err(CtVoxelError::InvalidParameter {
                field: "step_voxels",
                detail: "must be finite and in (0, 4]",
            });
        }
        if let Some(d) = self.max_distance_m {
            if !d.is_finite() || d <= 0.0 {
                return Err(CtVoxelError::InvalidParameter {
                    field: "max_distance_m",
                    detail: "must be finite and > 0",
                });
            }
        }
        if self.max_refine_iters == 0 || self.max_refine_iters > 256 {
            return Err(CtVoxelError::InvalidParameter { field: "max_refine_iters", detail: "must be in 1..=256" });
        }
        if !self.pos_tol_voxels.is_finite() || self.pos_tol_voxels <= 0.0 || self.pos_tol_voxels >= 0.5 {
            return Err(CtVoxelError::InvalidParameter {
                field: "pos_tol_voxels",
                detail: "must be finite and in (0, 0.5)",
            });
        }
        Ok(())
    }
}

/// Deterministic `D0` summary of ray-cast wall thickness over a surface point set or mesh.
#[derive(Debug, Clone, PartialEq)]
pub struct WallThicknessReport {
    /// Total surface vertices queried.
    pub sample_count: u64,
    /// Vertices whose inward ray exited through a finite opposite wall inside the volume.
    pub valid_count: u64,
    /// Vertices whose inward ray did not hit an opposite wall (e.g. open boundary or > max_distance).
    pub unbounded_count: u64,
    /// Minimum measured wall thickness in metres (None if `valid_count == 0`).
    pub min_m: Option<f64>,
    /// Maximum measured wall thickness in metres.
    pub max_m: Option<f64>,
    /// Fixed-order mean wall thickness in metres (`fid_num::red::mean`).
    pub mean_m: Option<f64>,
    /// 5th percentile wall thickness in metres.
    pub p05_m: Option<f64>,
    /// 50th percentile (median) wall thickness in metres.
    pub p50_m: Option<f64>,
    /// 95th percentile wall thickness in metres.
    pub p95_m: Option<f64>,
    /// Per-vertex measured thickness in metres (`None` when unbounded or zero gradient).
    pub per_vertex_thickness_m: Vec<Option<f64>>,
    /// Deterministic `D0` SHA-256 digest of the report.
    pub digest: Digest,
}

/// Measures volumetric wall thickness at every vertex of an extracted surface `Mesh` by casting
/// an inward ray along `-n_out` (derived from the continuous field gradient `nabla I`) and
/// solving for the exact opposite-wall isosurface crossing (`D0`, KNP-1).
pub fn measure_mesh_wall_thickness(
    grid: &VoxelGrid,
    mesh: &Mesh,
    threshold: f64,
    opts: &WallThicknessOptions,
) -> Result<WallThicknessReport, CtVoxelError> {
    let n = mesh.vertices().len() as usize;
    let mut pts = Vec::new();
    pts.try_reserve_exact(n).map_err(|_| CtVoxelError::AllocationFailed)?;
    for i in 0..n {
        if let Some(p) = mesh.vertices().point(i as u64) {
            pts.push(p);
        }
    }
    measure_points_wall_thickness(grid, &pts, threshold, opts)
}

/// Measures volumetric wall thickness at each surface point in `surface_points_m` (metres)
/// along the local inward normal `nabla I / ||nabla I||` (`D0`, KNP-1).
pub fn measure_points_wall_thickness(
    grid: &VoxelGrid,
    surface_points_m: &[[f64; 3]],
    threshold: f64,
    opts: &WallThicknessOptions,
) -> Result<WallThicknessReport, CtVoxelError> {
    if !threshold.is_finite() {
        return Err(CtVoxelError::InvalidThreshold { detail: "threshold must be finite" });
    }
    opts.validate()?;

    let max_dist = match opts.max_distance_m {
        Some(d) => d,
        None => {
            let aabb = grid.aabb()?;
            let diag_vec =
                [aabb.max()[0] - aabb.min()[0], aabb.max()[1] - aabb.min()[1], aabb.max()[2] - aabb.min()[2]];
            vec3_norm(diag_vec)?
        }
    };
    let h_min = grid.min_spacing_m();
    let s_start = opts.start_offset_voxels * h_min;
    let ds = opts.step_voxels * h_min;
    let pos_tol = opts.pos_tol_voxels * h_min;
    if !(s_start.is_finite() && s_start > 0.0) {
        return Err(CtVoxelError::InvalidParameter {
            field: "start_offset_voxels",
            detail: "start offset underflowed to zero for grid spacing",
        });
    }
    if !(ds.is_finite() && ds > 0.0) {
        return Err(CtVoxelError::InvalidParameter {
            field: "step_voxels",
            detail: "ray step underflowed to zero for grid spacing",
        });
    }

    let mut per_vertex = Vec::new();
    per_vertex.try_reserve_exact(surface_points_m.len()).map_err(|_| CtVoxelError::AllocationFailed)?;
    let mut valid_vals: Vec<f64> = Vec::new();

    for (idx, &p) in surface_points_m.iter().enumerate() {
        if !(p[0].is_finite() && p[1].is_finite() && p[2].is_finite()) {
            return Err(CtVoxelError::NonFiniteInput { field: "surface_points_m", index: Some(idx) });
        }
        let thick = cast_inward_wall_ray(
            grid,
            p,
            threshold,
            opts.interpolation,
            s_start,
            ds,
            max_dist,
            pos_tol,
            opts.max_refine_iters,
        )?;
        if let Some(t) = thick {
            valid_vals.push(t);
        }
        per_vertex.push(thick);
    }

    let sample_count = surface_points_m.len() as u64;
    let valid_count = valid_vals.len() as u64;
    let unbounded_count = sample_count - valid_count;

    let (min_m, max_m, mean_m, p05_m, p50_m, p95_m) = if valid_vals.is_empty() {
        (None, None, None, None, None, None)
    } else {
        let mean = red::mean(&valid_vals)?;
        let mut sorted = valid_vals;
        sorted.sort_by(|a, b| a.total_cmp(b));
        let lo = sorted[0];
        let hi = sorted[sorted.len() - 1];
        let p05 = percentile_sorted(&sorted, 0.05);
        let p50 = percentile_sorted(&sorted, 0.50);
        let p95 = percentile_sorted(&sorted, 0.95);
        (Some(lo), Some(hi), Some(mean), Some(p05), Some(p50), Some(p95))
    };

    let digest = digest_wall_report(sample_count, valid_count, &per_vertex);

    Ok(WallThicknessReport {
        sample_count,
        valid_count,
        unbounded_count,
        min_m,
        max_m,
        mean_m,
        p05_m,
        p50_m,
        p95_m,
        per_vertex_thickness_m: per_vertex,
        digest,
    })
}

/// Maximum ray-marching bracket steps per surface query before failing closed with `BudgetExceeded`.
const MAX_RAY_STEPS: usize = 1_000_000;

/// Casts one ray from surface point `p` inward along `+nabla I / ||nabla I||` (into material)
/// and finds the exact opposite-wall exit crossing `I(p + s * n_in) = threshold` within `max_dist`.
#[allow(clippy::too_many_arguments)]
fn cast_inward_wall_ray(
    grid: &VoxelGrid,
    p: [f64; 3],
    threshold: f64,
    mode: InterpolationMode,
    s_start: f64,
    ds: f64,
    max_dist: f64,
    pos_tol: f64,
    max_iters: usize,
) -> Result<Option<f64>, CtVoxelError> {
    if !(max_dist.is_finite() && max_dist > 0.0) {
        return Ok(None);
    }
    let Some((_, grad0)) = grid.sample_with_gradient(p, mode) else {
        return Ok(None);
    };
    let g_norm = vec3_norm(grad0)?;
    if g_norm <= 1e-30 {
        return Ok(None);
    }
    // Inward unit normal points toward higher attenuation (into solid material).
    let n_in = [grad0[0] / g_norm, grad0[1] / g_norm, grad0[2] / g_norm];

    let eval = |s: f64| -> Option<(f64, f64)> {
        let q = [p[0] + s * n_in[0], p[1] + s * n_in[1], p[2] + s * n_in[2]];
        let (v, g) = grid.sample_with_gradient(q, mode)?;
        let res = v - threshold;
        let df_ds = vec3_dot(g, n_in);
        if res.is_finite() && df_ds.is_finite() {
            Some((res, df_ds))
        } else {
            None
        }
    };

    // Cap initial probe at `max_dist` so we never overshoot the caller's search bound.
    let probe = numf::total_min(s_start, max_dist)?;
    let Some((mut fa, _)) = eval(probe) else {
        return Ok(None);
    };
    if fa == 0.0 {
        return Ok(Some(probe));
    }
    if fa < 0.0 {
        // Wall thinner than `probe`: check half-step bracket `[0.5 * probe, probe]` (strictly <= max_dist).
        let half = 0.5 * probe;
        let Some((f_mid, _)) = eval(half) else {
            return Ok(None);
        };
        if f_mid == 0.0 {
            return Ok(Some(half));
        }
        if f_mid > 0.0 {
            return Ok(Some(refine_bracket(&eval, half, f_mid, probe, fa, pos_tol, max_iters)));
        }
        return Ok(None);
    }
    if probe >= max_dist {
        return Ok(None);
    }

    let remaining = max_dist - probe;
    let steps_f = (remaining / ds).ceil();
    if !steps_f.is_finite() || steps_f > (MAX_RAY_STEPS as f64) {
        let needed = if steps_f.is_finite() && steps_f >= 0.0 { steps_f as u64 } else { u64::MAX };
        return Err(CtVoxelError::BudgetExceeded { needed, limit: MAX_RAY_STEPS as u64 });
    }
    let max_steps = if steps_f < 1.0 { 1usize } else { steps_f as usize };

    let mut a = probe;
    let mut hit: Option<(f64, f64, f64, f64)> = None;

    for step_idx in 1..=max_steps {
        let s_clamped =
            if step_idx == max_steps { max_dist } else { numf::total_min(probe + (step_idx as f64) * ds, max_dist)? };
        if s_clamped <= a {
            continue;
        }
        let Some((fb, _)) = eval(s_clamped) else {
            return Ok(None);
        };
        if fb == 0.0 {
            return Ok(Some(s_clamped));
        }
        if fb < 0.0 {
            hit = Some((a, fa, s_clamped, fb));
            break;
        }
        a = s_clamped;
        fa = fb;
        if s_clamped >= max_dist {
            break;
        }
    }

    let Some((lo, f_lo, hi, f_hi)) = hit else {
        return Ok(None);
    };
    Ok(Some(refine_bracket(&eval, lo, f_lo, hi, f_hi, pos_tol, max_iters)))
}

/// Refines a strictly ordered crossing bracket `a < b` with `fa > 0.0` (inside material) and
/// `fb < 0.0` (outside material) via safeguarded Newton-Raphson + bisection.
fn refine_bracket<F>(eval: &F, mut a: f64, fa: f64, mut b: f64, fb: f64, pos_tol: f64, max_iters: usize) -> f64
where
    F: Fn(f64) -> Option<(f64, f64)>,
{
    if fa == 0.0 {
        return a;
    }
    if fb == 0.0 {
        return b;
    }
    let mut s = if fa != fb {
        let sec = a - fa * ((b - a) / (fb - fa));
        if sec > a && sec < b {
            sec
        } else {
            0.5 * (a + b)
        }
    } else {
        0.5 * (a + b)
    };

    for _ in 0..max_iters {
        let Some((fs, dfs)) = eval(s) else {
            s = 0.5 * (a + b);
            continue;
        };
        if fs == 0.0 || (b - a) <= pos_tol {
            return s;
        }
        if fs > 0.0 {
            a = s;
        } else {
            b = s;
        }
        let mut next_s = 0.5 * (a + b);
        if dfs.abs() > 1e-30 {
            let cand = s - fs / dfs;
            if cand.is_finite() && cand > a && cand < b {
                next_s = cand;
            }
        }
        let delta = (next_s - s).abs();
        s = next_s;
        if delta <= pos_tol && (b - a) <= 4.0 * pos_tol {
            return s;
        }
    }
    0.5 * (a + b)
}

/// Deterministic linear-interpolated percentile over a non-empty totalOrder-sorted slice.
fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    let n = sorted.len();
    if n == 1 {
        return sorted[0];
    }
    let pos = p * ((n - 1) as f64);
    let lo = usize_min(pos.floor() as usize, n - 1);
    let hi = usize_min(lo + 1, n - 1);
    let frac = pos - (lo as f64);
    sorted[lo] + frac * (sorted[hi] - sorted[lo])
}

fn digest_wall_report(sample_count: u64, valid_count: u64, per_vertex: &[Option<f64>]) -> Digest {
    let mut h = Sha256::new();
    h.update(b"FIDCTW\x01");
    h.update(&sample_count.to_le_bytes());
    h.update(&valid_count.to_le_bytes());
    for entry in per_vertex {
        match entry {
            Some(v) => {
                h.update(&[1u8]);
                h.update(&canonical_f64_bits(*v));
            }
            None => h.update(&[0u8]),
        }
    }
    Digest::from_bytes(h.finish())
}
