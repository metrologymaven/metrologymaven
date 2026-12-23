//! Puts frames into an OS window: on the GPU with the device that drew the 3D view, or from
//! pixels on the CPU (REQ-VIZ.SHELL.DOCK.WINDOW-004, -005).
use crate::paint::{Frame, Rect};
use crate::still::Still;
use crate::view3d::View3d;
use crate::DesktopError;
use fid_render::frame::graph::{FrameTargets, WgpuSource};
use std::num::NonZeroU32;
use std::sync::Arc;
use winit::window::Window;

fn fault(e: impl std::fmt::Display) -> DesktopError {
    DesktopError::Window(e.to_string())
}

/// The surface of a window on the device of the 3D view.
pub struct GpuPresenter {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    /// Settings for an sRGB source and for painted display values.
    settings: [wgpu::Buffer; 2],
    /// The painted panels, and the number of the painting in it.
    panels: Option<(wgpu::Texture, u64)>,
}

impl std::fmt::Debug for GpuPresenter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GpuPresenter").field("config", &self.config).finish_non_exhaustive()
    }
}

impl GpuPresenter {
    /// `None` when the view is drawn on the CPU or its adapter cannot present to this window.
    pub fn new(source: &WgpuSource, view: &View3d, window: Arc<Window>) -> Result<Option<Self>, DesktopError> {
        let (Some(graph), Some(instance)) = (view.graph(), source.instance()) else { return Ok(None) };
        let size = window.inner_size();
        // No surface here means the same as an adapter that cannot present: the CPU does it.
        let Ok(surface) = instance.create_surface(window) else { return Ok(None) };
        let wanted = graph.adapter_info();
        let adapters = instance.enumerate_adapters(source.backends());
        let Some(adapter) = adapters.iter().find(|a| {
            let info = a.get_info();
            (info.backend, info.vendor, info.device, &info.name)
                == (wanted.backend, wanted.vendor, wanted.device, &wanted.name)
        }) else {
            return Ok(None);
        };
        if !adapter.is_surface_supported(&surface) {
            return Ok(None);
        }
        let offered = surface.get_capabilities(adapter);
        let Some(format) = offered.formats.iter().find(|f| !f.is_srgb()).or_else(|| offered.formats.first()) else {
            return Ok(None);
        };
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: *format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: vec![],
        };
        let device = graph.device();
        surface.configure(device, &config);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("window"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/window.wgsl").into()),
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("window"),
            layout: None,
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("corner"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("put"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: *format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview: None,
            cache: None,
        });
        let settings = [1u32, 0].map(|linear_in| {
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("window settings"),
                size: 8,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut bytes = [0; 8];
            bytes[..4].copy_from_slice(&linear_in.to_le_bytes());
            bytes[4..].copy_from_slice(&u32::from(format.is_srgb()).to_le_bytes());
            graph.queue().write_buffer(&buffer, 0, &bytes);
            buffer
        });
        Ok(Some(Self { surface, config, pipeline, settings, panels: None }))
    }

    pub fn resize(&mut self, view: &View3d, size: [u32; 2]) {
        let Some(graph) = view.graph() else { return };
        if size[0] > 0 && size[1] > 0 && [self.config.width, self.config.height] != size {
            [self.config.width, self.config.height] = size;
            self.surface.configure(graph.device(), &self.config);
        }
    }

    /// Shows a painting, known by its number, over the 3D views in its slots. Nothing is copied
    /// back from the GPU, and the panels are sent to it only when their number changes. Returns whether
    /// the picture was given to the window system.
    pub fn show(
        &mut self,
        (graph_device, queue): (&wgpu::Device, &wgpu::Queue),
        frame: &Frame,
        number: u64,
        targets: Option<(&FrameTargets, Rect)>,
        over: Vec<(Rect, Vec<u8>)>,
    ) -> Result<bool, DesktopError> {
        let device = graph_device;
        let output = match self.surface.get_current_texture() {
            Ok(t) => t,
            Err(wgpu::SurfaceError::Timeout) => return Ok(false),
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                self.surface.configure(device, &self.config);
                self.surface.get_current_texture().map_err(fault)?
            }
            Err(e) => return Err(fault(e)),
        };
        let size =
            wgpu::Extent3d { width: frame.canvas.width(), height: frame.canvas.height(), depth_or_array_layers: 1 };
        if self.panels.as_ref().is_none_or(|(t, n)| *n != number || t.size() != size) {
            let texture = match self.panels.take() {
                Some((t, _)) if t.size() == size => t,
                _ => picture(device, "panels", size),
            };
            let layout = wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size.width * 4),
                rows_per_image: Some(size.height),
            };
            queue.write_texture(texture.as_image_copy(), frame.canvas.rgba(), layout, size);
            self.panels = Some((texture, number));
        }
        let Some((panels, _)) = &self.panels else { return Ok(false) };
        let panels = panels.create_view(&Default::default());
        let over = over.into_iter().map(|(at, image)| {
            let size = wgpu::Extent3d { width: at.w as u32, height: at.h as u32, depth_or_array_layers: 1 };
            let texture = picture(device, "over the view", size);
            let layout =
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size.width * 4), rows_per_image: None };
            queue.write_texture(texture.as_image_copy(), &image, layout, size);
            (texture.create_view(&Default::default()), at)
        });
        let over: Vec<_> = over.collect();
        let into = output.texture.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("window"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &into,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&self.pipeline);
            let mut put = |image: &wgpu::TextureView, settings: &wgpu::Buffer, at: Rect| {
                let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("window"),
                    layout: &self.pipeline.get_bind_group_layout(0),
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(image) },
                        wgpu::BindGroupEntry { binding: 1, resource: settings.as_entire_binding() },
                    ],
                });
                let whole = Rect::new(0., 0., self.config.width as f32, self.config.height as f32);
                let at = at.intersect(whole);
                if !at.is_empty() {
                    pass.set_viewport(at.x, at.y, at.w, at.h, 0., 1.);
                    pass.set_bind_group(0, &group, &[]);
                    pass.draw(0..3, 0..1);
                }
            };
            let [srgb, painted] = &self.settings;
            if let Some((targets, slot)) = targets {
                put(targets.colour_view(), srgb, slot);
            }
            for (image, at) in &over {
                put(image, painted, *at);
            }
            put(&panels, painted, frame.canvas.bounds());
        }
        queue.submit([encoder.finish()]);
        output.present();
        Ok(true)
    }
}

/// A texture that takes painted pixels.
fn picture(device: &wgpu::Device, label: &str, size: wgpu::Extent3d) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// A window that takes finished pixels.
pub struct CpuPresenter {
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
}

impl std::fmt::Debug for CpuPresenter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CpuPresenter")
    }
}

impl CpuPresenter {
    pub fn new(window: Arc<Window>) -> Result<Self, DesktopError> {
        let context = softbuffer::Context::new(Arc::clone(&window)).map_err(fault)?;
        Ok(Self { surface: softbuffer::Surface::new(&context, window).map_err(fault)? })
    }
    pub fn show(&mut self, still: &Still) -> Result<(), DesktopError> {
        let (Some(w), Some(h)) = (NonZeroU32::new(still.size[0]), NonZeroU32::new(still.size[1])) else {
            return Ok(());
        };
        self.surface.resize(w, h).map_err(fault)?;
        let mut buffer = self.surface.buffer_mut().map_err(fault)?;
        for (out, px) in buffer.iter_mut().zip(still.rgba.chunks_exact(4)) {
            if let [r, g, b, _] = px {
                *out = u32::from_be_bytes([0, *r, *g, *b]);
            }
        }
        buffer.present().map_err(fault)
    }
}
