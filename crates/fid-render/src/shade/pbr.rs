//! Presentation-only Studio GGX inspection shading and hue-preserving OKLab SSAO (D-069).
//!
//! Strictly visual (determinism class N for GPU pixels; never a value of record, GD&T result,
//! or deviation bin classification per `CONSTITUTION C1/C2` and `REQ-VIZ.RENDER-006`).
//! Includes deterministic CPU reference implementations for `REQ-VIZ.RENDER-011` oracle testing.

/// Screen-space ambient occlusion configuration (D-069 §2).
///
/// Modulates only OKLab lightness `L` in linear RGB space, bisecting `ΔL` along the
/// constant-hue ray whenever a saturated LUT colour approaches the linear-sRGB gamut floor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SsaoOptions {
    pub enabled: bool,
    /// Sampling disc radius in pixels (`1.0..=64.0`).
    pub radius_px: f32,
    /// Occlusion gain multiplier (`0.0..=100.0`).
    pub strength: f32,
    /// Reversed-Z depth concavity deadband (`0.0..=0.05`) preventing flat-surface noise.
    pub bias: f32,
    /// Maximum OKLab lightness reduction (`0.0..=0.35`).
    pub max_delta_l: f32,
}

impl SsaoOptions {
    /// Disabled by default so existing golden images and callers remain bit-unchanged.
    pub const OFF: Self = Self { enabled: false, radius_px: 10.0, strength: 16.0, bias: 1e-4, max_delta_l: 0.14 };

    /// Balanced metrology studio preset for cavity, fillet, bore, and step inspection.
    pub const METROLOGY: Self = Self { enabled: true, ..Self::OFF };

    /// Validates all parameters are finite and within safe presentation bounds.
    pub fn is_valid(self) -> bool {
        if !self.enabled {
            return true;
        }
        self.radius_px.is_finite()
            && (1.0..=64.0).contains(&self.radius_px)
            && self.strength.is_finite()
            && (0.0..=100.0).contains(&self.strength)
            && self.bias.is_finite()
            && (0.0..=0.05).contains(&self.bias)
            && self.max_delta_l.is_finite()
            && (0.0..=0.35).contains(&self.max_delta_l)
    }

    pub(crate) fn uniform(self) -> [f32; 4] {
        [self.radius_px, self.strength, self.bias, self.max_delta_l]
    }
}

impl Default for SsaoOptions {
    fn default() -> Self {
        Self::OFF
    }
}

/// Optional presentation effects for [`crate::headless::Renderer::render_with_effects`].
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RenderEffects {
    /// Replaces Lambertian shading on `Shaded` / `ShadedEdges` meshes with 3-point linear-RGB
    /// Studio GGX microfacet shading (with subtle dielectric clearcoat for machined surfaces).
    pub studio_ggx: bool,
    /// Optional hue-preserving OKLab `L`-only screen-space ambient occlusion post-pass.
    pub ssao: SsaoOptions,
}

impl RenderEffects {
    /// Both Studio GGX microfacet shading and hue-preserving OKLab SSAO enabled.
    pub const STUDIO_INSPECTION: Self = Self { studio_ggx: true, ssao: SsaoOptions::METROLOGY };
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let len = dot3(v, v).sqrt();
    if len > 0.0 && len.is_finite() {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0, 0.0, 1.0]
    }
}

fn ggx_light(albedo: [f32; 3], n: [f32; 3], l: [f32; 3], radiance: [f32; 3]) -> [f32; 3] {
    let ndotl = dot3(n, l).max(0.0);
    if ndotl <= 0.0 {
        return [0.0; 3];
    }
    let ndotv = n[2].max(0.001);
    let h = normalize3([l[0], l[1], l[2] + 1.0]);
    let ndoth = dot3(n, h).max(0.0);
    let vdoth = h[2].max(0.0);
    let metallic = 0.35_f32;
    let a = 0.0784_f32;
    let a2 = a * a;
    let denom = ndoth * ndoth * (a2 - 1.0) + 1.0;
    let d = a2 / (core::f32::consts::PI * denom * denom + 0.000_01);
    let gv = ndotl * (ndotv * ndotv * (1.0 - a2) + a2).sqrt();
    let gl = ndotv * (ndotl * ndotl * (1.0 - a2) + a2).sqrt();
    let vis = 0.5 / (gv + gl).max(0.0001);
    let one_m = 1.0 - vdoth;
    let one_m5 = one_m * one_m * one_m * one_m * one_m;
    let ca2 = 0.000_384_16_f32;
    let cden = ndoth * ndoth * (ca2 - 1.0) + 1.0;
    let cd = ca2 / (core::f32::consts::PI * cden * cden + 0.000_01);
    let cf = 0.04 + 0.96 * one_m5;
    let coat = 0.045 * cd * cf;
    std::array::from_fn(|k| {
        let f0 = 0.04 * (1.0 - metallic) + albedo[k] * metallic;
        let f = f0 + (1.0 - f0) * one_m5;
        let spec = d * vis * f;
        let diff = (1.0 - f) * (1.0 - metallic) * albedo[k] * core::f32::consts::FRAC_1_PI;
        (diff + spec + coat) * radiance[k] * ndotl
    })
}

/// Deterministic CPU reference matching `studio_ggx()` in `shaders/surface.wgsl` (`REQ-VIZ.RENDER-011`).
/// Inputs are linear RGB albedo and camera-space normal; output is linear RGB in `[0, 1]^3`.
pub fn studio_ggx_linear(albedo: [f32; 3], normal: [f32; 3]) -> [f32; 3] {
    let n_unit = normalize3(normal);
    let n = if n_unit[2] < 0.0 { [-n_unit[0], -n_unit[1], -n_unit[2]] } else { n_unit };
    let key = ggx_light(albedo, n, normalize3([0.45, 0.55, 0.70]), [2.40, 2.38, 2.34]);
    let rim = ggx_light(albedo, n, normalize3([-0.65, 0.35, 0.45]), [0.95, 1.05, 1.25]);
    let fill = ggx_light(albedo, n, normalize3([0.0, -0.60, 0.80]), [0.55, 0.58, 0.65]);
    let t = 0.5 * n[1] + 0.5;
    let lo = [0.14_f32, 0.15, 0.17];
    let hi = [0.28_f32, 0.30, 0.33];
    std::array::from_fn(|k| {
        let hemi = (lo[k] + (hi[k] - lo[k]) * t) * albedo[k];
        let hdr = hemi + key[k] + rim[k] + fill[k];
        hdr / (1.0 + hdr * 0.25)
    })
}

fn srgb_u8_to_linear(v: u8) -> f32 {
    let s = f32::from(v) / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb_u8(v: f32) -> u8 {
    let c = v.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

fn srgb_to_lms_cbrt(rgb: [f32; 3]) -> [f32; 3] {
    let lms = [
        rgb[0] * 0.412_221_47 + rgb[1] * 0.536_332_54 + rgb[2] * 0.051_445_99,
        rgb[0] * 0.211_903_5 + rgb[1] * 0.680_699_5 + rgb[2] * 0.107_396_96,
        rgb[0] * 0.088_302_46 + rgb[1] * 0.281_718_84 + rgb[2] * 0.629_978_7,
    ];
    lms.map(|v| v.max(0.0).powf(1.0 / 3.0))
}

fn oklab_darken_l_in_gamut(rgb: [f32; 3], target_dl: f32) -> [f32; 3] {
    if target_dl <= 0.0 {
        return rgb;
    }
    let t0 = srgb_to_lms_cbrt(rgb);
    let l_ok = t0[0] * 0.210_454_26 + t0[1] * 0.793_617_8 - t0[2] * 0.004_072_047;
    if l_ok <= 0.0001 {
        return rgb;
    }
    let k = (l_ok - target_dl).max(0.15 * l_ok) / l_ok;
    let s = k * k * k;
    [rgb[0] * s, rgb[1] * s, rgb[2] * s]
}

/// Deterministic CPU reference matching `@fragment fn ssao` in `shaders/edl.wgsl` (`REQ-VIZ.RENDER-011`).
///
/// Expects row-major sRGB `rgba` and reversed-Z `depth` (`0.0` background, `(0.0, 1.0]` geometry)
/// of length `size[0] * size[1]`. Returns an unchanged copy if `cfg` is disabled or invalid.
pub fn apply_oklab_ssao(rgba: &[[u8; 4]], depth: &[f32], size: [u32; 2], cfg: SsaoOptions) -> Vec<[u8; 4]> {
    let w = size[0] as usize;
    let h = size[1] as usize;
    let Some(npix) = w.checked_mul(h) else {
        return rgba.to_vec();
    };
    if !cfg.enabled || !cfg.is_valid() || rgba.len() != npix || depth.len() != npix || w == 0 || h == 0 {
        return rgba.to_vec();
    }
    let mut out = rgba.to_vec();
    let max_x = w as isize - 1;
    let max_y = h as isize - 1;
    for py in 0..h {
        for px in 0..w {
            let idx = py * w + px;
            let z = depth[idx];
            if z == 0.0 || !z.is_finite() {
                continue;
            }
            let ign = (52.982_918 * ((px as f32) * 0.067_110_56 + (py as f32) * 0.005_837_15).fract()).fract();
            let base_angle = ign * core::f32::consts::TAU;
            let range_z = (z * 0.15).max(0.002);
            let mut occ = 0.0_f32;
            for k in 0..8u32 {
                let ang = base_angle + (k as f32) * (core::f32::consts::FRAC_PI_8);
                let ring = if (k & 1) == 1 { cfg.radius_px } else { 0.5 * cfg.radius_px };
                let ox = (ang.cos() * ring).round() as isize;
                let oy = (ang.sin() * ring).round() as isize;
                if ox == 0 && oy == 0 {
                    continue;
                }
                let qpx = (px as isize + ox).clamp(0, max_x) as usize;
                let qpy = (py as isize + oy).clamp(0, max_y) as usize;
                let qnx = (px as isize - ox).clamp(0, max_x) as usize;
                let qny = (py as isize - oy).clamp(0, max_y) as usize;
                let zp = depth[qpy * w + qpx];
                let zn = depth[qny * w + qnx];
                let dp = zp - z;
                let dn = zn - z;
                let wp = if zp > 0.0 { (1.0 - dp.abs() / range_z).clamp(0.0, 1.0) } else { 0.0 };
                let wn = if zn > 0.0 { (1.0 - dn.abs() / range_z).clamp(0.0, 1.0) } else { 0.0 };
                occ += ((dp * wp + dn * wn) * 0.5 - cfg.bias).max(0.0);
            }
            let ao = ((occ * 0.125) * cfg.strength).clamp(0.0, 1.0);
            let target_dl = ao * cfg.max_delta_l;
            if target_dl <= 0.0 {
                continue;
            }
            let src = rgba[idx];
            let lin = [srgb_u8_to_linear(src[0]), srgb_u8_to_linear(src[1]), srgb_u8_to_linear(src[2])];
            let shaded = oklab_darken_l_in_gamut(lin, target_dl);
            out[idx] =
                [linear_to_srgb_u8(shaded[0]), linear_to_srgb_u8(shaded[1]), linear_to_srgb_u8(shaded[2]), src[3]];
        }
    }
    out
}
