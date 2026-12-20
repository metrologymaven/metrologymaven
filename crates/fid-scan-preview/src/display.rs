//! Direct binding from the compute pass into a viewport-colour pass.
use crate::{
    field::BADGE,
    gpu::{self, Batch},
    Error, Result,
};
use fid_render::frame::graph::{FrameGraph, FrameTargets, Pass, PassContext, PassDecl, PassId, COLOUR};
use wgpu::{BufferUsages as Usage, RenderPipeline};

pub const HUD: &str = "PREVIEW \u{2014} NOT VALUE OF RECORD";

pub struct GpuDisplay {
    pub(crate) batches: Vec<Batch>,
    pub(crate) count: u32,
}
/// Serialising an in-process handle yields metadata only. It cannot trigger
/// a readback or export the underlying storage bindings.
impl serde::Serialize for GpuDisplay {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut state = serializer.serialize_struct("GpuDisplay", 3)?;
        state.serialize_field("preview", &self.preview())?;
        state.serialize_field("badge", self.badge())?;
        state.serialize_field("point_count", &self.point_count())?;
        state.end()
    }
}
struct Overlay {
    pipeline: RenderPipeline,
    viewport: wgpu::Buffer,
    format: wgpu::TextureFormat,
    groups: Vec<(u32, wgpu::BindGroup)>,
}
impl GpuDisplay {
    pub fn preview(&self) -> bool {
        true
    }
    pub fn badge(&self) -> &'static str {
        BADGE
    }
    pub fn point_count(&self) -> u32 {
        self.count
    }

    /// The only consumer of the resident buffers. The caller supplies projected
    /// XY in clip space (in the sampled point order) and a linear RGBA LUT.
    pub fn into_pass(
        self,
        graph: &FrameGraph,
        targets: &FrameTargets,
        clip: &[[f32; 2]],
        lut: &[[f32; 4]],
        order: u32,
    ) -> Result<PassDecl> {
        if clip.len() != self.count as usize
            || !(2..=65536).contains(&lut.len())
            || clip.iter().flatten().chain(lut.iter().flatten()).any(|x| !x.is_finite())
        {
            return Err(Error::InvalidInput);
        }
        let device = graph.device();
        gpu::checked(device, || {
            let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(HUD),
                source: wgpu::ShaderSource::Wgsl(include_str!("../shaders/display.wgsl").into()),
            });
            let format = targets.colour_format();
            let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(HUD),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                multiview: None,
                cache: None,
            });
            let layout = pipeline.get_bind_group_layout(0);
            let colours = gpu::upload(device, &bytes(lut), Usage::STORAGE);
            let viewport = gpu::upload(device, &[0; 8], Usage::UNIFORM | Usage::COPY_DST);
            let mut groups = Vec::new();
            let mut rest = clip;
            for batch in self.batches {
                let (samples, tail) = rest.split_at_checked(batch.count as usize).ok_or(Error::InvalidInput)?;
                rest = tail;
                let positions = gpu::upload(device, &bytes(samples), Usage::STORAGE);
                let group = gpu::bind(device, &layout, &[&batch.ramp, &positions, &colours, &viewport]);
                groups.push((batch.count, group));
            }
            Ok(PassDecl {
                id: PassId("scan.cmp.preview"),
                order,
                inputs: vec![],
                outputs: vec![COLOUR],
                run: Box::new(Overlay { pipeline, format, viewport, groups }),
            })
        })
    }
}
fn bytes<const N: usize>(data: &[[f32; N]]) -> Vec<u8> {
    data.iter().flatten().copied().flat_map(f32::to_le_bytes).collect()
}
impl Pass for Overlay {
    fn record(&mut self, ctx: &mut PassContext<'_>) -> std::result::Result<(), String> {
        let (w, h) = (ctx.targets.width(), ctx.targets.height());
        if ctx.targets.colour_format() != self.format || w < 178 || h < 11 {
            return Err("preview target cannot carry the mandatory badge".into());
        }
        ctx.queue.write_buffer(&self.viewport, 0, &bytes(&[[w as f32, h as f32]]));
        let mut pass = ctx.encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(HUD),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: ctx.targets.colour_view(),
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
            })],
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        for (i, (count, group)) in self.groups.iter().enumerate() {
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..6, 0..*count + u32::from(i + 1 == self.groups.len()));
        }
        Ok(())
    }
}
