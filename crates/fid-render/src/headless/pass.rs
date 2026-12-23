mod cap;
mod contour;
pub(super) mod culling;
pub(super) mod transition;
mod transparency;
use super::{
    upload::{Draw, GpuVertex},
    *,
};
use wgpu::{self as g, util::DeviceExt};

pub(super) struct Surface {
    pub draw: Draw,
    pub quality: Quality,
    pub tier: CapabilityTier,
    pub visibility: culling::Visibility,
}

fn attachment(view: &g::TextureView) -> Option<g::RenderPassColorAttachment<'_>> {
    Some(g::RenderPassColorAttachment {
        view,
        resolve_target: None,
        depth_slice: None,
        ops: g::Operations { load: g::LoadOp::Load, store: g::StoreOp::Store },
    })
}
fn depth(view: &g::TextureView) -> Option<g::RenderPassDepthStencilAttachment<'_>> {
    Some(g::RenderPassDepthStencilAttachment {
        view,
        depth_ops: Some(g::Operations { load: g::LoadOp::Clear(0.), store: g::StoreOp::Store }),
        stencil_ops: None,
    })
}
fn output(format: g::TextureFormat, blend: Option<g::BlendState>) -> Option<g::ColorTargetState> {
    Some(g::ColorTargetState { format, blend, write_mask: g::ColorWrites::ALL })
}
fn pipeline(
    device: &g::Device,
    module: &g::ShaderModule,
    points: bool,
    entry: &str,
    targets: &[Option<g::ColorTargetState>],
) -> g::RenderPipeline {
    let attrs = g::vertex_attr_array![0=>Float32x4,1=>Float32x4,2=>Float32x4,3=>Uint32x4,4=>Float32x4];
    let step_mode = if points { g::VertexStepMode::Instance } else { g::VertexStepMode::Vertex };
    device.create_render_pipeline(&g::RenderPipelineDescriptor {
        label: Some(entry),
        layout: None,
        vertex: g::VertexState {
            module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[g::VertexBufferLayout {
                array_stride: std::mem::size_of::<GpuVertex>() as u64,
                step_mode,
                attributes: &attrs,
            }],
        },
        primitive: Default::default(),
        multisample: Default::default(),
        multiview: None,
        cache: None,
        depth_stencil: Some(if matches!(entry, "parity" | "coverage") {
            cap::state(entry == "parity")
        } else {
            g::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: !matches!(entry, "gather" | "weighted"),
                depth_compare: g::CompareFunction::Greater,
                stencil: Default::default(),
                bias: Default::default(),
            }
        }),
        fragment: Some(g::FragmentState {
            module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets,
        }),
    })
}

struct Upload {
    translucent: bool,
    camera: g::Buffer,
    vertex: g::Buffer,
    index: Option<g::Buffer>,
    n: u32,
}
impl Upload {
    fn new(device: &g::Device, b: &super::upload::Batch) -> Result<Self, String> {
        let bytes = bytemuck::cast_slice(&b.vertices);
        if bytes.len() as u64 > device.limits().max_buffer_size {
            return Err("MeshTooLarge".into());
        }
        let camera = device.create_buffer_init(&g::util::BufferInitDescriptor {
            label: Some("chunk camera"),
            contents: bytemuck::bytes_of(&b.camera),
            usage: g::BufferUsages::UNIFORM,
        });
        let vertex = device.create_buffer_init(&g::util::BufferInitDescriptor {
            label: Some("chunk vertices"),
            contents: bytes,
            usage: g::BufferUsages::VERTEX,
        });
        let n = u32::try_from(b.vertices.len()).map_err(|_| "MeshTooLarge")?;
        let index = (!b.points).then(|| {
            device.create_buffer_init(&g::util::BufferInitDescriptor {
                label: Some("chunk indices"),
                contents: bytemuck::cast_slice(&(0..n).collect::<Vec<_>>()),
                usage: g::BufferUsages::INDEX,
            })
        });
        // Each batch belongs to one entity and has one opacity.
        let translucent = b.vertices.first().is_some_and(|v| v.rgb[3] < 1.);
        Ok(Self { translucent, camera, vertex, index, n })
    }
    fn bind(&self, rp: &mut g::RenderPass<'_>, device: &g::Device, pipelines: &[g::RenderPipeline; 2]) {
        let pipe = &pipelines[usize::from(self.index.is_none())];
        let group = device.create_bind_group(&g::BindGroupDescriptor {
            label: Some("chunk"),
            layout: &pipe.get_bind_group_layout(0),
            entries: &[g::BindGroupEntry { binding: 0, resource: self.camera.as_entire_binding() }],
        });
        rp.set_pipeline(pipe);
        rp.set_bind_group(0, &group, &[]);
        rp.set_vertex_buffer(0, self.vertex.slice(..));
        if let Some(index) = &self.index {
            rp.set_index_buffer(index.slice(..), g::IndexFormat::Uint32);
        }
    }
    fn draw(&self, rp: &mut g::RenderPass<'_>, device: &g::Device, pipelines: &[g::RenderPipeline; 2]) {
        self.bind(rp, device, pipelines);
        if self.index.is_some() {
            rp.draw_indexed(0..self.n, 0, 0..1);
        } else {
            rp.draw(0..6, 0..self.n);
        }
    }
}

impl Surface {
    fn indirect(&self, b: &Upload) -> bool {
        matches!(self.tier, CapabilityTier::T0 | CapabilityTier::T1)
            && !self.draw.transparent
            && b.index.is_some()
            && b.n >= 128 * 3
    }
}
impl Pass for Surface {
    fn record(&mut self, ctx: &mut PassContext<'_>) -> Result<(), String> {
        let d = ctx.device;
        let t = ctx.targets;
        let module = d.create_shader_module(g::ShaderModuleDescriptor {
            label: Some("surface"),
            source: g::ShaderSource::Wgsl(include_str!("../../shaders/surface.wgsl").into()),
        });
        let targets = [output(t.colour_format(), None), output(ID_FORMAT, None)];
        let pipelines = [false, true].map(|points| pipeline(d, &module, points, "fs", &targets));
        let batches = self.draw.batches.iter().map(|b| Upload::new(d, b)).collect::<Result<Vec<_>, _>>()?;
        let mut rp = ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
            label: Some("opaque visibility and IDs"),
            color_attachments: &[attachment(t.colour_view()), attachment(t.id_view())],
            depth_stencil_attachment: depth(t.depth_view()),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        for b in batches.iter().filter(|b| !b.translucent && !self.indirect(b)) {
            b.draw(&mut rp, d, &pipelines);
        }
        drop(rp);
        if batches.iter().any(|b| self.indirect(b)) {
            culling::record(ctx, self, &batches, &pipelines);
        }
        // Before anything translucent, which lies over the lines and not under them.
        contour::render(ctx, &self.draw.contours, self.draw.contour_step);
        transition::render(ctx, &self.draw.lines, &self.draw.line_view);
        if self.draw.transparent {
            transparency::render(ctx, &module, &batches, self.quality);
            // Pick only the nearest qualifying translucent surface. Writing
            // this depth earlier would incorrectly occlude subsequent layers.
            let id_pipelines =
                [false, true].map(|points| pipeline(d, &module, points, "pick", &[output(ID_FORMAT, None)]));
            let mut rp = ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
                label: Some("transparent visibility and IDs"),
                color_attachments: &[attachment(t.id_view())],
                depth_stencil_attachment: transparency::opaque_depth(t.depth_view()),
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            for b in batches.iter().filter(|b| b.translucent) {
                b.draw(&mut rp, d, &id_pipelines);
            }
        }
        for batch in &self.draw.caps {
            cap::render(ctx, &module, batch)?;
        }
        ctx.stats.add_triangles(self.draw.stats.tri_displayed, self.draw.stats.tri_total);
        ctx.stats.add_points(self.draw.points, self.draw.points);
        Ok(())
    }
}
