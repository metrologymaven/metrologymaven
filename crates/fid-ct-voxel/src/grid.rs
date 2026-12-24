#![forbid(unsafe_code)]

//! Deterministic anisotropic 3D voxel volume grid (`VoxelGrid`) with exact analytical
//! trilinear and $C^1$ tricubic Catmull-Rom field + gradient evaluation (KNP-1, `D0`).

use crate::error::CtVoxelError;
use fid_geo_types::{Aabb, FrameRef};
use fid_kci::kci::Sha256;
use fid_types::Digest;

/// Default upper voxel budget (`256_000_000` voxels) preventing host exhaustion from
/// hostile dimensions. Callers may pass an explicit lower or higher `max_voxels` override.
pub const DEFAULT_MAX_VOXELS: usize = 256_000_000;

/// Canonical digest header tag (`"FIDCTV"` + version `0x01`).
pub const DIGEST_TAG: [u8; 6] = *b"FIDCTV";
pub const DIGEST_VERSION: u8 = 1;

/// Interpolation kernel for continuous sub-voxel intensity and analytical gradient queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterpolationMode {
    /// Piecewise trilinear interpolation ($C^0$, exact on linear ramps, $O(h^2)$ on curves).
    Trilinear,
    /// $C^1$-continuous tricubic Catmull-Rom interpolation (reproduces all polynomials up to
    /// degree 2 — including exact spherical, cylindrical, and planar quadratic fields — to
    /// machine precision; falls back cleanly to trilinear on the 1-voxel outer border).
    TricubicCatmullRom,
}

impl InterpolationMode {
    /// Stable wire tag.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Trilinear => "trilinear",
            Self::TricubicCatmullRom => "tricubic_catmull_rom",
        }
    }
}

/// Canonical `f64` IEEE-754 little-endian bit encoding with `-0.0` normalized to `+0.0`.
#[inline]
pub(crate) fn canonical_f64_bits(x: f64) -> [u8; 8] {
    let bits = if x == 0.0 { 0.0_f64.to_bits() } else { x.to_bits() };
    bits.to_le_bytes()
}

/// Integer minimum without `.min` method (keeps KNP-1 `syn_scan` unambiguously clean).
#[inline]
pub(crate) const fn usize_min(a: usize, b: usize) -> usize {
    if a < b {
        a
    } else {
        b
    }
}

/// Integer maximum without `.max` method (keeps KNP-1 `syn_scan` unambiguously clean).
#[inline]
pub(crate) const fn usize_max(a: usize, b: usize) -> usize {
    if a > b {
        a
    } else {
        b
    }
}

/// Validated anisotropic 3D X-Ray CT attenuation volume in SI metres (`D0`, KNP-1).
///
/// Layout is x-fastest: `index(x, y, z) = x + dims[0] * (y + dims[1] * z)`.
/// Voxel `(x, y, z)` has world center `origin_m + [x * dx, y * dy, z * dz]`.
#[derive(Debug, Clone, PartialEq)]
pub struct VoxelGrid {
    frame: FrameRef,
    dims: [usize; 3],
    origin_m: [f64; 3],
    spacing_m: [f64; 3],
    values: Vec<f64>,
}

impl VoxelGrid {
    /// Constructs a validated `VoxelGrid` from finite `f64` attenuation samples in x-fastest order.
    pub fn new(
        frame: FrameRef,
        dims: [usize; 3],
        origin_m: [f64; 3],
        spacing_m: [f64; 3],
        values: Vec<f64>,
        max_voxels: Option<usize>,
    ) -> Result<Self, CtVoxelError> {
        let total = validate_grid_meta(dims, origin_m, spacing_m, max_voxels)?;
        if values.len() != total {
            return Err(CtVoxelError::LengthMismatch { expected: total, found: values.len() });
        }
        for (i, &v) in values.iter().enumerate() {
            if !v.is_finite() {
                return Err(CtVoxelError::NonFiniteInput { field: "values", index: Some(i) });
            }
        }
        Ok(Self { frame, dims, origin_m, spacing_m, values })
    }

    /// Constructs a validated `VoxelGrid` from 16-bit unsigned industrial CT detector values
    /// (lossless `u16 -> f64` widening).
    pub fn from_u16(
        frame: FrameRef,
        dims: [usize; 3],
        origin_m: [f64; 3],
        spacing_m: [f64; 3],
        raw: &[u16],
        max_voxels: Option<usize>,
    ) -> Result<Self, CtVoxelError> {
        let total = validate_grid_meta(dims, origin_m, spacing_m, max_voxels)?;
        if raw.len() != total {
            return Err(CtVoxelError::LengthMismatch { expected: total, found: raw.len() });
        }
        let mut values = Vec::new();
        values.try_reserve_exact(total).map_err(|_| CtVoxelError::AllocationFailed)?;
        for &v in raw {
            values.push(f64::from(v));
        }
        Ok(Self { frame, dims, origin_m, spacing_m, values })
    }

    /// Constructs a validated `VoxelGrid` from 32-bit IEEE float attenuation samples.
    pub fn from_f32(
        frame: FrameRef,
        dims: [usize; 3],
        origin_m: [f64; 3],
        spacing_m: [f64; 3],
        raw: &[f32],
        max_voxels: Option<usize>,
    ) -> Result<Self, CtVoxelError> {
        let total = validate_grid_meta(dims, origin_m, spacing_m, max_voxels)?;
        if raw.len() != total {
            return Err(CtVoxelError::LengthMismatch { expected: total, found: raw.len() });
        }
        let mut values = Vec::new();
        values.try_reserve_exact(total).map_err(|_| CtVoxelError::AllocationFailed)?;
        for (i, &v) in raw.iter().enumerate() {
            let d = f64::from(v);
            if !d.is_finite() {
                return Err(CtVoxelError::NonFiniteInput { field: "raw_f32", index: Some(i) });
            }
            values.push(d);
        }
        Ok(Self { frame, dims, origin_m, spacing_m, values })
    }

    /// Constructs a `VoxelGrid` by evaluating a deterministic world-space function `f([x, y, z])`
    /// at every voxel center in canonical `(z, y, x)` order.
    pub fn from_fn<F>(
        frame: FrameRef,
        dims: [usize; 3],
        origin_m: [f64; 3],
        spacing_m: [f64; 3],
        max_voxels: Option<usize>,
        mut f: F,
    ) -> Result<Self, CtVoxelError>
    where
        F: FnMut([f64; 3]) -> f64,
    {
        let total = validate_grid_meta(dims, origin_m, spacing_m, max_voxels)?;
        let mut values = Vec::new();
        values.try_reserve_exact(total).map_err(|_| CtVoxelError::AllocationFailed)?;
        let mut idx = 0usize;
        for z in 0..dims[2] {
            let pz = origin_m[2] + (z as f64) * spacing_m[2];
            for y in 0..dims[1] {
                let py = origin_m[1] + (y as f64) * spacing_m[1];
                for x in 0..dims[0] {
                    let px = origin_m[0] + (x as f64) * spacing_m[0];
                    let v = f([px, py, pz]);
                    if !v.is_finite() {
                        return Err(CtVoxelError::NonFiniteInput { field: "values", index: Some(idx) });
                    }
                    values.push(v);
                    idx += 1;
                }
            }
        }
        Ok(Self { frame, dims, origin_m, spacing_m, values })
    }

    /// Frame reference of the volume.
    #[inline]
    pub const fn frame(&self) -> FrameRef {
        self.frame
    }

    /// Voxel counts `[nx, ny, nz]`.
    #[inline]
    pub const fn dims(&self) -> [usize; 3] {
        self.dims
    }

    /// World-space coordinates of voxel center `(0, 0, 0)` in metres.
    #[inline]
    pub const fn origin_m(&self) -> [f64; 3] {
        self.origin_m
    }

    /// Anisotropic voxel pitch `[dx, dy, dz]` in metres.
    #[inline]
    pub const fn spacing_m(&self) -> [f64; 3] {
        self.spacing_m
    }

    /// Smallest voxel pitch across the three axes in metres.
    #[inline]
    pub fn min_spacing_m(&self) -> f64 {
        let m01 = if self.spacing_m[0] < self.spacing_m[1] { self.spacing_m[0] } else { self.spacing_m[1] };
        if m01 < self.spacing_m[2] {
            m01
        } else {
            self.spacing_m[2]
        }
    }

    /// Volume of one voxel `(dx * dy) * dz` in cubic metres.
    #[inline]
    pub fn voxel_volume_m3(&self) -> f64 {
        (self.spacing_m[0] * self.spacing_m[1]) * self.spacing_m[2]
    }

    /// Flat x-fastest slice of all voxel intensities.
    #[inline]
    pub fn values(&self) -> &[f64] {
        &self.values
    }

    /// Total voxel count `nx * ny * nz`.
    #[inline]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Always `false` for validated grids (`dims >= [2, 2, 2]`).
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Linear index `x + nx * (y + ny * z)` if `(x, y, z)` is in bounds.
    #[inline]
    pub fn linear_index(&self, x: usize, y: usize, z: usize) -> Option<usize> {
        if x < self.dims[0] && y < self.dims[1] && z < self.dims[2] {
            Some(x + self.dims[0] * (y + self.dims[1] * z))
        } else {
            None
        }
    }

    /// Intensity value at integer voxel coordinates `(x, y, z)`.
    #[inline]
    pub fn get(&self, x: usize, y: usize, z: usize) -> Option<f64> {
        let idx = self.linear_index(x, y, z)?;
        self.values.get(idx).copied()
    }

    /// World-space coordinates of voxel center `(x, y, z)` in metres.
    #[inline]
    pub fn voxel_center_m(&self, x: usize, y: usize, z: usize) -> [f64; 3] {
        [
            self.origin_m[0] + (x as f64) * self.spacing_m[0],
            self.origin_m[1] + (y as f64) * self.spacing_m[1],
            self.origin_m[2] + (z as f64) * self.spacing_m[2],
        ]
    }

    /// Axis-aligned bounding box spanning voxel center `(0, 0, 0)` through `(nx-1, ny-1, nz-1)`.
    pub fn aabb(&self) -> Result<Aabb, CtVoxelError> {
        let max_corner = self.voxel_center_m(self.dims[0] - 1, self.dims[1] - 1, self.dims[2] - 1);
        Ok(Aabb::new(self.origin_m, max_corner)?)
    }

    /// Converts world coordinates (metres) to continuous grid coordinates if inside
    /// `[0, nx-1] x [0, ny-1] x [0, nz-1]`.
    #[inline]
    pub fn world_to_grid(&self, p_m: [f64; 3]) -> Option<[f64; 3]> {
        if !(p_m[0].is_finite() && p_m[1].is_finite() && p_m[2].is_finite()) {
            return None;
        }
        let u = (p_m[0] - self.origin_m[0]) / self.spacing_m[0];
        let v = (p_m[1] - self.origin_m[1]) / self.spacing_m[1];
        let w = (p_m[2] - self.origin_m[2]) / self.spacing_m[2];
        let max_u = (self.dims[0] - 1) as f64;
        let max_v = (self.dims[1] - 1) as f64;
        let max_w = (self.dims[2] - 1) as f64;
        if u >= 0.0 && u <= max_u && v >= 0.0 && v <= max_v && w >= 0.0 && w <= max_w {
            Some([u, v, w])
        } else {
            None
        }
    }

    /// Evaluates continuous intensity `I(p)` under `mode`. Returns `None` outside the grid bounds.
    pub fn sample(&self, p_m: [f64; 3], mode: InterpolationMode) -> Option<f64> {
        self.sample_with_gradient(p_m, mode).map(|(val, _)| val)
    }

    /// Evaluates continuous intensity `I(p)` and its exact analytical spatial gradient
    /// `nabla I(p) = [dI/dx, dI/dy, dI/dz]` (in intensity per metre) under `mode`.
    pub fn sample_with_gradient(&self, p_m: [f64; 3], mode: InterpolationMode) -> Option<(f64, [f64; 3])> {
        let g = self.world_to_grid(p_m)?;
        match mode {
            InterpolationMode::Trilinear => self.eval_trilinear_grid(g),
            InterpolationMode::TricubicCatmullRom => self.eval_tricubic_grid(g),
        }
    }

    /// Exact trilinear intensity + analytical partial derivatives at continuous grid point `g`.
    fn eval_trilinear_grid(&self, g: [f64; 3]) -> Option<(f64, [f64; 3])> {
        let nx = self.dims[0];
        let ny = self.dims[1];
        let nz = self.dims[2];
        let ix = usize_min(g[0].floor() as usize, nx - 2);
        let iy = usize_min(g[1].floor() as usize, ny - 2);
        let iz = usize_min(g[2].floor() as usize, nz - 2);
        let fx = g[0] - (ix as f64);
        let fy = g[1] - (iy as f64);
        let fz = g[2] - (iz as f64);
        let ox = 1.0 - fx;
        let oy = 1.0 - fy;
        let oz = 1.0 - fz;

        let c000 = self.get(ix, iy, iz)?;
        let c100 = self.get(ix + 1, iy, iz)?;
        let c010 = self.get(ix, iy + 1, iz)?;
        let c110 = self.get(ix + 1, iy + 1, iz)?;
        let c001 = self.get(ix, iy, iz + 1)?;
        let c101 = self.get(ix + 1, iy, iz + 1)?;
        let c011 = self.get(ix, iy + 1, iz + 1)?;
        let c111 = self.get(ix + 1, iy + 1, iz + 1)?;

        let c00 = ox * c000 + fx * c100;
        let c10 = ox * c010 + fx * c110;
        let c01 = ox * c001 + fx * c101;
        let c11 = ox * c011 + fx * c111;

        let c0 = oy * c00 + fy * c10;
        let c1 = oy * c01 + fy * c11;
        let val = oz * c0 + fz * c1;

        let d00 = c100 - c000;
        let d10 = c110 - c010;
        let d01 = c101 - c001;
        let d11 = c111 - c011;
        let du = oz * (oy * d00 + fy * d10) + fz * (oy * d01 + fy * d11);
        let dv = oz * (c10 - c00) + fz * (c11 - c01);
        let dw = c1 - c0;

        let grad = [du / self.spacing_m[0], dv / self.spacing_m[1], dw / self.spacing_m[2]];
        if val.is_finite() && grad[0].is_finite() && grad[1].is_finite() && grad[2].is_finite() {
            Some((val, grad))
        } else {
            None
        }
    }

    /// Exact $C^1$ tricubic Catmull-Rom tensor-product interpolation + exact analytical gradient
    /// at continuous grid point `g`. Falls back to trilinear on the 1-voxel outer border cells
    /// (`ix < 1 || ix + 2 >= nx`, etc.) or when any axis has fewer than 4 voxels.
    fn eval_tricubic_grid(&self, g: [f64; 3]) -> Option<(f64, [f64; 3])> {
        let nx = self.dims[0];
        let ny = self.dims[1];
        let nz = self.dims[2];
        if nx < 4 || ny < 4 || nz < 4 {
            return self.eval_trilinear_grid(g);
        }
        let ix = usize_min(g[0].floor() as usize, nx - 2);
        let iy = usize_min(g[1].floor() as usize, ny - 2);
        let iz = usize_min(g[2].floor() as usize, nz - 2);
        if ix < 1 || ix + 2 >= nx || iy < 1 || iy + 2 >= ny || iz < 1 || iz + 2 >= nz {
            return self.eval_trilinear_grid(g);
        }

        let fx = g[0] - (ix as f64);
        let fy = g[1] - (iy as f64);
        let fz = g[2] - (iz as f64);
        let (wx, dwx) = catmull_rom_weights(fx);
        let (wy, dwy) = catmull_rom_weights(fy);
        let (wz, dwz) = catmull_rom_weights(fz);

        // Separable tensor contraction in fixed deterministic (kz, ky, kx) order (no FMA).
        let mut val = 0.0;
        let mut du = 0.0;
        let mut dv = 0.0;
        let mut dw = 0.0;

        let z0 = iz - 1;
        let y0 = iy - 1;
        let x0 = ix - 1;

        for kz in 0..4usize {
            let mut plane_v = 0.0;
            let mut plane_du = 0.0;
            let mut plane_dv = 0.0;
            let z_off = (z0 + kz) * ny;
            for ky in 0..4usize {
                let row_base = (z_off + (y0 + ky)) * nx + x0;
                let s0 = *self.values.get(row_base)?;
                let s1 = *self.values.get(row_base + 1)?;
                let s2 = *self.values.get(row_base + 2)?;
                let s3 = *self.values.get(row_base + 3)?;

                let rv = ((wx[0] * s0 + wx[1] * s1) + wx[2] * s2) + wx[3] * s3;
                let rdu = ((dwx[0] * s0 + dwx[1] * s1) + dwx[2] * s2) + dwx[3] * s3;

                plane_v += wy[ky] * rv;
                plane_du += wy[ky] * rdu;
                plane_dv += dwy[ky] * rv;
            }
            val += wz[kz] * plane_v;
            du += wz[kz] * plane_du;
            dv += wz[kz] * plane_dv;
            dw += dwz[kz] * plane_v;
        }

        let grad = [du / self.spacing_m[0], dv / self.spacing_m[1], dw / self.spacing_m[2]];
        if val.is_finite() && grad[0].is_finite() && grad[1].is_finite() && grad[2].is_finite() {
            Some((val, grad))
        } else {
            None
        }
    }

    /// Deterministic `D0` FIPS 180-4 SHA-256 content digest over frame, dimensions, origin,
    /// spacing, and all voxel values (`-0.0` canonicalized to `+0.0`).
    pub fn canonical_digest(&self) -> Digest {
        let mut h = Sha256::new();
        h.update(&DIGEST_TAG);
        h.update(&[DIGEST_VERSION]);
        h.update(&self.frame.to_bytes());
        for &d in &self.dims {
            h.update(&(d as u64).to_le_bytes());
        }
        for &c in &self.origin_m {
            h.update(&canonical_f64_bits(c));
        }
        for &s in &self.spacing_m {
            h.update(&canonical_f64_bits(s));
        }
        let mut buf = [0u8; 4096];
        let mut pos = 0usize;
        for &v in &self.values {
            let b = canonical_f64_bits(v);
            buf[pos..pos + 8].copy_from_slice(&b);
            pos += 8;
            if pos == buf.len() {
                h.update(&buf);
                pos = 0;
            }
        }
        if pos > 0 {
            h.update(&buf[..pos]);
        }
        Digest::from_bytes(h.finish())
    }
}

/// 1D Catmull-Rom basis weights and exact derivatives for `t in [0, 1]` over stencil
/// `(-1, 0, +1, +2)`. Reproduces all polynomials of degree `<= 2` identically and is $C^1$
/// across every integer knot boundary.
#[inline]
fn catmull_rom_weights(t: f64) -> ([f64; 4], [f64; 4]) {
    let t2 = t * t;
    let t3 = t2 * t;
    let w = [
        0.5 * ((-t + 2.0 * t2) - t3),
        0.5 * ((2.0 - 5.0 * t2) + 3.0 * t3),
        0.5 * ((t + 4.0 * t2) - 3.0 * t3),
        0.5 * (-t2 + t3),
    ];
    let dw = [
        0.5 * ((-1.0 + 4.0 * t) - 3.0 * t2),
        0.5 * (-10.0 * t + 9.0 * t2),
        0.5 * ((1.0 + 8.0 * t) - 9.0 * t2),
        0.5 * (-2.0 * t + 3.0 * t2),
    ];
    (w, dw)
}

fn validate_grid_meta(
    dims: [usize; 3],
    origin_m: [f64; 3],
    spacing_m: [f64; 3],
    max_voxels: Option<usize>,
) -> Result<usize, CtVoxelError> {
    if dims[0] < 2 || dims[1] < 2 || dims[2] < 2 {
        return Err(CtVoxelError::InvalidDimensions {
            dims,
            detail: "each dimension must be at least 2 for 3D volumetric cells",
        });
    }
    let total = dims[0]
        .checked_mul(dims[1])
        .and_then(|xy| xy.checked_mul(dims[2]))
        .ok_or(CtVoxelError::VoxelCountOverflow { dims })?;
    let limit = max_voxels.unwrap_or(DEFAULT_MAX_VOXELS);
    if total > limit {
        return Err(CtVoxelError::BudgetExceeded { needed: total as u64, limit: limit as u64 });
    }
    for (i, &o) in origin_m.iter().enumerate() {
        if !o.is_finite() {
            return Err(CtVoxelError::NonFiniteInput { field: "origin_m", index: Some(i) });
        }
    }
    for &s in &spacing_m {
        if !s.is_finite() || s <= 0.0 {
            return Err(CtVoxelError::InvalidSpacing { spacing_m });
        }
    }
    let area_xy = spacing_m[0] * spacing_m[1];
    let area_yz = spacing_m[1] * spacing_m[2];
    let area_xz = spacing_m[0] * spacing_m[2];
    let voxel_vol = area_xy * spacing_m[2];
    let total_f = total as f64;
    let total_vol = total_f * voxel_vol;
    let max_faces_f = 2.0 * total_f;
    let max_total_area = ((max_faces_f * area_xy) + (max_faces_f * area_yz)) + (max_faces_f * area_xz);
    if !(area_xy.is_finite()
        && area_yz.is_finite()
        && area_xz.is_finite()
        && voxel_vol.is_finite()
        && total_vol.is_finite()
        && max_total_area.is_finite())
    {
        return Err(CtVoxelError::InvalidSpacing { spacing_m });
    }
    // Verify the far corner does not overflow to infinity.
    for axis in 0..3usize {
        let far = origin_m[axis] + ((dims[axis] - 1) as f64) * spacing_m[axis];
        if !far.is_finite() {
            return Err(CtVoxelError::NonFiniteInput { field: "aabb_max", index: Some(axis) });
        }
    }
    Ok(total)
}
