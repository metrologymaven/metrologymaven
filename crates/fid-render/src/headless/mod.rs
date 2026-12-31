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

/// Lightweight metadata returned by [`Renderer::render_live_into`] for interactive viewport loops.
#[derive(Debug, Clone)]
pub struct LiveRenderMeta {
    pub image_sha256: Digest,
    pub stats: ShadeStats,
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub force_software: bool,
    pub quality: Quality,
    pub read_ids: bool,
    /// For precision sensitivity tests only.
    pub absolute_f32_control: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self { force_software: false, quality: Quality::REPORT, read_ids: true, absolute_f32_control: false }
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
    // Drop GPU buffers/textures/pipelines strictly before `graph` (`wgpu::Device` / `wgpu::Queue`).
    edge_cache: EdgeCache,
    pub(crate) targets: Option<FrameTargets>,
    colour_readback_cache: Option<(u64, wgpu::Buffer)>,
    pass_cache: std::rc::Rc<std::cell::RefCell<pass::PassCache>>,
    pub(crate) point_cache: std::rc::Rc<std::cell::RefCell<crate::lod::raster::gpu::PointPassCache>>,
    pub(crate) graph: FrameGraph,
    pub(crate) tier: CapabilityTier,
}
impl Renderer {
    pub fn new(software: bool) -> Result<Self, HeadlessError> {
        let order: &[Backend] = if software {
            &[Backend::Software]
        } else {
            &[Backend::Dx12, Backend::Vulkan, Backend::Metal, Backend::Software]
        };
        let graph = FrameGraph::create(&WgpuSource::new(), order, None)?;
        let tier = graph.capability_tier();
        Ok(Self {
            graph,
            edge_cache: EdgeCache::default(),
            targets: None,
            colour_readback_cache: None,
            pass_cache: std::rc::Rc::new(std::cell::RefCell::new(pass::PassCache::default())),
            point_cache: std::rc::Rc::new(std::cell::RefCell::new(crate::lod::raster::gpu::PointPassCache::default())),
            tier,
        })
    }

    /// The selected graphics backend for this renderer.
    pub fn backend(&self) -> Backend {
        self.graph.backend()
    }

    /// The live `wgpu::AdapterInfo` for the selected adapter.
    pub fn adapter_info(&self) -> &wgpu::AdapterInfo {
        self.graph.adapter_info()
    }

    /// The classified capability tier for this renderer.
    pub fn capability_tier(&self) -> CapabilityTier {
        self.tier
    }

    /// The classified `RenderProfile` (tier, backend, adapter, driver, raster paths).
    pub fn render_profile(&self) -> &crate::frame::tier::RenderProfile {
        self.graph.render_profile()
    }

    /// Active frame-time and GPU memory budgets for this renderer.
    pub fn budgets(&self) -> crate::frame::tier::RenderBudgets {
        self.graph.budgets()
    }

    /// Primitive counts recorded by the last successfully presented frame.
    pub fn last_frame_stats(&self) -> crate::frame::tier::FrameStats {
        self.graph.last_frame_stats()
    }

    pub fn render(
        &mut self,
        scene: &Scene,
        view: &ViewState,
        size: [u32; 2],
        opts: Options,
    ) -> Result<OffscreenImage, HeadlessError> {
        self.render_with_effects(scene, view, size, opts, crate::shade::pbr::RenderEffects::default())
    }

    /// Interactive presentation render reusing persistent GPU targets, staging readback buffer,
    /// and caller-owned `dst_rgba` capacity. When `compute_digest` is `false`, skips SHA-256 hashing
    /// of millions of pixels and returns `Digest::TOMBSTONE` for interactive 60-120 FPS orbit loops.
    #[allow(clippy::too_many_arguments)]
    pub fn render_live_into(
        &mut self,
        scene: &Scene,
        view: &ViewState,
        size: [u32; 2],
        opts: Options,
        effects: crate::shade::pbr::RenderEffects,
        compute_digest: bool,
        dst_rgba: &mut Vec<[u8; 4]>,
    ) -> Result<LiveRenderMeta, HeadlessError> {
        let [width, height] = size;
        validate_size(size, self.graph.device().limits().max_texture_dimension_2d)?;
        if opts.force_software && self.graph.backend() != Backend::Software {
            return Err(HeadlessError::NoAdapter);
        }
        if view.clips.len() > 8 {
            return Err(HeadlessError::TooManyPlanes);
        }
        if !effects.ssao.is_valid() {
            return Err(HeadlessError::InvalidView);
        }
        let draw = upload::prepare(scene, view, size, opts, effects.studio_ggx, &mut self.edge_cache)?;
        let mut stats = draw.stats;
        let pts_displayed = draw.points;
        let pts_total = draw.points_total;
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
            run: Box::new(pass::Surface {
                draw,
                wgpu_backend: self.graph.adapter_info().backend,
                quality,
                tier: self.tier,
                visibility: visibility.clone(),
                cache: std::rc::Rc::clone(&self.pass_cache),
                ssao: effects.ssao,
            }),
        })?;
        let submitted = self.graph.render(targets, wgpu::Color::BLACK);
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
        self.graph.set_point_counts(pts_displayed, pts_total);
        dst_rgba.clear();
        let stripe = (MAX_READBACK_PIXELS / u64::from(width))
            .min(self.graph.device().limits().max_buffer_size / u64::from(width * 8 + 255)) as u32;
        if stripe == 0 {
            return Err(HeadlessError::SizeExceedsAdapterLimit);
        }
        for y in (0..height).step_by(stripe as usize) {
            let rect = Rect { x: 0, y, width, height: stripe.min(height - y) };
            self.graph.read_colour_into(targets, rect, &mut self.colour_readback_cache, dst_rgba)?;
        }
        let image_sha256 = if compute_digest {
            Digest::from_bytes(fid_canon::digest_bytes(bytemuck::cast_slice(dst_rgba)).0)
        } else {
            Digest::TOMBSTONE
        };
        Ok(LiveRenderMeta { image_sha256, stats })
    }

    pub fn render_with_effects(
        &mut self,
        scene: &Scene,
        view: &ViewState,
        size: [u32; 2],
        opts: Options,
        effects: crate::shade::pbr::RenderEffects,
    ) -> Result<OffscreenImage, HeadlessError> {
        let [width, height] = size;
        validate_size(size, self.graph.device().limits().max_texture_dimension_2d)?;
        if opts.force_software && self.graph.backend() != Backend::Software {
            return Err(HeadlessError::NoAdapter);
        }
        if view.clips.len() > 8 {
            return Err(HeadlessError::TooManyPlanes);
        }
        if !effects.ssao.is_valid() {
            return Err(HeadlessError::InvalidView);
        }
        let view_digest = view.digest().map_err(|_| HeadlessError::InvalidView)?;
        let draw = upload::prepare(scene, view, size, opts, effects.studio_ggx, &mut self.edge_cache)?;
        let mut stats = draw.stats;
        let pts_displayed = draw.points;
        let pts_total = draw.points_total;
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
            run: Box::new(pass::Surface {
                draw,
                wgpu_backend: self.graph.adapter_info().backend,
                quality,
                tier: self.tier,
                visibility: visibility.clone(),
                cache: std::rc::Rc::clone(&self.pass_cache),
                ssao: effects.ssao,
            }),
        })?;
        let submitted = self.graph.render(targets, wgpu::Color::BLACK);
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
        self.graph.set_point_counts(pts_displayed, pts_total);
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
            self.graph.read_colour_into(targets, rect, &mut self.colour_readback_cache, &mut rgba)?;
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

pub fn render_offscreen_with_effects(
    scene: &Scene,
    view: &ViewState,
    size: [u32; 2],
    opts: Options,
    effects: crate::shade::pbr::RenderEffects,
) -> Result<OffscreenImage, HeadlessError> {
    validate_size(size, 8192)?;
    Renderer::new(opts.force_software)?.render_with_effects(scene, view, size, opts, effects)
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
