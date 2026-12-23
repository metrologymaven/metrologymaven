//! Surface-free renderer. Every result is an illustration, never a measured value.
mod pass;
pub(crate) mod upload;
use crate::{
    frame::{graph::*, tier::CapabilityTier},
    prec,
    shade::{
        mesh::{EdgeCache, ShadeStats},
        oit::Quality,
    },
};
use fid_types::Digest;
use fid_view_state::{
    draw::{Id, Scene},
    state::ViewState,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeadlessError {
    NoAdapter,
    SizeExceedsAdapterLimit,
    TooSmall,
    TooManyPlanes,
    InvalidView,
    InvalidGeometry,
    DeviceLost,
    Readback(String),
    Gpu(String),
    NonFiniteVertex,
    MeshTooLarge,
}
impl From<GraphError> for HeadlessError {
    fn from(e: GraphError) -> Self {
        match e {
            GraphError::DeviceLost(_) => Self::DeviceLost,
            GraphError::NoAdapter { .. } => Self::NoAdapter,
            _ => Self::Gpu(e.to_string()),
        }
    }
}
impl From<prec::Error> for HeadlessError {
    fn from(e: prec::Error) -> Self {
        match e {
            prec::Error::NonFiniteVertex => Self::NonFiniteVertex,
            prec::Error::MeshTooLarge => Self::MeshTooLarge,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ImageManifest {
    pub scene_digest: Digest,
    pub view_digest: Digest,
    pub tier: CapabilityTier,
    pub adapter: String,
    pub width: u32,
    pub height: u32,
    pub image_sha256: Digest,
}
#[derive(Debug)]
pub struct OffscreenImage {
    pub rgba: Vec<[u8; 4]>,
    pub ids: Vec<Id>,
    pub manifest: ImageManifest,
    pub stats: ShadeStats,
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub force_software: bool,
    pub quality: Quality,
    pub read_ids: bool,
    /// For precision sensitivity tests only.
    pub absolute_f32_control: bool,
    /// Linear RGBA where nothing is drawn by [`Renderer::render`].
    pub background: [f64; 4],
}
impl Default for Options {
    fn default() -> Self {
        Self {
            force_software: false,
            quality: Quality::REPORT,
            read_ids: true,
            absolute_f32_control: false,
            background: [0., 0., 0., 1.],
        }
    }
}

fn validate_size([w, h]: [u32; 2], limit: u32) -> Result<(), HeadlessError> {
    if w.max(h) > limit.min(8192) {
        return Err(HeadlessError::SizeExceedsAdapterLimit);
    }
    if w.min(h) < 16 {
        return Err(HeadlessError::TooSmall);
    }
    Ok(())
}

pub struct Renderer {
    pub(crate) graph: FrameGraph,
    edge_cache: EdgeCache,
    targets: Option<FrameTargets>,
    pub(crate) tier: CapabilityTier,
}
impl Renderer {
    pub fn new(software: bool) -> Result<Self, HeadlessError> {
        Self::on(&WgpuSource::new(), software)
    }
    /// A renderer on an adapter of `source`. A window host keeps the source, because a surface
    /// must come from the instance of the device that presents to it.
    pub fn on(source: &WgpuSource, software: bool) -> Result<Self, HeadlessError> {
        let order: &[Backend] = if software {
            &[Backend::Software]
        } else {
            &[Backend::Dx12, Backend::Vulkan, Backend::Metal, Backend::Software]
        };
        let graph = FrameGraph::create(source, order, None)?;
        let tier = graph.capability_tier();
        Ok(Self { graph, edge_cache: EdgeCache::default(), targets: None, tier })
    }
    /// The device, queue and adapter the renderer draws with.
    pub fn graph(&self) -> &FrameGraph {
        &self.graph
    }
    /// The targets of the last [`Renderer::draw`], to sample on the same device.
    pub fn targets(&self) -> Option<&FrameTargets> {
        self.targets.as_ref()
    }
    /// Numbers the scene of the next calls, so that an unchanged scene is not read again to find its
    /// edges. The caller gives another number whenever the scene changes; `None` reads every scene.
    pub fn follow_scene(&mut self, revision: Option<u64>) {
        self.edge_cache.follow(revision);
    }
    /// Draws into the targets, over `clear`, and reads nothing back.
    pub fn draw(
        &mut self,
        scene: &Scene,
        view: &ViewState,
        size: [u32; 2],
        opts: Options,
        clear: wgpu::Color,
    ) -> Result<ShadeStats, HeadlessError> {
        let [width, height] = size;
        validate_size(size, self.graph.device().limits().max_texture_dimension_2d)?;
        if opts.force_software && self.graph.backend() != Backend::Software {
            return Err(HeadlessError::NoAdapter);
        }
        if view.clips.len() > 8 {
            return Err(HeadlessError::TooManyPlanes);
        }
        let draw = upload::prepare(scene, view, size, opts, &mut self.edge_cache)?;
        let mut stats = draw.stats;
        let visibility = pass::culling::Visibility::default();
        if self.targets.as_ref().is_none_or(|t| [t.width(), t.height()] != size) {
            self.targets = Some(FrameTargets::new_srgb(&self.graph, width, height)?);
        }
        let targets = self.targets.as_ref().ok_or(HeadlessError::InvalidGeometry)?;
        let quality = opts
            .quality
            .select(
                self.tier,
                u64::from(width) * u64::from(height),
                self.graph.device().limits().max_storage_buffer_binding_size.into(),
            )
            .ok_or(HeadlessError::InvalidView)?;
        self.graph.reset_passes();
        self.graph.register(PassDecl {
            id: PassId("surface"),
            order: 10,
            inputs: vec![],
            outputs: FRAME_TARGETS.to_vec(),
            run: Box::new(pass::Surface { draw, quality, tier: self.tier, visibility: visibility.clone() }),
        })?;
        let submitted = self.graph.render(targets, clear);
        // The packed vertex arrays belong to this frame only. Keep no CPU
        // duplicate when the next frame repacks a large scene.
        self.graph.reset_passes();
        submitted?;
        for (hits, counts) in visibility.borrow().iter() {
            for (id, count) in self.graph.visible_ids(hits)?.iter().zip(counts) {
                if *id == 0 {
                    stats.meshlets_culled += 1;
                    stats.tri_displayed = stats.tri_displayed.saturating_sub(u64::from(*count));
                }
            }
        }
        self.graph.set_displayed_triangles(stats.tri_displayed);
        Ok(stats)
    }

    pub fn render(
        &mut self,
        scene: &Scene,
        view: &ViewState,
        size: [u32; 2],
        opts: Options,
    ) -> Result<OffscreenImage, HeadlessError> {
        let [r, g, b, a] = opts.background;
        self.render_over(scene, view, size, opts, wgpu::Color { r, g, b, a })
    }
    /// [`Renderer::render`] over `clear` (linear RGB) in place of the background of `opts`.
    pub fn render_over(
        &mut self,
        scene: &Scene,
        view: &ViewState,
        size: [u32; 2],
        opts: Options,
        clear: wgpu::Color,
    ) -> Result<OffscreenImage, HeadlessError> {
        let [width, height] = size;
        let view_digest = view.digest().map_err(|_| HeadlessError::InvalidView)?;
        let stats = self.draw(scene, view, size, opts, clear)?;
        let targets = self.targets.as_ref().ok_or(HeadlessError::InvalidGeometry)?;
        let mut rgba = Vec::new();
        let mut ids = Vec::new();
        // Keep every staging allocation below both the graph and adapter limits.
        let stripe = (MAX_READBACK_PIXELS / u64::from(width))
            .min(self.graph.device().limits().max_buffer_size / u64::from(width * 8 + 255)) as u32;
        if stripe == 0 {
            return Err(HeadlessError::SizeExceedsAdapterLimit);
        }
        for y in (0..height).step_by(stripe as usize) {
            let rect = Rect { x: 0, y, width, height: stripe.min(height - y) };
            rgba.extend(self.graph.read_colour(targets, rect)?);
            if opts.read_ids {
                ids.extend(self.graph.read_id(targets, rect)?);
            }
        }
        let image_sha256 = Digest::from_bytes(fid_canon::digest_bytes(bytemuck::cast_slice(&rgba)).0);
        let manifest = ImageManifest {
            scene_digest: scene.digest(),
            view_digest,
            tier: self.tier,
            adapter: format!("{} / {}", self.graph.backend().as_str(), self.graph.adapter_info().name),
            width,
            height,
            image_sha256,
        };
        Ok(OffscreenImage { rgba, ids, manifest, stats })
    }
}
pub fn render_offscreen(
    scene: &Scene,
    view: &ViewState,
    size: [u32; 2],
    opts: Options,
) -> Result<OffscreenImage, HeadlessError> {
    validate_size(size, 8192)?;
    Renderer::new(opts.force_software)?.render(scene, view, size, opts)
}

/// Resolve projection IDs against the CPU-side geometry supplied for each
/// entity. Cap IDs are taken from the live ClipCap derivation, never labels.
pub fn project_scene(graph: &crate::scene::proj::SceneGraph, source: &Scene) -> Result<Scene, HeadlessError> {
    use crate::scene::idtab::{DerivedId, Identity, ViewOp};
    let mut out = source.clone();
    for mesh in &mut out.meshes {
        let primary =
            graph.ids().render_id_of(Identity::Entity(mesh.entity)).ok_or(HeadlessError::InvalidGeometry)?.get();
        for t in &mut mesh.triangles {
            t.id[0] = primary;
        }
        if mesh.cap_id.is_some() {
            mesh.cap_id = graph
                .ids()
                .render_id_of(Identity::Derived(DerivedId { source: mesh.entity, op: ViewOp::ClipCap }))
                .map(|id| id.get());
        }
    }
    for (entity, sprites) in &mut out.points {
        let id = graph.ids().render_id_of(Identity::Entity(*entity)).ok_or(HeadlessError::InvalidGeometry)?.get();
        for sprite in sprites {
            sprite.id[0] = id;
        }
    }
    Ok(out)
}

pub fn render_projected(
    graph: &crate::scene::proj::SceneGraph,
    source: &Scene,
    view: &ViewState,
    size: [u32; 2],
    opts: Options,
) -> Result<OffscreenImage, HeadlessError> {
    let draw = project_scene(graph, source)?;
    let mut image = render_offscreen(&draw, view, size, opts)?;
    image.manifest.scene_digest = graph.digest().map_err(|_| HeadlessError::InvalidGeometry)?;
    Ok(image)
}
