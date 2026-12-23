//! The lines of nominal shapes on the opaque picture (REQ-VIZ.RENDER.SHADE.MESH-012).
use super::*;
use bytemuck::{Pod, Zeroable};

/// One line for the shader: its ends, how near the surface must be, and the body it lies on.
#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(in crate::headless) struct Segment {
    pub a: [f32; 4],
    pub b: [f32; 4],
    pub body: u32,
}

#[derive(Clone, Copy, Pod, Zeroable)]
#[repr(C)]
pub(in crate::headless) struct Uniform {
    pub right: [f32; 4],
    pub up: [f32; 4],
    pub forward: [f32; 4],
    pub eye: [f32; 4],
    pub projection: [f32; 4],
    pub size: [f32; 4],
}

pub(super) fn render(ctx: &mut PassContext<'_>, segments: &[Segment], uniform: &Uniform) {
    let Ok(count) = u32::try_from(segments.len()) else { return };
    if count == 0 {
        return;
    }
    let d = ctx.device;
    let module = d.create_shader_module(g::ShaderModuleDescriptor {
        label: Some("transition"),
        source: g::ShaderSource::Wgsl(include_str!("../../../shaders/transition.wgsl").into()),
    });
    let buffer = |label, contents, usage| {
        d.create_buffer_init(&g::util::BufferInitDescriptor { label: Some(label), contents, usage })
    };
    let uniform = buffer("lines", bytemuck::bytes_of(uniform), g::BufferUsages::UNIFORM);
    let vertices = buffer("segments", bytemuck::cast_slice(segments), g::BufferUsages::VERTEX);
    let covered = transparency::texture(ctx, g::TextureFormat::R8Unorm);
    let attrs = g::vertex_attr_array![0=>Float32x4,1=>Float32x4,2=>Uint32];
    let layout = [g::VertexBufferLayout {
        array_stride: std::mem::size_of::<Segment>() as u64,
        step_mode: g::VertexStepMode::Instance,
        attributes: &attrs,
    }];
    let most = g::BlendComponent {
        src_factor: g::BlendFactor::One,
        dst_factor: g::BlendFactor::One,
        operation: g::BlendOperation::Max,
    };
    let texture = |binding, t| g::BindGroupEntry { binding, resource: g::BindingResource::TextureView(t) };
    let own = g::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() };
    let first = [own.clone(), texture(1, ctx.targets.depth_view()), texture(2, ctx.targets.id_view())];
    let second = [own, texture(3, &covered)];
    let mask = output(g::TextureFormat::R8Unorm, Some(g::BlendState { color: most, alpha: most }));
    let colour = output(ctx.targets.colour_format(), Some(g::BlendState::PREMULTIPLIED_ALPHA_BLENDING));
    let passes = [
        ("vs", "cover", &layout[..], mask, &first[..], transparency::clear(&covered, g::Color::TRANSPARENT)),
        ("whole", "paint", &[][..], colour, &second[..], attachment(ctx.targets.colour_view())),
    ];
    for (vertex, entry, buffers, target, entries, into) in passes {
        let pipe = d.create_render_pipeline(&g::RenderPipelineDescriptor {
            label: Some(entry),
            layout: None,
            vertex: g::VertexState {
                module: &module,
                entry_point: Some(vertex),
                buffers,
                compilation_options: Default::default(),
            },
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview: None,
            cache: None,
            fragment: Some(g::FragmentState {
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                targets: &[target],
            }),
        });
        let layout = pipe.get_bind_group_layout(0);
        let group = d.create_bind_group(&g::BindGroupDescriptor { label: Some(entry), layout: &layout, entries });
        let mut rp = ctx.encoder.begin_render_pass(&g::RenderPassDescriptor {
            label: Some(entry),
            color_attachments: &[into],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        rp.set_pipeline(&pipe);
        rp.set_bind_group(0, &group, &[]);
        if buffers.is_empty() {
            rp.draw(0..3, 0..1);
        } else {
            rp.set_vertex_buffer(0, vertices.slice(..));
            rp.draw(0..6, 0..count);
        }
    }
}
