#![forbid(unsafe_code)]

//! Deterministic bimodal thresholding (Otsu and VDI/VDE 2630 ISO-50) and local-gradient
//! safeguarded Newton-Raphson / bisection sub-voxel surface refinement (`D0`, KNP-1).

use crate::error::CtVoxelError;
use crate::grid::{usize_max, usize_min, InterpolationMode, VoxelGrid};
use fid_num::f as numf;

/// Default histogram bin count for Otsu and ISO-50 estimation.
pub const DEFAULT_HISTOGRAM_BINS: usize = 256;
/// Maximum permitted histogram bin count.
pub const MAX_HISTOGRAM_BINS: usize = 65_536;

/// Output of deterministic Otsu + VDI/VDE 2630 ISO-50 thresholding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Iso50Result {
    /// Global ISO-50 threshold `0.5 * (air_mode + material_mode)` (VDI/VDE 2630).
    pub threshold: f64,
    /// Estimated lower (air/background) modal intensity.
    pub air_mode: f64,
    /// Estimated upper (material) modal intensity.
    pub material_mode: f64,
    /// Otsu maximum between-class variance threshold used to partition air vs material peaks.
    pub otsu_threshold: f64,
    /// Minimum voxel intensity in the volume.
    pub min_value: f64,
    /// Maximum voxel intensity in the volume.
    pub max_value: f64,
    /// Histogram bin count used.
    pub bins: usize,
}

/// Configuration for local-gradient sub-voxel surface determination along `nabla I`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubvoxelConfig {
    /// Field interpolation kernel (defaults to `TricubicCatmullRom`).
    pub interpolation: InterpolationMode,
    /// Half search bracket along the local gradient normal, expressed in multiples of
    /// `grid.min_spacing_m()` (default `1.25`).
    pub search_half_voxels: f64,
    /// Number of uniform bracket sub-steps on each side of the initial point (default `8`).
    pub bracket_steps: usize,
    /// Maximum safeguarded Newton-Raphson + bisection iterations (default `32`).
    pub max_iters: usize,
    /// Convergence tolerance on step length as a fraction of `grid.min_spacing_m()` (default `1e-13`).
    pub pos_tol_voxels: f64,
}

impl Default for SubvoxelConfig {
    fn default() -> Self {
        Self {
            interpolation: InterpolationMode::TricubicCatmullRom,
            search_half_voxels: 1.25,
            bracket_steps: 8,
            max_iters: 32,
            pos_tol_voxels: 1e-13,
        }
    }
}

impl SubvoxelConfig {
    /// Validates all parameters fail-closed.
    pub fn validate(&self) -> Result<(), CtVoxelError> {
        if !self.search_half_voxels.is_finite() || self.search_half_voxels <= 0.0 || self.search_half_voxels > 16.0 {
            return Err(CtVoxelError::InvalidParameter {
                field: "search_half_voxels",
                detail: "must be finite and in (0, 16]",
            });
        }
        if self.bracket_steps == 0 || self.bracket_steps > 256 {
            return Err(CtVoxelError::InvalidParameter { field: "bracket_steps", detail: "must be in 1..=256" });
        }
        if self.max_iters == 0 || self.max_iters > 256 {
            return Err(CtVoxelError::InvalidParameter { field: "max_iters", detail: "must be in 1..=256" });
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

/// Refined sub-voxel surface point and its outward unit normal (pointing from high-attenuation
/// material into low-attenuation air, i.e. along `-nabla I / ||nabla I||`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RefinedSurfacePoint {
    pub position_m: [f64; 3],
    pub outward_normal: [f64; 3],
    pub residual: f64,
    pub iterations: usize,
}

/// Computes the deterministic Otsu threshold maximizing between-class variance across `bins`
/// histogram bins (lowest bin wins ties).
pub fn otsu_threshold(grid: &VoxelGrid, bins: usize) -> Result<f64, CtVoxelError> {
    Ok(iso50_threshold_with_bins(grid, bins)?.otsu_threshold)
}

/// Computes the VDI/VDE 2630 global ISO-50 threshold using `DEFAULT_HISTOGRAM_BINS` (256) bins.
pub fn iso50_threshold(grid: &VoxelGrid) -> Result<Iso50Result, CtVoxelError> {
    iso50_threshold_with_bins(grid, DEFAULT_HISTOGRAM_BINS)
}

/// Computes deterministic Otsu separation and VDI/VDE 2630 ISO-50 peak-mode threshold over
/// `bins` histogram bins (`2..=MAX_HISTOGRAM_BINS`).
pub fn iso50_threshold_with_bins(grid: &VoxelGrid, bins: usize) -> Result<Iso50Result, CtVoxelError> {
    if !(2..=MAX_HISTOGRAM_BINS).contains(&bins) {
        return Err(CtVoxelError::InvalidParameter {
            field: "bins",
            detail: "histogram bin count must be in 2..=65536",
        });
    }
    let vals = grid.values();
    let Some(&first) = vals.first() else {
        return Err(CtVoxelError::DegenerateHistogram { min: 0.0, max: 0.0 });
    };
    let mut lo = first;
    let mut hi = first;
    for &v in &vals[1..] {
        lo = numf::total_min(lo, v)?;
        hi = numf::total_max(hi, v)?;
    }
    let span = hi - lo;
    if !(span.is_finite() && span > 0.0) {
        return Err(CtVoxelError::DegenerateHistogram { min: lo, max: hi });
    }

    let mut counts = Vec::new();
    counts.try_reserve_exact(bins).map_err(|_| CtVoxelError::AllocationFailed)?;
    counts.resize(bins, 0u64);

    let bins_f = bins as f64;
    let max_bin = bins - 1;
    for &v in vals {
        let scaled = ((v - lo) / span) * bins_f;
        let idx = if scaled <= 0.0 {
            0usize
        } else {
            let f = scaled.floor() as usize;
            usize_min(f, max_bin)
        };
        counts[idx] += 1;
    }

    // Compute Otsu between-class variance strictly in normalized bin-index space `0..bins`
    // using class probabilities in `(0, 1)`. This yields the exact same argmax as raw world
    // intensities while eliminating overflow on huge spans and cancellation on huge offsets.
    let total_n = vals.len() as f64;
    let mut sum_all = 0.0;
    for (b, &c) in counts.iter().enumerate() {
        sum_all += (c as f64) * (b as f64);
    }

    let mut w_bg = 0.0;
    let mut sum_bg = 0.0;
    let mut best_var = -1.0;
    let mut best_split = 0usize; // classes are [0..=best_split] and [best_split+1..bins]

    for (b, &c) in counts.iter().enumerate().take(bins - 1) {
        let cf = c as f64;
        w_bg += cf;
        sum_bg += cf * (b as f64);
        let w_fg = total_n - w_bg;
        if w_bg <= 0.0 || w_fg <= 0.0 {
            continue;
        }
        let m_bg = sum_bg / w_bg;
        let m_fg = (sum_all - sum_bg) / w_fg;
        let diff = m_bg - m_fg;
        let p_bg = w_bg / total_n;
        let p_fg = w_fg / total_n;
        let between_var = (p_bg * p_fg) * (diff * diff);
        if between_var > best_var {
            best_var = between_var;
            best_split = b;
        }
    }

    let otsu = lo + (((best_split + 1) as f64) / bins_f) * span;

    // Locate modal peak in air class [0..=best_split] and material class [best_split+1..bins],
    // then compute local 3-bin centroid in bin-index space to suppress partial-volume valley bias
    // without world-coordinate offset cancellation or bin-width underflow on subnormal spans.
    let air_bin = peak_centroid_bin(&counts, 0, best_split + 1);
    let material_bin = peak_centroid_bin(&counts, best_split + 1, bins);
    let air_mode = lo + (air_bin / bins_f) * span;
    let material_mode = lo + (material_bin / bins_f) * span;
    let threshold = lo + ((0.5 * (air_bin + material_bin)) / bins_f) * span;

    Ok(Iso50Result { threshold, air_mode, material_mode, otsu_threshold: otsu, min_value: lo, max_value: hi, bins })
}

fn peak_centroid_bin(counts: &[u64], start: usize, end: usize) -> f64 {
    let mut best_bin = start;
    let mut best_count = 0u64;
    for (b, &c) in counts.iter().enumerate().take(end).skip(start) {
        if c > best_count {
            best_count = c;
            best_bin = b;
        }
    }
    let w_lo = usize_max(start, best_bin.saturating_sub(1));
    let w_hi = usize_min(end, best_bin + 2);
    let mut w_sum = 0.0;
    let mut rel_sum = 0.0;
    for (b, &c) in counts.iter().enumerate().take(w_hi).skip(w_lo) {
        let cf = c as f64;
        let rel = (b as f64) - (best_bin as f64);
        w_sum += cf;
        rel_sum += cf * rel;
    }
    if w_sum > 0.0 {
        (best_bin as f64) + 0.5 + (rel_sum / w_sum)
    } else {
        (best_bin as f64) + 0.5
    }
}

/// Computes overflow-safe Euclidean norm of a 3-vector via KNP-1 `fid_num::red::norm2`.
#[inline]
pub(crate) fn vec3_norm(v: [f64; 3]) -> Result<f64, CtVoxelError> {
    if !(v[0].is_finite() && v[1].is_finite() && v[2].is_finite()) {
        return Err(CtVoxelError::NonFiniteInput { field: "vector", index: None });
    }
    let n = fid_num::red::norm2(&v)?;
    if !n.is_finite() {
        return Err(CtVoxelError::NonFiniteInput { field: "vector_norm", index: None });
    }
    Ok(n)
}

#[inline]
pub(crate) fn vec3_dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] * b[0] + a[1] * b[1]) + a[2] * b[2]
}

/// Refines an initial surface crossing `p0_m` onto the exact continuous isosurface
/// `I(p) = threshold` along the local outward gradient normal `-nabla I / ||nabla I||`
/// using safeguarded Newton-Raphson + bisection (`D0`, KNP-1).
///
/// Returns `Ok(None)` when the local gradient vanishes or no sign change is bracketed inside
/// `[-search_half_voxels, +search_half_voxels]` within the volume bounds.
pub fn refine_surface_point(
    grid: &VoxelGrid,
    p0_m: [f64; 3],
    threshold: f64,
    cfg: &SubvoxelConfig,
) -> Result<Option<RefinedSurfacePoint>, CtVoxelError> {
    if !threshold.is_finite() {
        return Err(CtVoxelError::InvalidThreshold { detail: "threshold must be finite" });
    }
    cfg.validate()?;
    if !(p0_m[0].is_finite() && p0_m[1].is_finite() && p0_m[2].is_finite()) {
        return Err(CtVoxelError::NonFiniteInput { field: "p0_m", index: None });
    }

    let Some((val0, grad0)) = grid.sample_with_gradient(p0_m, cfg.interpolation) else {
        return Ok(None);
    };
    let g_norm = vec3_norm(grad0)?;
    if g_norm <= 1e-30 {
        return Ok(None);
    }
    // Outward unit normal points from higher attenuation (material) to lower attenuation (air).
    let n_out = [-grad0[0] / g_norm, -grad0[1] / g_norm, -grad0[2] / g_norm];
    let h_min = grid.min_spacing_m();
    let pos_tol = cfg.pos_tol_voxels * h_min;

    let eval_along = |s: f64| -> Option<(f64, f64, [f64; 3])> {
        let p = [p0_m[0] + s * n_out[0], p0_m[1] + s * n_out[1], p0_m[2] + s * n_out[2]];
        let (v, g) = grid.sample_with_gradient(p, cfg.interpolation)?;
        let res = v - threshold;
        let df_ds = vec3_dot(g, n_out);
        if res.is_finite() && df_ds.is_finite() {
            Some((res, df_ds, g))
        } else {
            None
        }
    };

    let f0 = val0 - threshold;
    if !f0.is_finite() {
        return Err(CtVoxelError::NonFiniteInput { field: "residual", index: None });
    }
    if f0 == 0.0 {
        return Ok(Some(RefinedSurfacePoint { position_m: p0_m, outward_normal: n_out, residual: 0.0, iterations: 0 }));
    }

    // Search outward (if f0 > 0, inside material) or inward (if f0 < 0, outside in air)
    // to find the closest crossing bracket `[s_a, s_b]` with opposite signs.
    let step = (cfg.search_half_voxels * h_min) / (cfg.bracket_steps as f64);
    if !(step.is_finite() && step > 0.0) {
        return Err(CtVoxelError::InvalidParameter {
            field: "search_half_voxels",
            detail: "search step underflowed to zero for grid spacing",
        });
    }
    let sign_dir = if f0 > 0.0 { 1.0 } else { -1.0 };

    let mut bracket: Option<(f64, f64, f64, f64)> = None;
    let mut prev_s = 0.0;
    let mut prev_f = f0;
    for k in 1..=cfg.bracket_steps {
        let s = sign_dir * ((k as f64) * step);
        let Some((f, _, _)) = eval_along(s) else {
            break;
        };
        if f == 0.0 || (prev_f > 0.0 && f < 0.0) || (prev_f < 0.0 && f > 0.0) {
            bracket = Some((prev_s, prev_f, s, f));
            break;
        }
        prev_s = s;
        prev_f = f;
    }
    // If primary direction did not cross (e.g. non-monotone noise), check opposite direction once.
    if bracket.is_none() {
        let mut prev_s2 = 0.0;
        let mut prev_f2 = f0;
        for k in 1..=cfg.bracket_steps {
            let s = -sign_dir * ((k as f64) * step);
            let Some((f, _, _)) = eval_along(s) else {
                break;
            };
            if f == 0.0 || (prev_f2 > 0.0 && f < 0.0) || (prev_f2 < 0.0 && f > 0.0) {
                bracket = Some((prev_s2, prev_f2, s, f));
                break;
            }
            prev_s2 = s;
            prev_f2 = f;
        }
    }

    let Some((mut a, mut fa, mut b, mut fb)) = bracket else {
        return Ok(None);
    };
    if a > b {
        core::mem::swap(&mut a, &mut b);
        core::mem::swap(&mut fa, &mut fb);
    }

    if fa == 0.0 || fb == 0.0 {
        let s_exact = if fa == 0.0 { a } else { b };
        let final_p = [p0_m[0] + s_exact * n_out[0], p0_m[1] + s_exact * n_out[1], p0_m[2] + s_exact * n_out[2]];
        if !(final_p[0].is_finite() && final_p[1].is_finite() && final_p[2].is_finite()) {
            return Err(CtVoxelError::NonFiniteInput { field: "position_m", index: None });
        }
        let final_grad = eval_along(s_exact).map_or(grad0, |(_, _, g)| g);
        let gn = vec3_norm(final_grad)?;
        let out_n = if gn > 1e-30 { [-final_grad[0] / gn, -final_grad[1] / gn, -final_grad[2] / gn] } else { n_out };
        return Ok(Some(RefinedSurfacePoint {
            position_m: final_p,
            outward_normal: out_n,
            residual: 0.0,
            iterations: 0,
        }));
    }

    let mut s = if fa.abs() < fb.abs() { a } else { b };
    if fa != fb {
        let secant = a - fa * ((b - a) / (fb - fa));
        if secant > a && secant < b {
            s = secant;
        } else {
            s = 0.5 * (a + b);
        }
    }

    let mut iters = 0usize;
    let mut final_res = f0;
    let mut final_grad = grad0;
    let mut synced_at_s = false;

    for iter in 1..=cfg.max_iters {
        iters = iter;
        let Some((fs, dfs, grad)) = eval_along(s) else {
            s = 0.5 * (a + b);
            synced_at_s = false;
            continue;
        };
        final_res = fs;
        final_grad = grad;
        synced_at_s = true;

        if fs == 0.0 || (b - a) <= pos_tol {
            break;
        }

        if (fa > 0.0 && fs > 0.0) || (fa < 0.0 && fs < 0.0) {
            a = s;
            fa = fs;
        } else {
            b = s;
        }

        // Safeguarded Newton step: accept only if strictly inside `(a, b)`, else bisect.
        let mut next_s = 0.5 * (a + b);
        if dfs.abs() > 1e-30 {
            let cand = s - fs / dfs;
            if cand.is_finite() && cand > a && cand < b {
                next_s = cand;
            }
        }
        let delta = (next_s - s).abs();
        s = next_s;
        synced_at_s = false;
        if delta <= pos_tol && (b - a) <= 4.0 * pos_tol {
            break;
        }
    }

    if !synced_at_s {
        let Some((f_end, _, g_end)) = eval_along(s) else {
            return Err(CtVoxelError::NonFiniteInput { field: "residual", index: None });
        };
        final_res = f_end;
        final_grad = g_end;
    }

    let final_p = [p0_m[0] + s * n_out[0], p0_m[1] + s * n_out[1], p0_m[2] + s * n_out[2]];
    if !(final_p[0].is_finite() && final_p[1].is_finite() && final_p[2].is_finite()) {
        return Err(CtVoxelError::NonFiniteInput { field: "position_m", index: None });
    }
    if !final_res.is_finite() {
        return Err(CtVoxelError::NonFiniteInput { field: "residual", index: None });
    }
    let gn = vec3_norm(final_grad)?;
    let out_n = if gn > 1e-30 { [-final_grad[0] / gn, -final_grad[1] / gn, -final_grad[2] / gn] } else { n_out };
    if !(out_n[0].is_finite() && out_n[1].is_finite() && out_n[2].is_finite()) {
        return Err(CtVoxelError::NonFiniteInput { field: "outward_normal", index: None });
    }

    Ok(Some(RefinedSurfacePoint { position_m: final_p, outward_normal: out_n, residual: final_res, iterations: iters }))
}
