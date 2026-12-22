//! The 3D view: one renderer, drawn again only when what it shows changes.
use crate::DesktopError;
use fid_render::frame::graph::{Backend, FrameGraph, FrameTargets, WgpuSource};
use fid_render::frame::tier::RenderInfo;
use fid_render::headless::{HeadlessError, Options, Renderer};
use fid_render::shade::oit::Quality;
use fid_render_oracle::raster;
use fid_shell::Rgb8;
use fid_view::draw::Scene;
use fid_view::state::ViewState;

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
    metrics: Metrics,
}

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
        Self { engine, drawn: None, image: None, metrics: Metrics::default() }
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
        let Engine::Gpu(renderer) = &mut self.engine else { return Ok(None) };
        let key = Key { revision, view: view.clone(), size, clear: clear.to_array() };
        if self.drawn.as_ref() != Some(&key) {
            let [r, g, b] = key.clear.map(linear);
            let opts = Options { quality: Quality::REPORT, read_ids: false, ..Options::default() };
            self.drawn = None;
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

    /// The frame as RGBA8 pixels, for an image file or a window without a GPU surface.
    pub fn pixels(
        &mut self,
        (scene, revision): (&Scene, u64),
        view: &ViewState,
        size: [u32; 2],
        clear: Rgb8,
    ) -> Result<&[u8], DesktopError> {
        let key = Key { revision, view: view.clone(), size, clear: clear.to_array() };
        if self.image.as_ref().is_none_or(|(k, _)| *k != key) {
            let rgba = match &mut self.engine {
                Engine::Gpu(renderer) => {
                    let [r, g, b] = key.clear.map(linear);
                    let opts = Options { quality: Quality::REPORT, read_ids: false, ..Options::default() };
                    self.drawn = None;
                    let image = renderer
                        .render_over(scene, view, size, opts, wgpu::Color { r, g, b, a: 1. })
                        .map_err(render)?;
                    self.metrics.readbacks += 1;
                    image.rgba.concat()
                }
                Engine::Cpu => {
                    let mut image = raster::render(scene, view, size, raster::Path::Mesh)
                        .map_err(|e| DesktopError::Render(format!("{e:?}")))?;
                    for (px, id) in image.rgba.iter_mut().zip(&image.ids) {
                        if *id == [0, 0] {
                            *px = [key.clear[0], key.clear[1], key.clear[2], 255];
                        }
                    }
                    image.rgba.concat()
                }
            };
            self.metrics.passes += 1;
            self.image = Some((key, rgba));
        }
        Ok(self.image.as_ref().map(|(_, rgba)| rgba.as_slice()).unwrap_or_default())
    }
}

fn render(e: HeadlessError) -> DesktopError {
    DesktopError::Render(format!("{e:?}"))
}
