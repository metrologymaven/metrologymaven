//! A point payload is exactly twelve bytes. The visibility buffer uses
//! reversed depth followed by complemented local index, so ties agree with
//! first-instance depth testing. Measurement coordinates are never replaced.
pub(crate) mod gpu;
use super::attr::{Attributes, Material, Style};
use crate::frame::{
    graph::*,
    tier::{default_point_raster, PointRasterPath},
};
use bytemuck::{Pod, Zeroable};
use fid_view_state::state::ViewState;
use wgpu as g;
pub const POINT_PATH: &str = "viz.render.point_path";
pub const POINT_SPLAT: &str = "viz.render.point_splat";

/// Returns `true` when the single-pass 3-vertex fullscreen compute-resolve path (D-069) is
/// applicable and within the adapter's fragment storage-buffer limits.
///
/// - Only applies to compute visibility paths (`Compute64`, `TwoPass32`) in single-pixel
///   non-oriented mode (`!style.oriented && style.size_px == 1.0`).
/// - Preserves strict C2 isolation: `Material::Stepped` requires only 2 storage buffers
///   (`packed` + `winners`) and never binds scalar or RGB streams.
/// - `Material::Rgb` and `Material::Continuous` require 3 storage buffers and a binding size
///   within `max_storage_buffer_binding_size`, automatically falling back to instanced
///   visibility-culled quads when exceeded.
pub fn can_compute_resolve_with_limits(
    path: PointRasterPath,
    style: Style,
    material: &Material,
    point_count: usize,
    max_storage_buffers_per_shader_stage: u32,
    max_storage_buffer_binding_size: u32,
) -> bool {
    if path == PointRasterPath::Sprites || style.oriented || style.size_px != 1.0 {
        return false;
    }
    let n = point_count as u64;
    match material {
        Material::Stepped(_) => max_storage_buffers_per_shader_stage >= 2,
        Material::Rgb(_) => {
            max_storage_buffers_per_shader_stage >= 3
                && n.saturating_mul(16) <= u64::from(max_storage_buffer_binding_size)
        }
        Material::Continuous { .. } => {
            max_storage_buffers_per_shader_stage >= 3
                && n.saturating_mul(4) <= u64::from(max_storage_buffer_binding_size)
        }
    }
}

#[derive(Debug, Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub struct Packed(pub [u32; 3]);
#[derive(Debug, Clone)]
pub struct Chunk {
    pub origin: [f64; 3],
    pub delta: [f32; 3],
    pub points: std::sync::Arc<[Packed]>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidInput,
    Unsupported,
    Graph,
}
fn oct(n: [f32; 3]) -> Result<u16, Error> {
    let norm = n.iter().map(|v| v.abs()).sum::<f32>();
    if !norm.is_finite() || norm == 0. {
        return Err(Error::InvalidInput);
    }
    let [x, y, z] = n.map(|v| v / norm);
    let enc = |x: f32, y: f32| {
        let v = if z < 0. { (1. - y.abs()) * x.signum() } else { x };
        ((v * 0.5 + 0.5) * 255.).round() as u16
    };
    Ok(enc(x, y) | (enc(y, x) << 8))
}
impl Chunk {
    pub fn pack(pos: &[[f64; 3]], normals: Option<&[[f32; 3]]>, attributes: &[Attributes]) -> Result<Self, Error> {
        if pos.is_empty() || pos.len() != attributes.len() || normals.is_some_and(|n| n.len() != pos.len()) {
            return Err(Error::InvalidInput);
        }
        let mut origin = pos[0];
        let mut max = origin;
        for p in pos {
            for k in 0..3 {
                if !p[k].is_finite() {
                    return Err(Error::InvalidInput);
                }
                origin[k] = origin[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
        let step: [f64; 3] = std::array::from_fn(|k| (max[k] - origin[k]) / 65535.);
        let delta = step.map(|x| x as f32);
        if delta.iter().any(|x| !x.is_finite()) {
            return Err(Error::InvalidInput);
        }
        let mut points = Vec::with_capacity(pos.len());
        for (i, p) in pos.iter().enumerate() {
            let q = |k: usize| if step[k] > 0. { ((p[k] - origin[k]) / step[k]).round() as u32 } else { 0 };
            let normal = oct(normals.map_or([0., 0., 1.], |n| n[i]))?;
            points.push(Packed([q(0) | (q(1) << 16), q(2) | (u32::from(normal) << 16), attributes[i].packed()]));
        }
        Ok(Self { origin, delta, points: points.into() })
    }
}
pub struct PointPass {
    pub view: ViewState,
    pub chunk: Chunk,
    pub style: Style,
    pub material: Material,
    pub render_id: u32,
    pub index_base: u32,
    pub total: u64,
}
pub fn supported(graph: &FrameGraph, path: PointRasterPath) -> bool {
    use PointRasterPath::*;
    let features = graph.device().features();
    let limits = graph.device().limits();
    let compute =
        limits.max_compute_invocations_per_workgroup >= 128 && limits.max_storage_buffers_per_shader_stage >= 2;
    match path {
        Compute64 => compute && features.contains(g::Features::SHADER_INT64 | g::Features::SHADER_INT64_ATOMIC_MIN_MAX),
        TwoPass32 => compute,
        Sprites => true,
    }
}
impl PointPass {
    fn validate_cpu(&self) -> Result<(), Error> {
        let n = self.chunk.points.len();
        let valid = match &self.material {
            Material::Rgb(colours) => {
                colours.len() == n && colours.iter().flatten().all(|v| v.is_finite() && (0.0..=1.).contains(v))
            }
            Material::Stepped(lut) | Material::Continuous { palette: lut, .. } => {
                !lut.is_empty() && self.chunk.points.iter().all(|p| ((p.0[2] & 65535) as usize) < lut.len())
            }
        };
        if let Material::Continuous { palette, range, values } = &self.material {
            if values.len() != n
                || palette.len() < 5
                || range[1] <= range[0]
                || range.iter().chain(values).any(|v| !v.is_finite())
            {
                return Err(Error::InvalidInput);
            }
        }
        if !valid
            || n == 0
            || self.total < n as u64
            || n > u32::MAX as usize - self.index_base as usize
            || self.render_id == 0
            || !self.style.size_px.is_finite()
            || !(1.0..=256.).contains(&self.style.size_px)
            || self.view.clips.len() > 8
            || self.view.validate().is_err()
            || self.chunk.origin.iter().any(|x| !x.is_finite())
            || self.chunk.delta.iter().any(|x| !x.is_finite())
        {
            return Err(Error::InvalidInput);
        }
        Ok(())
    }

    pub(super) fn validate(&self, graph: &FrameGraph, path: PointRasterPath) -> Result<(), Error> {
        self.validate_cpu()?;
        let n = self.chunk.points.len();
        let limit = graph.device().limits();
        if let Material::Stepped(lut) | Material::Continuous { palette: lut, .. } = &self.material {
            if lut.len() > limit.max_texture_dimension_2d as usize {
                return Err(Error::InvalidInput);
            }
        }
        let count = u64::from(self.view.viewport.width_px) * u64::from(self.view.viewport.height_px);
        if !supported(graph, path)
            || n as u64 * 16 > limit.max_buffer_size
            || path != PointRasterPath::Sprites
                && (n as u64 * 12 > u64::from(limit.max_storage_buffer_binding_size)
                    || count.saturating_mul(8) > u64::from(limit.max_storage_buffer_binding_size)
                    || n.div_ceil(128) > limit.max_compute_workgroups_per_dimension as usize)
        {
            return Err(Error::Unsupported);
        }
        Ok(())
    }

    fn register_with_cache(
        self,
        graph: &mut FrameGraph,
        force: Option<PointRasterPath>,
        cache: Option<std::rc::Rc<std::cell::RefCell<gpu::PointPassCache>>>,
    ) -> Result<PointRasterPath, Error> {
        let mut path = force.unwrap_or_else(|| default_point_raster(graph.capability_tier()));
        if force.is_none() && self.validate(graph, path) == Err(Error::Unsupported) {
            path = PointRasterPath::Sprites;
        }
        self.validate(graph, path)?;
        graph.set_point_raster(path);
        graph
            .register(PassDecl {
                id: PassId(path.as_str()),
                order: 10,
                inputs: vec![],
                outputs: FRAME_TARGETS.to_vec(),
                run: Box::new(gpu::Draw(self, path, None, cache)),
            })
            .map_err(|_| Error::Graph)?;
        Ok(path)
    }

    pub fn register(self, graph: &mut FrameGraph, force: Option<PointRasterPath>) -> Result<PointRasterPath, Error> {
        self.register_with_cache(graph, force, None)
    }
}

/// Surface-free point readback. IDs are discarded by presentation unless
/// an interaction needs an entity candidate. Neither channel is a measurement.
pub struct PointImage {
    pub rgba: Vec<[u8; 4]>,
    pub ids: Vec<[u32; 2]>,
    pub path: PointRasterPath,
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

/// Deterministic CPU reference implementation of the D-069 single-pixel compute visibility +
/// fullscreen resolve + optional OKLab EDL pipeline (`points.wgsl` + `edl.wgsl`), for
/// `REQ-VIZ.RENDER-011` oracle verification on all platforms including adapter-free CI hosts.
/// Presentation only; never a value of record.
pub fn reference_compute_resolve(pass: &PointPass) -> Result<(PointImage, Vec<f32>), Error> {
    pass.validate_cpu()?;
    if pass.style.oriented || pass.style.size_px != 1.0 {
        return Err(Error::InvalidInput);
    }
    let width = pass.view.viewport.width_px as usize;
    let height = pass.view.viewport.height_px as usize;
    let npix = width.checked_mul(height).ok_or(Error::InvalidInput)?;
    let cam = crate::headless::upload::camera(&pass.view, [width as u32, height as u32], pass.chunk.origin, false);
    let dot3 = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let right = [cam.right[0], cam.right[1], cam.right[2]];
    let up = [cam.up[0], cam.up[1], cam.up[2]];
    let forward = [cam.forward[0], cam.forward[1], cam.forward[2]];
    let eye = [cam.eye_offset[0], cam.eye_offset[1], cam.eye_offset[2]];
    let persp = cam.screen[2] > 0.0;
    let n_clips = cam.screen[3] as usize;

    // Visibility buffer: packed 64-bit `(depth_bits << 32) | !index` matching `compute64.wgsl`
    // and two-pass `points.wgsl` (`depths` + `indices`) atomics.
    let mut cells = vec![0u64; npix];
    for (i, packed) in pass.chunk.points.iter().enumerate() {
        let [v0, v1, _] = packed.0;
        let offset = [
            (v0 & 65535) as f32 * pass.chunk.delta[0],
            (v0 >> 16) as f32 * pass.chunk.delta[1],
            (v1 & 65535) as f32 * pass.chunk.delta[2],
        ];
        let mut clipped = false;
        for plane in cam.planes.iter().take(n_clips) {
            if plane[0] * offset[0] + plane[1] * offset[1] + plane[2] * offset[2] + plane[3] < 0.0 {
                clipped = true;
                break;
            }
        }
        if clipped {
            continue;
        }
        let d = [offset[0] + eye[0], offset[1] + eye[1], offset[2] + eye[2]];
        let z = dot3(d, forward);
        let cx = cam.projection[0] * dot3(d, right);
        let cy = cam.projection[1] * dot3(d, up);
        let (cz, cw) = if persp {
            (cam.projection[2], z)
        } else {
            ((cam.projection[3] - z) / (cam.projection[3] - cam.projection[2]), 1.0)
        };
        if cw <= 0.0 || cz <= 0.0 || cz > cw {
            continue;
        }
        let sx = ((cx / cw) * 0.5 + 0.5) * (width as f32);
        let sy = ((cy / cw) * -0.5 + 0.5) * (height as f32);
        let ix = sx.floor();
        let iy = sy.floor();
        if ix < 0.0 || iy < 0.0 || ix >= width as f32 || iy >= height as f32 {
            continue;
        }
        let px = (iy as usize) * width + (ix as usize);
        let depth_bits = (cz / cw).to_bits();
        if depth_bits != 0 {
            let candidate = (u64::from(depth_bits) << 32) | u64::from(!(i as u32));
            if candidate > cells[px] {
                cells[px] = candidate;
            }
        }
    }

    let lookup_linear = |lut: &[[u8; 4]], bin: usize| -> [f32; 4] {
        let px = lut[bin];
        [srgb_u8_to_linear(px[0]), srgb_u8_to_linear(px[1]), srgb_u8_to_linear(px[2]), f32::from(px[3]) / 255.0]
    };

    let mut linear = vec![[0.0_f32; 4]; npix];
    let mut ids = vec![[0u32; 2]; npix];
    let mut depth = vec![0.0_f32; npix];
    let isolate = pass.style.isolate.map_or(u32::MAX, u32::from);
    let hatch_indet = u32::from(pass.style.hatch);
    let excluded_rgba = [pass.style.excluded[0], pass.style.excluded[1], pass.style.excluded[2], 1.0];

    for py in 0..height {
        for px_x in 0..width {
            let idx = py * width + px_x;
            let cell = cells[idx];
            let depth_bits = (cell >> 32) as u32;
            if depth_bits == 0 {
                continue;
            }
            let winner = !(cell as u32);
            let w_usize = winner as usize;
            if w_usize >= pass.chunk.points.len() {
                continue;
            }
            let flags = pass.chunk.points[w_usize].0[2];
            let bin = flags & 65535;
            let mut c = match &pass.material {
                Material::Rgb(colours) => colours[w_usize],
                Material::Stepped(lut) => lookup_linear(lut, bin as usize),
                Material::Continuous { palette, range, values } => {
                    let main_bins = (palette.len() - 3) as u32;
                    if bin >= main_bins {
                        lookup_linear(palette, bin as usize)
                    } else {
                        let t = ((values[w_usize] - range[0]) / (range[1] - range[0])).clamp(0.0, 1.0)
                            * (main_bins - 1) as f32;
                        let lo = t as usize;
                        let hi = (lo + 1).min((main_bins - 1) as usize);
                        let frac = t.fract();
                        let a = lookup_linear(palette, lo);
                        let b = lookup_linear(palette, hi);
                        std::array::from_fn(|k| a[k] + (b[k] - a[k]) * frac)
                    }
                }
            };
            if (flags & 65536) != 0 {
                c = excluded_rgba;
            } else {
                if isolate != u32::MAX && isolate != bin {
                    c = [c[0] * 0.18, c[1] * 0.18, c[2] * 0.18, c[3]];
                }
                if (((flags & 262144) != 0) || (hatch_indet != 0 && (flags & 131072) != 0)) && ((px_x + py) % 6) < 2 {
                    c = [c[0] * 0.32, c[1] * 0.32, c[2] * 0.32, c[3]];
                }
            }
            linear[idx] = c;
            ids[idx] = [pass.render_id, winner + pass.index_base];
            depth[idx] = f32::from_bits(depth_bits);
        }
    }

    // Optional OKLab L-only Eye-Dome Lighting matching `shaders/edl.wgsl`.
    let mut rgba = vec![[0u8, 0, 0, 255]; npix];
    for py in 0..height {
        for px_x in 0..width {
            let idx = py * width + px_x;
            let mut c = linear[idx];
            let z = depth[idx];
            if pass.style.edl && z != 0.0 {
                let mut shadow = 0.0_f32;
                for (dx, dy) in [(1isize, 0isize), (-1, 0), (0, 1), (0, -1)] {
                    let qx = (px_x as isize + dx).clamp(0, width as isize - 1) as usize;
                    let qy = (py as isize + dy).clamp(0, height as isize - 1) as usize;
                    shadow += (depth[qy * width + qx] - z).max(0.0);
                }
                if shadow != 0.0 {
                    let lms = [
                        c[0] * 0.412_221_47 + c[1] * 0.536_332_54 + c[2] * 0.051_445_99,
                        c[0] * 0.211_903_5 + c[1] * 0.680_699_5 + c[2] * 0.107_396_96,
                        c[0] * 0.088_302_46 + c[1] * 0.281_718_84 + c[2] * 0.629_978_7,
                    ];
                    let delta = (0.2 * shadow).min(0.01);
                    let q = lms.map(|v| {
                        let t = v.max(0.0).powf(1.0 / 3.0) - delta;
                        t * t * t
                    });
                    let rgb = [
                        q[0] * 4.076_741_7 - q[1] * 3.307_711_6 + q[2] * 0.230_969_93,
                        -q[0] * 1.268_438 + q[1] * 2.609_757_4 - q[2] * 0.341_319_4,
                        -q[0] * 0.004_196 - q[1] * 0.703_418_6 + q[2] * 1.707_614_7,
                    ];
                    if rgb.iter().all(|&v| v >= 0.0) {
                        c = [rgb[0], rgb[1], rgb[2], c[3]];
                    }
                }
            }
            // Premultiplied alpha over black background (matching `edl.wgsl` + clear BLACK).
            if c[3] > 0.0 {
                rgba[idx] = [
                    linear_to_srgb_u8(c[0]),
                    linear_to_srgb_u8(c[1]),
                    linear_to_srgb_u8(c[2]),
                    (c[3].clamp(0.0, 1.0) * 255.0).round() as u8,
                ];
            }
        }
    }

    Ok((PointImage { rgba, ids, path: PointRasterPath::TwoPass32 }, depth))
}

impl crate::headless::Renderer {
    pub fn supports_points(&self, path: PointRasterPath) -> bool {
        supported(&self.graph, path)
    }
    pub fn subgroup_points(&self) -> bool {
        self.graph.device().features().contains(g::Features::SUBGROUP)
    }
    pub fn render_points(&mut self, pass: PointPass, path: Option<PointRasterPath>) -> Result<PointImage, Error> {
        let width = pass.view.viewport.width_px;
        let height = pass.view.viewport.height_px;
        if self.targets.as_ref().is_none_or(|t| [t.width(), t.height()] != [width, height]) {
            self.targets = Some(FrameTargets::new_srgb(&self.graph, width, height).map_err(|_| Error::Graph)?);
        }
        let targets = self.targets.as_ref().ok_or(Error::Graph)?;
        let graph = &mut self.graph;
        graph.reset_passes();
        let path = pass.register_with_cache(graph, path, Some(std::rc::Rc::clone(&self.point_cache)))?;
        let result = graph.render(targets, g::Color::BLACK);
        graph.reset_passes();
        result.map_err(|_| Error::Graph)?;
        let mut rgba = Vec::new();
        let mut ids = Vec::new();
        let stripe = MAX_READBACK_PIXELS.checked_div(u64::from(width)).ok_or(Error::InvalidInput)? as u32;
        if stripe == 0 {
            return Err(Error::InvalidInput);
        }
        for y in (0..height).step_by(stripe as usize) {
            let rect = Rect { x: 0, y, width, height: stripe.min(height - y) };
            rgba.extend(graph.read_colour(targets, rect).map_err(|_| Error::Graph)?);
            ids.extend(graph.read_id(targets, rect).map_err(|_| Error::Graph)?);
        }
        Ok(PointImage { rgba, ids, path })
    }
}
