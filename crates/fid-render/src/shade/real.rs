//! The realistic look (D-135): metal under lamps that a formula gives, with real shadows. Each frame knows one
//! direction of the light and is shifted by less than a pixel; frames of a picture that stands still are added up.
//! Display only: no value is read from a lit colour, and colours of a key are not lit.
use crate::{
    frame::{
        graph::{FrameTargets, Pass, PassContext, DEPTH_FORMAT, ID_FORMAT},
        tier::CapabilityTier,
    },
    headless::{
        upload::{camera, Uniform},
        HeadlessError,
    },
    shade::mesh::EdgeCache,
};
use bytemuck::{Pod, Zeroable};
use fid_types::Digest;
use fid_view_state::{
    draw::{cross, dot, opacity, sub, unit, Mesh, MeshDisplayMode, Paint, Point, Scene, Triangle, Vertex},
    state::ViewState,
};
use std::collections::BTreeMap;
use wgpu::{self as g};

/// How a scene is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Look {
    /// The view to measure with.
    #[default]
    Measuring,
    /// Metal in a lit room, for the eye.
    Realistic,
}

/// What an uncoloured part looks as if it were made of. A choice of the picture: a scan does not know it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Material {
    /// Linear, 0 to 1.
    pub base: [f32; 3],
    pub metal: f32,
    pub rough: f32,
    /// Normals averaged between triangles, in place of one for each.
    pub averaged: bool,
}
impl Material {
    /// Light grey metal, neither polished nor blasted.
    pub const METAL: Self = Self { base: [0.78, 0.785, 0.79], metal: 1., rough: 0.38, averaged: false };
}
impl Default for Material {
    fn default() -> Self {
        Self::METAL
    }
}

/// The directions that are asked for their light.
const ROWS: usize = 96;
const COLUMNS: usize = 2 * ROWS;
/// What a picture in the realistic look has to say, in the key or beside it. `compared` when it has the colours of
/// a comparison.
pub fn notes(material: &Material, compared: bool, contact: bool) -> Vec<String> {
    let mut out = vec!["Realistic view, material chosen"];
    if material.averaged {
        out.push("Smoother than the data: normals averaged");
    }
    if contact {
        out.push(SHADOW_WORDS);
    }
    if compared {
        out.push(UNLIT);
    }
    out.into_iter().map(str::to_owned).collect()
}

/// Said of the colours of a comparison.
pub const UNLIT: &str = "The colours are not lit";
pub const SHADOW_WORDS: &str = "Shadow below the part added";
/// Whether a shadow that is asked for under the parts can be there: not from below, not where a part is cut, not
/// over a transparent background and not under points, which keep no light off.
pub fn has_shadow(scene: &Scene, view: &ViewState, alpha: f64) -> bool {
    let c = &view.camera;
    let down = unit(sub(c.target_m, c.eye_m))[2] < -0.05;
    let solid = |m: &Mesh| !m.triangles.is_empty() && opacity(view, m.entity) > 0.;
    alpha >= 1. && view.clips.is_empty() && down && scene.meshes.iter().any(solid)
}
/// The least share of its light that is left of a triangle in a hollow.
fn share(hollows: Hollows, t: &Triangle) -> f32 {
    let code = t.colour.map(|x| (coded(x) * 255.).round() as u8);
    hollows.iter().find(|h| h.0 == code && matches!(t.paint, Paint::Flat | Paint::Below)).map_or(1., |h| h.1)
}
/// Whether any colour of the scene may be darker in a hollow.
pub fn has_hollows(scene: &Scene, hollows: Hollows) -> bool {
    scene.meshes.iter().flat_map(|m| &m.triangles).any(|t| share(hollows, t) < 1.)
}

/// Why the measuring look was drawn although the realistic one was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Instead {
    /// A part is seen through.
    Transparent,
    /// A solid is cut, and its cut is filled in the way of the measuring look.
    Cut,
    /// The card has no room for the sums or the triangles.
    Room,
}
impl Instead {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Transparent => "Measuring view: a part is transparent",
            Self::Cut => "Measuring view: a part is cut",
            Self::Room => "Measuring view: too large for this graphics card",
        }
    }
    /// What is known before anything is drawn.
    pub fn of(scene: &Scene, view: &ViewState) -> Option<Self> {
        let seen = |id| opacity(view, id);
        let all = scene.meshes.iter().map(|m| m.entity).chain(scene.points.iter().map(|p| p.0));
        if all.map(seen).any(|a| a > 0. && a < 1.) {
            return Some(Self::Transparent);
        }
        let cut = !view.clips.is_empty() && scene.meshes.iter().any(|m| m.cap_id.is_some() && seen(m.entity) > 0.);
        cut.then_some(Self::Cut)
    }
}

const WORDS: usize = 19;
/// Triangles of one chunk.
const CHUNK: usize = 1 << 19;

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct ChunkUniform {
    camera: Uniform,
    origin: [f32; 4],
}
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct Lamp {
    centre: [f32; 4],
    across: [f32; 4],
    along: [f32; 4],
}
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
struct FrameUniform {
    light: [f32; 4],
    lx: [f32; 4],
    ly: [f32; 4],
    lz: [f32; 4],
    shift: [f32; 4],
    base: [f32; 4],
    more: [f32; 4],
    back: [f32; 4],
    lamps: [Lamp; 4],
    diffuse: [[f32; 4]; 9],
}

struct Chunk {
    origin: Point,
    camera: g::Buffer,
    group: g::BindGroup,
    count: u32,
}
struct Kept {
    entity: fid_uuid::Uuid,
    points: bool,
    chunks: Vec<Chunk>,
}
struct Store {
    key: Key,
    hollows: Hollows,
    /// What catches the shadow under the parts.
    floor: Option<Chunk>,
    parts: Vec<Kept>,
    centre: Point,
    radius: f64,
    bytes: u64,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Key {
    Revision(u64),
    Content(Digest),
}
/// The colours of keys, and the least share of their light that is left where the sky is hidden.
pub type Hollows = &'static [([u8; 3], f32)];

/// Which meshes a store has: the parts, or the writing over the picture.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Of {
    Parts,
    Writing,
}

struct Room {
    size: [u32; 2],
    maps: [g::TextureView; 4],
    depth: g::TextureView,
    add: g::BindGroup,
    mean: g::BindGroup,
}
struct Pipes {
    /// For triangles and for points.
    light: [g::RenderPipeline; 2],
    ids: [g::RenderPipeline; 2],
    shadow: g::RenderPipeline,
    add: g::ComputePipeline,
    mean: g::RenderPipeline,
    chunk: g::BindGroupLayout,
    maps: g::BindGroupLayout,
    done: g::BindGroupLayout,
    frame: g::Buffer,
    lit: g::BindGroup,
    plain: g::BindGroup,
    shadow_map: g::TextureView,
    shadow_size: u32,
}

/// How far a picture in the realistic look is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// Light directions added up so far, and those of the finished picture.
    pub done: u32,
    pub of: u32,
    pub level: Level,
    /// Bytes of geometry sent to the card for this frame.
    pub sent: u64,
}
impl Progress {
    pub fn is_refining(&self) -> bool {
        self.done < self.of
    }
}
/// How much light a card gets to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Full,
    Middle,
    /// A software adapter, or one without compute raster.
    Low,
}
impl Level {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Middle => "middle",
            Self::Low => "low",
        }
    }
    fn of(tier: CapabilityTier, software: bool) -> Self {
        match tier {
            _ if software => Self::Low,
            CapabilityTier::T0 => Self::Full,
            CapabilityTier::T1 => Self::Middle,
            CapabilityTier::T2 | CapabilityTier::T3 => Self::Low,
        }
    }
    /// Directions of a finished picture. Many triangles get fewer on a slow card.
    fn frames(self, triangles: u64) -> u32 {
        match self {
            Self::Full => 256,
            Self::Middle => 128,
            Self::Low if triangles > 2_000_000 => 24,
            Self::Low => 96,
        }
    }
    fn shadow_px(self) -> u32 {
        if self == Self::Low {
            1024
        } else {
            2048
        }
    }
}

/// What stays on the card between frames.
#[derive(Default)]
pub(crate) struct Real {
    pipes: Option<Pipes>,
    parts: Option<Store>,
    writing: Option<Store>,
    room: Option<Room>,
    studio: Option<(bool, Studio)>,
    /// Whether this picture has a shadow under the parts: not from below, nor where a part is cut.
    has_floor: bool,
    /// The picture that the sums belong to, and the frames in them.
    picture: Option<(Vec<u8>, u32)>,
    /// What the card had no room for, so that it is not sent again for every frame.
    too_large: Option<(Key, Key, [u32; 2])>,
}

/// Runs `f`, and says it when the card has no memory left for what it makes.
fn on_card<T>(d: &g::Device, f: impl FnOnce() -> Result<T, HeadlessError>) -> Result<T, HeadlessError> {
    d.push_error_scope(g::ErrorFilter::Validation);
    d.push_error_scope(g::ErrorFilter::OutOfMemory);
    let made = f();
    let full = pollster::block_on(d.pop_error_scope());
    // What is made of something that had no memory is invalid too, which says nothing more.
    let invalid = pollster::block_on(d.pop_error_scope());
    match (full, invalid) {
        (Some(_), _) => Err(HeadlessError::MeshTooLarge),
        (None, Some(e)) => Err(HeadlessError::Gpu(e.to_string())),
        (None, None) => made,
    }
}

/// The directions of the light and what comes from everywhere on a surface.
struct Studio {
    lamps: [Lamp; 4],
    /// Directions with a share of the light each, all of the same weight, in the frame of the camera.
    grid: Vec<(Point, f64)>,
    diffuse: [[f32; 4]; 9],
}
/// A box of half width `half` with soft edges, as the shader has it.
fn soft_box(x: f64, half: f64, blur: f64) -> f64 {
    let step = |x: f64| 0.5 + 0.5 * (1.2 * x / blur).tanh();
    step(x + half) - step(x - half)
}
fn lamp(at: Point, up: Point, half: [f32; 2], light: f32) -> Lamp {
    let c = unit(at);
    let u = unit(cross(up, c));
    let v = cross(c, u);
    let f = |p: Point, w: f32| [p[0] as f32, p[1] as f32, p[2] as f32, w];
    Lamp { centre: f(c, light), across: f(u, half[0]), along: f(v, half[1]) }
}
impl Studio {
    fn new(even: bool) -> Self {
        // A wide soft lamp above on the left, a strip on the right, one behind, a low fill.
        let lamps = [
            lamp([-0.55, 0.75, 0.62], [0., 1., 0.], [0.75, 0.5], 4.0),
            lamp([1.0, 0.25, 0.35], [0., 1., 0.], [0.2, 0.9], 3.4),
            lamp([0.15, 0.75, -0.9], [0., 1., 0.], [1.1, 0.3], 3.0),
            lamp([-0.95, -0.1, 0.25], [0., 1., 0.], [0.2, 0.7], 1.4),
        ];
        let mut grid = Vec::with_capacity(ROWS * COLUMNS);
        let mut sum = 0.;
        let mut sh = [0f64; 9];
        let area = 4. * std::f64::consts::PI / (ROWS * COLUMNS) as f64;
        for i in 0..ROWS {
            let z = 1. - 2. * (i as f64 + 0.5) / ROWS as f64;
            let r = (1. - z * z).sqrt();
            for j in 0..COLUMNS {
                let a = std::f64::consts::PI * (j as f64 + 0.5) / ROWS as f64;
                let d = [r * a.cos(), z, r * a.sin()];
                let light = if even { 1. } else { shine(&lamps, d) };
                sum += light;
                grid.push((d, sum));
                let [x, y, z] = d;
                let basis = [1., y, z, x, x * y, y * z, 3. * z * z - 1., x * z, x * x - y * y];
                for (s, b) in sh.iter_mut().zip(basis) {
                    *s += light * b * area;
                }
            }
        }
        for (_, s) in &mut grid {
            *s /= sum;
        }
        // Light of 1 from everywhere gives 1: the bands of the cosine over pi, times the squares of the norms.
        let pi = std::f64::consts::PI;
        let norm = [
            1. / (4. * pi),
            3. / (4. * pi),
            3. / (4. * pi),
            3. / (4. * pi),
            15. / (4. * pi),
            15. / (4. * pi),
            5. / (16. * pi),
            15. / (4. * pi),
            15. / (16. * pi),
        ];
        let band = [1., 2. / 3., 2. / 3., 2. / 3., 0.25, 0.25, 0.25, 0.25, 0.25];
        let diffuse = std::array::from_fn(|i| {
            let v = (sh[i] * norm[i] * band[i]) as f32;
            [v * 0.985, v, v * 1.015, 0.]
        });
        Self { lamps, grid, diffuse }
    }
    /// Direction number `i`: each has the same share of all light, and any first ones are spread well.
    fn direction(&self, i: u32) -> Point {
        let part = |by: f64| (0.5 + f64::from(i) * by).fract();
        // A share of the light picks the row, another one the place in it.
        let (row, place) = (part(0.754_877_666_246_692_8), part(0.569_840_290_998_053_2));
        let last = |r: usize| self.grid.get((r + 1) * COLUMNS - 1).map_or(1., |g| g.1);
        let r = (0..ROWS).find(|r| last(*r) > row).unwrap_or(ROWS - 1);
        let from = if r == 0 { 0. } else { last(r - 1) };
        let share = from + place * (last(r) - from);
        let at = self.grid.partition_point(|(_, s)| *s < share).min(self.grid.len().saturating_sub(1));
        self.grid.get(at).map_or([0., 1., 0.], |(d, _)| *d)
    }
}
/// The light from a direction, as the shader has it for a perfect mirror.
fn shine(lamps: &[Lamp; 4], d: Point) -> f64 {
    let t = ((d[1] + 0.7) / 1.6).clamp(0., 1.);
    let mut sum = 0.08 + 0.54 * t * t * (3. - 2. * t);
    let along = |v: [f32; 4]| d[0] * f64::from(v[0]) + d[1] * f64::from(v[1]) + d[2] * f64::from(v[2]);
    for l in lamps {
        let w = along(l.centre);
        if w > 0.001 {
            let side = |v: [f32; 4]| soft_box(along(v) / w, f64::from(v[3]), 0.12);
            let t = (w / 0.2).min(1.);
            sum += f64::from(l.centre[3]) * side(l.across) * side(l.along) * t * t * (3. - 2. * t);
        }
    }
    sum
}

fn packed(n: Point) -> u32 {
    let sum = n.iter().map(|x| x.abs()).sum::<f64>();
    if sum == 0. {
        return 0;
    }
    let [mut x, mut y, z] = n.map(|v| v / sum);
    if z < 0. {
        let sign = |v: f64| if v >= 0. { 1. } else { -1. };
        (x, y) = ((1. - y.abs()) * sign(x), (1. - x.abs()) * sign(y));
    }
    let half = |v: f64| u32::from(((v.clamp(-1., 1.) * 32767.).round() as i16) as u16);
    half(x) | half(y) << 16
}

fn entry(binding: u32, stages: g::ShaderStages, ty: g::BindingType) -> g::BindGroupLayoutEntry {
    g::BindGroupLayoutEntry { binding, visibility: stages, ty, count: None }
}
fn buffer(ty: g::BufferBindingType) -> g::BindingType {
    g::BindingType::Buffer { ty, has_dynamic_offset: false, min_binding_size: None }
}
const MAP: g::TextureFormat = g::TextureFormat::Rgba16Float;

impl Pipes {
    fn new(d: &g::Device, colour: g::TextureFormat, shadow_size: u32) -> Self {
        let module = d.create_shader_module(g::ShaderModuleDescriptor {
            label: Some("realistic"),
            source: g::ShaderSource::Wgsl(include_str!("../../shaders/real.wgsl").into()),
        });
        let both = g::ShaderStages::VERTEX_FRAGMENT;
        let all = both | g::ShaderStages::COMPUTE;
        let read = buffer(g::BufferBindingType::Storage { read_only: true });
        let layout = |label, entries: &[_]| {
            d.create_bind_group_layout(&g::BindGroupLayoutDescriptor { label: Some(label), entries })
        };
        let uniform = buffer(g::BufferBindingType::Uniform);
        let chunk = layout("chunk", &[entry(0, both, uniform), entry(1, g::ShaderStages::VERTEX, read)]);
        let plain_layout = layout("frame", &[entry(0, all, uniform)]);
        let depth_texture = g::BindingType::Texture {
            sample_type: g::TextureSampleType::Depth,
            view_dimension: g::TextureViewDimension::D2,
            multisampled: false,
        };
        let lit_layout = layout(
            "lit frame",
            &[
                entry(0, all, uniform),
                entry(1, g::ShaderStages::FRAGMENT, depth_texture),
                entry(2, g::ShaderStages::FRAGMENT, g::BindingType::Sampler(g::SamplerBindingType::Comparison)),
            ],
        );
        let map = |i| {
            entry(
                i,
                g::ShaderStages::COMPUTE,
                g::BindingType::Texture {
                    sample_type: g::TextureSampleType::Float { filterable: false },
                    view_dimension: g::TextureViewDimension::D2,
                    multisampled: false,
                },
            )
        };
        let write = buffer(g::BufferBindingType::Storage { read_only: false });
        let writes = [24, 25, 26, 27].map(|i| entry(i, g::ShaderStages::COMPUTE, write));
        let maps = layout("maps", &[&[map(20), map(21), map(22), map(23)], &writes[..]].concat());
        let done = layout("sums", &[28, 29, 30, 31].map(|i| entry(i, g::ShaderStages::FRAGMENT, read)));
        let pipe_layout = |groups: &[&g::BindGroupLayout]| {
            d.create_pipeline_layout(&g::PipelineLayoutDescriptor {
                label: Some("realistic"),
                bind_group_layouts: groups,
                push_constant_ranges: &[],
            })
        };
        let draw = |label,
                    groups: &[&g::BindGroupLayout],
                    vs,
                    fs,
                    formats: &[g::TextureFormat],
                    depth: Option<g::CompareFunction>| {
            let targets: Vec<_> = formats
                .iter()
                .map(|f| Some(g::ColorTargetState { format: *f, blend: None, write_mask: g::ColorWrites::ALL }))
                .collect();
            d.create_render_pipeline(&g::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&pipe_layout(groups)),
                vertex: g::VertexState {
                    module: &module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                multisample: Default::default(),
                multiview: None,
                cache: None,
                depth_stencil: depth.map(|depth_compare| g::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: true,
                    depth_compare,
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                fragment: Some(g::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &targets,
                }),
            })
        };
        let greater = Some(g::CompareFunction::Greater);
        let formats = [MAP; 4];
        let light = [("vs", "fs"), ("vs_point", "fs_point")]
            .map(|(vs, fs)| draw("light", &[&chunk, &lit_layout], vs, fs, &formats, greater));
        let ids = [("vs_still", "ids"), ("vs_point_still", "ids_point")]
            .map(|(vs, fs)| draw("IDs", &[&chunk, &plain_layout], vs, fs, &[ID_FORMAT], greater));
        let shadow =
            draw("shadow", &[&chunk, &plain_layout], "vs_shadow", "fs_shadow", &[], Some(g::CompareFunction::Less));
        let mean = draw("mean", &[&done, &plain_layout], "vs_whole", "mean", &[colour], None);
        let add = d.create_compute_pipeline(&g::ComputePipelineDescriptor {
            label: Some("add"),
            layout: Some(&pipe_layout(&[&maps, &plain_layout])),
            module: &module,
            entry_point: Some("add"),
            compilation_options: Default::default(),
            cache: None,
        });
        let frame = d.create_buffer(&g::BufferDescriptor {
            label: Some("frame"),
            size: std::mem::size_of::<FrameUniform>() as u64,
            usage: g::BufferUsages::UNIFORM | g::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_map = texture(d, "shadow map", [shadow_size; 2], DEPTH_FORMAT);
        let sampler = d.create_sampler(&g::SamplerDescriptor {
            label: Some("shadow"),
            mag_filter: g::FilterMode::Linear,
            min_filter: g::FilterMode::Linear,
            compare: Some(g::CompareFunction::LessEqual),
            ..Default::default()
        });
        let lit = d.create_bind_group(&g::BindGroupDescriptor {
            label: Some("lit frame"),
            layout: &lit_layout,
            entries: &[
                g::BindGroupEntry { binding: 0, resource: frame.as_entire_binding() },
                g::BindGroupEntry { binding: 1, resource: g::BindingResource::TextureView(&shadow_map) },
                g::BindGroupEntry { binding: 2, resource: g::BindingResource::Sampler(&sampler) },
            ],
        });
        let plain = d.create_bind_group(&g::BindGroupDescriptor {
            label: Some("frame"),
            layout: &plain_layout,
            entries: &[g::BindGroupEntry { binding: 0, resource: frame.as_entire_binding() }],
        });
        Self { light, ids, shadow, add, mean, chunk, maps, done, frame, lit, plain, shadow_map, shadow_size }
    }
}
fn texture(d: &g::Device, label: &str, [width, height]: [u32; 2], format: g::TextureFormat) -> g::TextureView {
    d.create_texture(&g::TextureDescriptor {
        label: Some(label),
        size: g::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: g::TextureDimension::D2,
        format,
        usage: g::TextureUsages::RENDER_ATTACHMENT | g::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
    .create_view(&Default::default())
}
impl Room {
    fn new(d: &g::Device, pipes: &Pipes, size: [u32; 2]) -> Result<Self, HeadlessError> {
        let bytes = u64::from(size[0]) * u64::from(size[1]) * 16;
        if bytes > d.limits().max_buffer_size.min(d.limits().max_storage_buffer_binding_size.into()) {
            return Err(HeadlessError::SizeExceedsAdapterLimit);
        }
        on_card(d, || Ok(Self::fill(d, pipes, size, bytes)))
    }
    fn fill(d: &g::Device, pipes: &Pipes, size: [u32; 2], bytes: u64) -> Self {
        let maps = [(); 4].map(|()| texture(d, "light", size, MAP));
        let sums = [(); 4].map(|()| {
            d.create_buffer(&g::BufferDescriptor {
                label: Some("sums"),
                size: bytes,
                usage: g::BufferUsages::STORAGE,
                mapped_at_creation: false,
            })
        });
        let sums_from = |first: u32| {
            let entry = |(binding, b): (u32, &g::Buffer)| (binding, b.clone());
            (first..).zip(&sums).map(entry).collect::<Vec<_>>()
        };
        let bind = |label, layout, textures: &[g::TextureView], buffers: Vec<(u32, g::Buffer)>| {
            let mut entries: Vec<_> = (20..)
                .zip(textures)
                .map(|(binding, m)| g::BindGroupEntry { binding, resource: g::BindingResource::TextureView(m) })
                .collect();
            let buffers = buffers.iter();
            entries.extend(buffers.map(|(i, b)| g::BindGroupEntry { binding: *i, resource: b.as_entire_binding() }));
            d.create_bind_group(&g::BindGroupDescriptor { label: Some(label), layout, entries: &entries })
        };
        let add = bind("add", &pipes.maps, &maps, sums_from(24));
        let mean = bind("mean", &pipes.done, &[], sums_from(28));
        Self { size, maps, depth: texture(d, "depth", size, DEPTH_FORMAT), add, mean }
    }
}

/// The corners of a triangle as the measuring look has them, with its exaggeration.
fn drawn(mesh: &Mesh, v: Vertex, origin: Point) -> [f32; 3] {
    let p = sub(v.position, origin).map(|x| x as f32);
    let by = v.deviation_m as f32 * (f32::from(mesh.exaggeration) - 1.);
    std::array::from_fn(|k| p[k] + v.normal[k] as f32 * by)
}

/// Triangles or points near an origin.
struct Bin {
    origin: Point,
    words: Vec<u32>,
}
struct Packer<'a> {
    on: (&'a g::Device, &'a g::Queue),
    layout: &'a g::BindGroupLayout,
    chunks: Vec<Chunk>,
    /// What is not yet sent, by its place in space, and the bin that is being filled.
    bins: BTreeMap<Cell, Bin>,
    now: Cell,
    /// Words of one triangle or point, and its vertices.
    item: usize,
    corners: usize,
}
/// Size of a cell as a power of two in metres, and its place.
type Cell = (i32, [i64; 3]);
impl<'a> Packer<'a> {
    fn new(on: (&'a g::Device, &'a g::Queue), layout: &'a g::BindGroupLayout, item: usize, corners: usize) -> Self {
        Self { on, layout, chunks: vec![], bins: BTreeMap::new(), now: (0, [0; 3]), item, corners }
    }
    /// The bin for these points, and its origin. No point is much further from the origin than a metre, or than
    /// the size of its own triangle, because a short float has only so many digits.
    fn bin(&mut self, points: &[Point]) -> Result<&mut Bin, HeadlessError> {
        let first = points.first().copied().unwrap_or([0.; 3]);
        let far = |o: Point| points.iter().flat_map(|p| sub(*p, o)).fold(0f64, |a, x| a.max(x.abs()));
        if self.bins.get(&self.now).is_none_or(|b| far(b.origin) > 1.) {
            let level = far(first).max(1.).log2().ceil() as i32;
            let cell = f64::from(level).exp2();
            self.now = (level, first.map(|x| (x / cell).floor() as i64));
        }
        if self.bins.get(&self.now).is_some_and(|b| b.words.len() >= CHUNK * WORDS) {
            if let Some(full) = self.bins.remove(&self.now) {
                self.send(full)?;
            }
        }
        Ok(self.bins.entry(self.now).or_insert(Bin { origin: first, words: vec![] }))
    }
    fn flush(&mut self) -> Result<(), HeadlessError> {
        std::mem::take(&mut self.bins).into_values().try_for_each(|b| self.send(b))
    }
    fn send(&mut self, Bin { origin, words }: Bin) -> Result<(), HeadlessError> {
        if words.is_empty() {
            return Ok(());
        }
        let count = u32::try_from(words.len() / self.item * self.corners).map_err(|_| HeadlessError::MeshTooLarge)?;
        let (d, queue) = self.on;
        let (limits, size) = (d.limits(), words.len() as u64 * 4);
        if size > limits.max_buffer_size.min(limits.max_storage_buffer_binding_size.into()) {
            return Err(HeadlessError::MeshTooLarge);
        }
        let buffer = |label, size, usage| {
            let usage = usage | g::BufferUsages::COPY_DST;
            d.create_buffer(&g::BufferDescriptor { label: Some(label), size, usage, mapped_at_creation: false })
        };
        let chunk = on_card(d, || {
            let triangles = buffer("kept triangles", size, g::BufferUsages::STORAGE);
            let uniform = std::mem::size_of::<ChunkUniform>() as u64;
            let camera = buffer("chunk camera", uniform, g::BufferUsages::UNIFORM);
            let group = d.create_bind_group(&g::BindGroupDescriptor {
                label: Some("chunk"),
                layout: self.layout,
                entries: &[
                    g::BindGroupEntry { binding: 0, resource: camera.as_entire_binding() },
                    g::BindGroupEntry { binding: 1, resource: triangles.as_entire_binding() },
                ],
            });
            queue.write_buffer(&triangles, 0, bytemuck::cast_slice(&words));
            Ok(Chunk { origin, camera, group, count })
        })?;
        self.chunks.push(chunk);
        Ok(())
    }
}

const POINT_WORDS: usize = 9;
/// How much darker the background is at most in the shadow under a part.
const CONTACT: f32 = 0.6;
impl Store {
    fn new(
        on: (&g::Device, &g::Queue),
        pipes: &Pipes,
        (scene, over): (&Scene, usize),
        of: Of,
        key: Key,
        hollows: Hollows,
        edges: &mut EdgeCache,
    ) -> Result<Self, HeadlessError> {
        let layout = &pipes.chunk;
        let mut parts = Vec::with_capacity(scene.meshes.len());
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        let mut bytes = 0;
        for (place, mesh) in scene.meshes.iter().enumerate().filter(|(i, _)| (*i >= over) == (of == Of::Writing)) {
            let unlit = of == Of::Parts && mesh.triangles.iter().any(|t| !t.paint.is_lit());
            let features = if unlit && mesh.mode == MeshDisplayMode::ShadedEdges {
                edges.edges_at(place, mesh)?.features.as_slice()
            } else {
                &[]
            };
            if !(1..=500).contains(&mesh.exaggeration) {
                return Err(HeadlessError::InvalidGeometry);
            }
            let mut p = Packer::new(on, layout, WORDS, 3);
            for t in &mesh.triangles {
                finite(t.colour)?;
                let tri = mesh.triangle(t).ok_or(HeadlessError::InvalidGeometry)?;
                for v in &tri {
                    if v.normal.iter().chain([&v.deviation_m]).any(|x| !x.is_finite()) {
                        return Err(HeadlessError::NonFiniteVertex);
                    }
                    reach(&mut lo, &mut hi, v.position)?;
                }
                let Bin { origin, words } = p.bin(&tri.map(|v| v.position))?;
                for v in tri {
                    words.extend(drawn(mesh, v, *origin).map(f32::to_bits));
                }
                words.extend(tri.map(|v| packed(v.normal)));
                words.extend(t.colour.map(f32::to_bits));
                let mut mask = 0;
                for k in 0..3 {
                    let mut pair = [t.corners[(k + 1) % 3], t.corners[(k + 2) % 3]];
                    pair.sort_unstable();
                    mask |= u32::from(features.binary_search(&pair).is_ok()) << k;
                }
                // Bit 7: as it is, without lines.
                words.extend([t.id[0], t.id[1], mask | (t.paint as u32) << 3 | u32::from(of == Of::Writing) << 7]);
                words.push((1. - share(hollows, t)).to_bits());
            }
            p.flush()?;
            bytes += (mesh.triangles.len() * WORDS * 4) as u64;
            parts.push(Kept { entity: mesh.entity, points: false, chunks: p.chunks });
        }
        for (entity, sprites) in scene.points.iter().filter(|_| of == Of::Parts) {
            let mut p = Packer::new(on, layout, POINT_WORDS, 6);
            for s in sprites {
                finite(s.colour)?;
                reach(&mut lo, &mut hi, s.position)?;
                let Bin { origin, words } = p.bin(&[s.position])?;
                words.extend(sub(s.position, *origin).map(|x| (x as f32).to_bits()));
                words.extend(s.colour.map(f32::to_bits));
                words.extend([s.id[0], s.id[1], f32::from(s.size_px).to_bits()]);
            }
            p.flush()?;
            bytes += (sprites.len() * POINT_WORDS * 4) as u64;
            parts.push(Kept { entity: *entity, points: true, chunks: p.chunks });
        }
        let centre = std::array::from_fn(|k| if lo[k] <= hi[k] { (lo[k] + hi[k]) * 0.5 } else { 0. });
        let radius = dot(sub(hi, centre), sub(hi, centre)).sqrt();
        let radius = if radius.is_finite() && radius > 0. { radius * 1.001 } else { 1. };
        let floor = if of == Of::Parts && lo[2] <= hi[2] {
            // A square under the lowest place. Only the shadow on it is drawn.
            let (origin, r) = ([centre[0], centre[1], lo[2]], (radius * 2.3) as f32);
            let mut p = Packer::new(on, layout, WORDS, 3);
            let mut words = Vec::new();
            let at = [[-r, -r, 0.], [r, -r, 0.], [r, r, 0.], [-r, r, 0.]];
            for corners in [[0, 1, 2], [0, 2, 3]] {
                words.extend(corners.iter().flat_map(|c: &usize| at[*c]).map(f32::to_bits));
                words.extend([packed([0., 0., 1.]); 3]);
                words.extend([0; 5]);
                words.extend([256, CONTACT.to_bits()]);
            }
            p.send(Bin { origin, words })?;
            p.chunks.pop()
        } else {
            None
        };
        Ok(Self { key, hollows, parts, floor, centre, radius, bytes })
    }
}
fn finite(colour: [f32; 3]) -> Result<(), HeadlessError> {
    colour.iter().all(|x| x.is_finite()).then_some(()).ok_or(HeadlessError::InvalidGeometry)
}
/// Linear light as sRGB, 0 to 1.
fn coded(x: f32) -> f32 {
    if x <= 0.003_130_8 {
        x * 12.92
    } else {
        1.055 * x.powf(1. / 2.4) - 0.055
    }
}
fn reach(lo: &mut Point, hi: &mut Point, p: Point) -> Result<(), HeadlessError> {
    if p.iter().any(|x| !x.is_finite()) {
        return Err(HeadlessError::NonFiniteVertex);
    }
    for k in 0..3 {
        lo[k] = lo[k].min(p[k]);
        hi[k] = hi[k].max(p[k]);
    }
    Ok(())
}

pub(crate) struct Asked<'a> {
    pub scene: &'a Scene,
    /// The place of the first mesh that is writing over the picture.
    pub over: usize,
    pub writing: Key,
    pub view: &'a ViewState,
    pub key: Key,
    pub clear: wgpu::Color,
    pub material: Material,
    pub hollows: Hollows,
    /// A shadow on the background under the parts.
    pub contact: bool,
    /// Light of 1 from everywhere, for tests.
    pub even: bool,
    pub tier: CapabilityTier,
    pub software: bool,
}

impl Real {
    /// Lets the picture go. What is on the card of the scene stays there.
    pub fn forget(&mut self) {
        self.picture = None;
    }
    /// Lets everything go that belongs to a scene or a size. Nothing of a frame that failed is used again.
    pub fn clear(&mut self) {
        (self.parts, self.writing, self.room, self.picture) = (None, None, None, None);
    }
    /// Makes ready one more frame of the picture that is asked for.
    pub fn prepare(
        &mut self,
        on: (&g::Device, &g::Queue),
        targets: &FrameTargets,
        edges: &mut EdgeCache,
        asked: &Asked<'_>,
    ) -> Result<Progress, HeadlessError> {
        let what = (asked.key, asked.writing, [targets.width(), targets.height()]);
        if self.too_large == Some(what) {
            return Err(HeadlessError::MeshTooLarge);
        }
        let made = self.make_ready(on, targets, edges, asked);
        if made.is_err() {
            self.clear();
        }
        let is_full = matches!(made, Err(HeadlessError::MeshTooLarge | HeadlessError::SizeExceedsAdapterLimit));
        self.too_large = is_full.then_some(what);
        made
    }
    fn make_ready(
        &mut self,
        (d, queue): (&g::Device, &g::Queue),
        targets: &FrameTargets,
        edges: &mut EdgeCache,
        asked: &Asked<'_>,
    ) -> Result<Progress, HeadlessError> {
        let size = [targets.width(), targets.height()];
        let kept = self.parts.as_ref().is_some_and(|s| s.key == asked.key && s.hollows == asked.hollows);
        let triangles: u64 = asked.scene.meshes.iter().map(|m| m.triangles.len() as u64).sum();
        let level = Level::of(asked.tier, asked.software);
        let of = level.frames(triangles);
        if self.pipes.is_none() {
            self.pipes = Some(Pipes::new(d, targets.colour_format(), level.shadow_px()));
        }
        let Some(pipes) = &self.pipes else { return Err(HeadlessError::InvalidGeometry) };
        let mut sent = 0;
        let what = (asked.scene, asked.over);
        if !kept {
            self.parts = None;
            let store = Store::new((d, queue), pipes, what, Of::Parts, asked.key, asked.hollows, edges)?;
            sent += store.bytes;
            self.parts = Some(store);
        }
        let writing = asked.scene.meshes.get(asked.over..).filter(|w| !w.is_empty());
        let same = match (writing, &self.writing) {
            (None, None) => true,
            (Some(_), Some(s)) => s.key == asked.writing,
            _ => false,
        };
        if !same {
            self.writing = None;
            if writing.is_some() {
                let store = Store::new((d, queue), pipes, what, Of::Writing, asked.writing, &[], edges)?;
                sent += store.bytes;
                self.writing = Some(store);
            }
        }
        let kept = kept && same;
        if self.room.as_ref().is_none_or(|r| r.size != size) {
            self.room = None;
            self.room = Some(Room::new(d, pipes, size)?);
            self.picture = None;
        }
        if self.studio.as_ref().is_none_or(|(e, _)| *e != asked.even) {
            self.studio = Some((asked.even, Studio::new(asked.even)));
        }
        let (Some(store), Some((_, studio))) = (&self.parts, &self.studio) else {
            return Err(HeadlessError::InvalidGeometry);
        };
        let c = asked.clear;
        let mut picture = asked.view.digest().map_err(|_| HeadlessError::InvalidView)?.as_str().as_bytes().to_vec();
        for x in [c.r, c.g, c.b, c.a] {
            picture.extend(x.to_bits().to_le_bytes());
        }
        let m = asked.material;
        for x in m.base.into_iter().chain([
            m.metal,
            m.rough,
            f32::from(m.averaged),
            f32::from(asked.even),
            f32::from(asked.contact),
        ]) {
            picture.extend(x.to_bits().to_le_bytes());
        }
        let before = self.picture.take().filter(|(p, _)| kept && *p == picture).map_or(0, |(_, n)| n);
        if before >= of {
            self.picture = Some((picture, before));
            return Ok(Progress { done: before, of, level, sent });
        }
        let view = camera(asked.view, size, store.centre, false);
        if before == 0 {
            let both = [&self.parts, &self.writing].into_iter().flatten();
            for chunk in both.flat_map(|s| s.floor.iter().chain(s.parts.iter().flat_map(|m| &m.chunks))) {
                let o = sub(chunk.origin, store.centre).map(|x| x as f32);
                let u = ChunkUniform {
                    camera: camera(asked.view, size, chunk.origin, false),
                    origin: [o[0], o[1], o[2], 0.],
                };
                queue.write_buffer(&chunk.camera, 0, bytemuck::bytes_of(&u));
            }
        }
        let l = studio.direction(before);
        let axis = |v: [f32; 4]| [v[0], v[1], v[2]].map(f64::from);
        let (right, up, forward) = (axis(view.right), axis(view.up), axis(view.forward));
        let world: Point = std::array::from_fn(|k| right[k] * l[0] + up[k] * l[1] - forward[k] * l[2]);
        let helper = if world[2].abs() < 0.9 { [0., 0., 1.] } else { [1., 0., 0.] };
        let lx = unit(cross(helper, world));
        let ly = cross(world, lx);
        let by = |v: Point| [v[0] / store.radius, v[1] / store.radius, v[2] / store.radius, 0.].map(|x| x as f32);
        // The cones of all directions cover the lamps and the sky together, and each other a little.
        let cone = 1.6 / f64::from(of).sqrt() * store.radius;
        let wide = |v: Point| {
            let [x, y, z, _] = by(v);
            [x, y, z, (cone / store.radius) as f32]
        };
        // The first frame is not shifted; the others are spread over the pixel.
        let part = |i: u32, by: f64| (f64::from(i) * by).fract() as f32 - 0.5;
        let shift = if before == 0 {
            [0., 0.]
        } else {
            [part(before, 0.754_877_666_246_692_8), part(before, 0.569_840_290_998_053_2)]
        };
        let texel = 2. * store.radius / f64::from(pipes.shadow_size);
        let u = FrameUniform {
            light: [l[0] as f32, l[1] as f32, l[2] as f32, (before + 1) as f32],
            lx: by(lx),
            ly: wide(ly),
            lz: by(world),
            shift: [shift[0], shift[1], (1.5 * texel) as f32, f32::from(m.averaged)],
            base: [m.base[0], m.base[1], m.base[2], m.metal],
            back: [(c.r * c.a) as f32, (c.g * c.a) as f32, (c.b * c.a) as f32, c.a as f32],
            more: [m.rough, of as f32, f32::from(asked.even), size[0] as f32],
            lamps: studio.lamps,
            diffuse: studio.diffuse,
        };
        queue.write_buffer(&pipes.frame, 0, bytemuck::bytes_of(&u));
        self.has_floor = asked.contact && has_shadow(asked.scene, asked.view, c.a);
        self.picture = Some((picture, before + 1));
        Ok(Progress { done: before + 1, of, level, sent })
    }

    /// Draws the frame that was made ready.
    pub fn record(&self, ctx: &mut PassContext<'_>, view: &ViewState, clear: wgpu::Color) -> Result<(), String> {
        let (Some(pipes), Some(store), Some(room)) = (&self.pipes, &self.parts, &self.room) else {
            return Err("nothing was made ready".into());
        };
        let is_shown = |m: &&Kept| opacity(view, m.entity) > 0.;
        let parts: Vec<&Kept> = store.parts.iter().filter(is_shown).collect();
        let writing = self.writing.iter().flat_map(|s| &s.parts).filter(is_shown);
        let all: Vec<&Kept> = parts.iter().copied().chain(writing).collect();
        fn target(view: &g::TextureView, clear: g::Color) -> Option<g::RenderPassColorAttachment<'_>> {
            Some(g::RenderPassColorAttachment {
                view,
                resolve_target: None,
                depth_slice: None,
                ops: g::Operations { load: g::LoadOp::Clear(clear), store: g::StoreOp::Store },
            })
        }
        fn depth(view: &g::TextureView, clear: f32) -> Option<g::RenderPassDepthStencilAttachment<'_>> {
            Some(g::RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(g::Operations { load: g::LoadOp::Clear(clear), store: g::StoreOp::Store }),
                stencil_ops: None,
            })
        }
        let none = g::Color::TRANSPARENT;
        let plain = g::Color { r: clear.r * clear.a, g: clear.g * clear.a, b: clear.b * clear.a, a: 0. };
        let m = &room.maps;
        let light = [target(&m[0], none), target(&m[1], none), target(&m[2], plain), target(&m[3], none)];
        let ids = [target(ctx.targets.id_view(), none)];
        // Points have no surface that could take light or keep it off.
        let shadow = [Some(&pipes.shadow), None];
        let light_pipes = pipes.light.each_ref().map(Some);
        for (label, pipe, group, colours, depth, shown) in [
            ("shadow", shadow, &pipes.plain, &[][..], depth(&pipes.shadow_map, 1.), &parts),
            ("light", light_pipes, &pipes.lit, &light[..], depth(&room.depth, 0.), &all),
            ("IDs", pipes.ids.each_ref().map(Some), &pipes.plain, &ids[..], depth(ctx.targets.depth_view(), 0.), &all),
        ] {
            let mut rp = ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
                label: Some(label),
                color_attachments: colours,
                depth_stencil_attachment: depth,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            for (pipe, points) in pipe.into_iter().zip([false, true]) {
                let Some(pipe) = pipe else { continue };
                rp.set_pipeline(pipe);
                rp.set_bind_group(1, group, &[]);
                if let (true, false, Some(chunk)) = (label == "light" && self.has_floor, points, &store.floor) {
                    rp.set_bind_group(0, &chunk.group, &[]);
                    rp.draw(0..chunk.count, 0..1);
                }
                for chunk in shown.iter().filter(|m| m.points == points).flat_map(|m| &m.chunks) {
                    rp.set_bind_group(0, &chunk.group, &[]);
                    rp.draw(0..chunk.count, 0..1);
                }
            }
        }
        {
            let mut cp = ctx.encoder.begin_compute_pass(&Default::default());
            cp.set_pipeline(&pipes.add);
            cp.set_bind_group(0, &room.add, &[]);
            cp.set_bind_group(1, &pipes.plain, &[]);
            cp.dispatch_workgroups(room.size[0].div_ceil(8), room.size[1].div_ceil(8), 1);
        }
        let colours = [target(ctx.targets.colour_view(), clear)];
        let mut rp = ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
            label: Some("mean"),
            color_attachments: &colours,
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        rp.set_pipeline(&pipes.mean);
        rp.set_bind_group(0, &room.mean, &[]);
        rp.set_bind_group(1, &pipes.plain, &[]);
        rp.draw(0..3, 0..1);
        drop(rp);
        Ok(())
    }
}

/// The pass of one frame. The state goes in and comes back, because a pass belongs to the frame graph.
pub(crate) struct RealPass {
    pub real: std::rc::Rc<std::cell::RefCell<Real>>,
    pub view: ViewState,
    pub clear: wgpu::Color,
}
impl Pass for RealPass {
    fn record(&mut self, ctx: &mut PassContext<'_>) -> Result<(), String> {
        self.real.borrow().record(ctx, &self.view, self.clear)
    }
}
