//! A point payload is exactly twelve bytes. The visibility buffer uses
//! reversed depth followed by complemented local index, so ties agree with
//! first-instance depth testing. Measurement coordinates are never replaced.
pub(super) mod gpu;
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
    pub(super) fn validate(&self, graph: &FrameGraph, path: PointRasterPath) -> Result<(), Error> {
        let n = self.chunk.points.len();
        let valid = match &self.material {
            Material::Rgb(colours) => {
                colours.len() == n && colours.iter().flatten().all(|v| v.is_finite() && (0.0..=1.).contains(v))
            }
            Material::Stepped(lut) | Material::Continuous { palette: lut, .. } => {
                !lut.is_empty()
                    && lut.len() <= graph.device().limits().max_texture_dimension_2d as usize
                    && self.chunk.points.iter().all(|p| ((p.0[2] & 65535) as usize) < lut.len())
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
        let limit = graph.device().limits();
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
    pub fn register(self, graph: &mut FrameGraph, force: Option<PointRasterPath>) -> Result<PointRasterPath, Error> {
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
                run: Box::new(gpu::Draw(self, path, None)),
            })
            .map_err(|_| Error::Graph)?;
        Ok(path)
    }
}

/// Surface-free point readback. IDs are discarded by presentation unless
/// an interaction needs an entity candidate. Neither channel is a measurement.
pub struct PointImage {
    pub rgba: Vec<[u8; 4]>,
    pub ids: Vec<[u32; 2]>,
    pub path: PointRasterPath,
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
        let graph = &mut self.graph;
        let targets = FrameTargets::new_srgb(graph, width, height).map_err(|_| Error::Graph)?;
        graph.reset_passes();
        let path = pass.register(graph, path)?;
        let result = graph.render(&targets, g::Color::BLACK);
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
            rgba.extend(graph.read_colour(&targets, rect).map_err(|_| Error::Graph)?);
            ids.extend(graph.read_id(&targets, rect).map_err(|_| Error::Graph)?);
        }
        Ok(PointImage { rgba, ids, path })
    }
}
