//! The 3D view: one renderer, drawn again only when what it shows changes.
use crate::DesktopError;
use fid_render::frame::graph::{Backend, FrameGraph, FrameTargets, Rect as Pixels, WgpuSource};
use fid_render::frame::tier::RenderInfo;
use fid_render::headless::{HeadlessError, Options, Renderer};
use fid_render::shade::oit::Quality;
use fid_render::shade::real::{Instead, Look};
use fid_render_oracle::raster;
use fid_shell::Rgb8;
use fid_view::draw::{Id, Scene};
use fid_view::state::ViewState;
use std::time::Duration;

/// How far from the pointer a click still finds an element, in physical pixels.
pub const PICK_REACH: u32 = 3;

/// How often the view was drawn and read back.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Metrics {
    pub passes: u64,
    /// Copies of a frame from the GPU to the CPU.
    pub readbacks: u64,
}

/// What a frame was drawn from. The scene is known by its revision number.
#[derive(Debug, Clone, PartialEq)]
struct Key {
    revision: u64,
    view: ViewState,
    size: [u32; 2],
    clear: [u8; 3],
    look: Look,
}

enum Engine {
    Gpu(Box<Renderer>),
    Cpu,
}

/// Draws scenes into an image or into a texture of the window's device.
pub struct View3d {
    engine: Engine,
    drawn: Option<Key>,
    image: Option<(Key, Vec<u8>)>,
    /// The IDs of the last image, where the CPU drew it.
    ids: Option<(Key, Vec<Id>)>,
    metrics: Metrics,
    /// How long the last picture took.
    took: Duration,
    /// [`crate::Session::content`] of the last picture.
    content: Option<u64>,
    look: Look,
}

/// What takes longer than this is felt as a wait.
const FELT: Duration = Duration::from_millis(80);

impl std::fmt::Debug for View3d {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("View3d").field("adapter", &self.adapter()).field("metrics", &self.metrics).finish()
    }
}

fn linear(c: u8) -> f64 {
    let x = f64::from(c) / 255.;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

impl View3d {
    /// The best adapter of `source`, a software one included, or the CPU where there is none.
    pub fn new(source: &WgpuSource) -> Self {
        let gpu = Renderer::on(source, false).ok().map(Box::new);
        Self::with(gpu.map_or(Engine::Cpu, Engine::Gpu))
    }
    /// The CPU rasterizer, whatever adapters there are.
    pub fn cpu() -> Self {
        Self::with(Engine::Cpu)
    }
    fn with(engine: Engine) -> Self {
        Self {
            engine,
            drawn: None,
            image: None,
            ids: None,
            metrics: Metrics::default(),
            took: Duration::ZERO,
            content: None,
            look: Look::Measuring,
        }
    }

    /// How the next pictures look (D-135). The CPU knows only the measuring look.
    pub fn set_look(&mut self, look: Look) {
        self.look = if self.is_cpu() { Look::Measuring } else { look };
    }
    /// Whether the last picture gets better when it is drawn again: the realistic look adds up light.
    pub fn is_refining(&self) -> bool {
        match &self.engine {
            Engine::Gpu(r) => self.drawn.is_some() && r.progress().is_some_and(|p| p.is_refining()),
            Engine::Cpu => false,
        }
    }
    /// Why the last picture has the measuring look although the realistic one was asked for.
    pub fn instead(&self) -> Option<Instead> {
        match &self.engine {
            Engine::Gpu(r) if self.look == Look::Realistic => r.instead(),
            _ => None,
        }
    }
    /// Whether a frame of the realistic look takes so long that turning the part would feel slow.
    pub fn is_look_slow(&self) -> bool {
        match &self.engine {
            Engine::Gpu(r) => r.pace().is_some_and(|p| p > FELT),
            Engine::Cpu => false,
        }
    }
    fn options(&self) -> Options {
        Options {
            quality: Quality::REPORT,
            read_ids: false,
            look: self.look,
            hollows: fid_overlay::cmap::hollow::HOLLOWS,
            ..Options::default()
        }
    }

    /// Notes how long it took from the start of a picture to its end, which on the GPU only the caller
    /// sees.
    pub fn note(&mut self, took: Duration) {
        self.took = took;
    }
    /// Notes what the last picture shows.
    pub fn shows(&mut self, content: u64) {
        self.content = Some(content);
    }
    /// Whether the panels should not wait for the next picture: it is another one than the last, that
    /// took long, and it shows the same elements in the same size, so that nothing beside it is wrong.
    pub fn can_follow(&self, session: &crate::Session, view: &ViewState, size: [u32; 2], clear: Rgb8) -> bool {
        let last = if self.is_cpu() { self.image.as_ref().map(|(key, _)| key) } else { self.drawn.as_ref() };
        last.is_some_and(|k| {
            let same = self.content == Some(session.content()) && k.size == size && k.clear == clear.to_array();
            same && (k.view != *view || k.revision != session.scene().1) && self.took > FELT
        })
    }
    /// Whether the last picture was taken by the camera of a view: what lies over it is then in its place.
    pub fn is_seen_by(&self, view: &ViewState) -> bool {
        let last = if self.is_cpu() { self.image.as_ref().map(|(key, _)| key) } else { self.drawn.as_ref() };
        last.is_some_and(|k| k.view.camera == view.camera)
    }
    /// The last picture as it is.
    pub fn last_pixels(&self) -> &[u8] {
        self.image.as_ref().map(|(_, rgba)| rgba.as_slice()).unwrap_or_default()
    }

    pub fn metrics(&self) -> Metrics {
        self.metrics
    }
    pub fn is_cpu(&self) -> bool {
        matches!(self.engine, Engine::Cpu)
    }
    /// The backend and the adapter, or `cpu`.
    pub fn adapter(&self) -> String {
        match self.graph() {
            Some(g) => format!("{} / {}", g.backend().as_str(), g.adapter_info().name),
            None => "cpu".into(),
        }
    }
    /// Whether the adapter is itself a program on the CPU.
    pub fn is_software_adapter(&self) -> bool {
        self.graph().is_some_and(|g| g.backend() == Backend::Software)
    }
    pub fn graph(&self) -> Option<&FrameGraph> {
        match &self.engine {
            Engine::Gpu(r) => Some(r.graph()),
            Engine::Cpu => None,
        }
    }
    pub fn render_info(&self) -> Option<RenderInfo> {
        self.graph().map(FrameGraph::render_info)
    }

    /// Draws into a texture, unless it already holds this frame, and copies nothing to the CPU.
    /// `None` when the view is drawn on the CPU.
    pub fn texture(
        &mut self,
        (scene, revision): (&Scene, u64),
        view: &ViewState,
        size: [u32; 2],
        clear: Rgb8,
    ) -> Result<Option<&FrameTargets>, DesktopError> {
        let (opts, refines) = (self.options(), self.is_refining());
        let key = Key { revision, view: view.clone(), size, clear: clear.to_array(), look: self.look };
        let Engine::Gpu(renderer) = &mut self.engine else { return Ok(None) };
        if refines || self.drawn.as_ref() != Some(&key) {
            let [r, g, b] = key.clear.map(linear);
            self.drawn = None;
            renderer.follow_scene(Some(revision));
            renderer.draw(scene, view, size, opts, wgpu::Color { r, g, b, a: 1. }).map_err(render)?;
            self.metrics.passes += 1;
            self.drawn = Some(key);
        }
        Ok(renderer.targets())
    }

    /// The texture of the last [`View3d::texture`], while it still holds that frame.
    pub fn targets(&self) -> Option<&FrameTargets> {
        match &self.engine {
            Engine::Gpu(r) if self.drawn.is_some() => r.targets(),
            _ => None,
        }
    }

    /// The render ID nearest to a pixel of the frame, at most [`PICK_REACH`] pixels away, or `None`
    /// over the background. It reads a few pixels of the ID target back, only when asked.
    pub fn pick(
        &mut self,
        scene: (&Scene, u64),
        view: &ViewState,
        size: [u32; 2],
        clear: Rgb8,
        at: [u32; 2],
    ) -> Result<Option<Id>, DesktopError> {
        let [x, y] = at;
        if x >= size[0] || y >= size[1] {
            return Ok(None);
        }
        let from = at.map(|v| v.saturating_sub(PICK_REACH));
        let to = [0, 1].map(|k: usize| (at[k] + PICK_REACH).min(size[k] - 1));
        let [w, h] = [to[0] - from[0] + 1, to[1] - from[1] + 1];
        let near: Vec<Id> = if self.is_cpu() {
            self.pixels(scene, view, size, clear)?;
            let ids = self.ids.as_ref().map(|(_, ids)| ids.as_slice()).unwrap_or_default();
            let row = |r: u32| (r as usize * size[0] as usize + from[0] as usize, w as usize);
            (from[1]..=to[1])
                .map(row)
                .flat_map(|(start, n)| ids.get(start..start + n).unwrap_or_default().iter().copied())
                .collect()
        } else {
            self.texture(scene, view, size, clear)?;
            let Some((graph, targets)) = self.graph().zip(self.targets()) else { return Ok(None) };
            let rect = Pixels { x: from[0], y: from[1], width: w, height: h };
            graph.read_id(targets, rect).map_err(|e| DesktopError::Render(format!("{e:?}")))?
        };
        let away = |i: usize| {
            let i = i as u32;
            (from[0] + i % w).abs_diff(x).pow(2) + (from[1] + i / w).abs_diff(y).pow(2)
        };
        let hit = near.iter().enumerate().filter(|(_, id)| id[0] != 0).min_by_key(|(i, _)| away(*i));
        Ok(hit.map(|(_, id)| *id))
    }

    /// The frame as RGBA8 pixels, for an image file or a window without a GPU surface.
    pub fn pixels(
        &mut self,
        (scene, revision): (&Scene, u64),
        view: &ViewState,
        size: [u32; 2],
        clear: Rgb8,
    ) -> Result<&[u8], DesktopError> {
        let opts = self.options();
        let key = Key { revision, view: view.clone(), size, clear: clear.to_array(), look: self.look };
        if self.image.as_ref().is_none_or(|(k, _)| *k != key) {
            let started = std::time::Instant::now();
            let rgba = match &mut self.engine {
                Engine::Gpu(renderer) => {
                    let [r, g, b] = key.clear.map(linear);
                    self.drawn = None;
                    renderer.follow_scene(Some(revision));
                    let image = renderer
                        .render_over(scene, view, size, opts, wgpu::Color { r, g, b, a: 1. })
                        .map_err(render)?;
                    self.metrics.readbacks += 1;
                    image.rgba.concat()
                }
                Engine::Cpu => {
                    let image = raster::render_over(scene, view, size, raster::Path::Mesh, key.clear)
                        .map_err(|e| DesktopError::Scene(format!("{e:?}")))?;
                    self.ids = Some((key.clone(), image.ids));
                    image.rgba.concat()
                }
            };
            self.metrics.passes += 1;
            self.took = started.elapsed();
            self.image = Some((key, rgba));
        }
        Ok(self.image.as_ref().map(|(_, rgba)| rgba.as_slice()).unwrap_or_default())
    }
}

fn render(e: HeadlessError) -> DesktopError {
    let why = format!("{e:?}");
    match e {
        HeadlessError::MeshTooLarge | HeadlessError::InvalidGeometry | HeadlessError::NonFiniteVertex => {
            DesktopError::Scene(why)
        }
        _ => DesktopError::Render(why),
    }
}
